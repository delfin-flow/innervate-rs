//! Session entries (R26): the append-only audit log, not a flattened prompt.
//!
//! An entry is one line of the log: a timestamp plus a self-describing `kind` (the enum is
//! internally tagged and flattened, so a record reads as
//! `{"timestamp_ms":…,"kind":"input","role":"User","content":…}` instead of a nested tagged
//! blob). That shape is what `replay` re-emits, one envelope per entry, and it keeps the file
//! store readable by any `jq`-shaped tool.

use serde::{Deserialize, Serialize};

use super::approval::ApprovalOutcome;
use super::event::StopReason;
use super::message::Message;
use super::policy::{PolicyDecision, PolicySnapshot};
use super::request::ModelSelection;
use super::tool::{ToolCall, ToolId, ToolResult};
use super::usage::Usage;

/// One append-only entry. Timestamps are milliseconds since the Unix epoch (clock from
/// the `Clock` facade), so the log survives without a serialisation-specific time type.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionEntry {
    pub timestamp_ms: u64,
    #[serde(flatten)]
    pub kind: SessionEntryKind,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SessionEntryKind {
    Input(Message),
    Assistant(Message),
    /// The provider/model selection a turn was issued under (R6's provider axis, D10/R31).
    /// Recorded explicitly, never inferred from the transcript.
    ProviderSelected(ModelSelection),
    /// The policy the run authorised every call against (R26: "policy decision + snapshot").
    /// One entry per run, written before the first call: a decision whose rules are not in the
    /// log explains nothing after the fact, and the host may have changed the profile since.
    PolicyRecorded(PolicySnapshot),
    ToolCall(ToolCall),
    PolicyDecision {
        call_id: ToolId,
        decision: PolicyDecision,
    },
    /// How an approval the policy required was resolved (R20/R26): the run recorded the
    /// `RequireApproval` decision above, and this entry records the answer that followed —
    /// including `AutoApproved` (the host's `--auto-approve`) and `Expired` (fail closed).
    /// Without it the log could not say who allowed a gated call, or that nobody did.
    ApprovalResolved {
        call_id: ToolId,
        outcome: ApprovalOutcome,
    },
    ToolResult(ToolResult),
    /// A provider limit the loop waited out (D23/S8), recorded with the reason and the wait.
    ProviderLimited {
        reason: String,
        wait_ms: u64,
    },
    /// A provider-turn failure advanced the run to the next model in the chain (D33): the
    /// failing model, the next model, and the reason. Recorded so replay shows which model
    /// actually answered after a dead one.
    ProviderFallback {
        from: String,
        to: String,
        reason: String,
    },
    /// A context policy application before a provider request (D38): which policy ran, the
    /// declared window, the estimated tokens before and after, and what was removed. Recorded
    /// so replay shows why a request was trimmed or stopped.
    ContextPolicy {
        policy: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        window_tokens: Option<u64>,
        estimated_tokens_in: u64,
        estimated_tokens_out: u64,
        removed_tool_results: u64,
        removed_messages: u64,
    },
    /// Per-turn provider usage (D39): the provider-reported counters (OTel GenAI shape —
    /// input/output/reasoning/cache read/cache write) plus the host price estimate when the
    /// effective model is priced. Makes cache-hit ratio and fallback cost reconstructable
    /// from replay alone.
    TurnUsage {
        turn: u64,
        provider: String,
        model: String,
        usage: Usage,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cost_micros: Option<u64>,
    },
    /// The spent host-side spend cap that ended the run (D24/S9): which cap, its limit, the
    /// usage against it, and the run's usage totals.
    SpendLimit {
        cap: String,
        limit: u64,
        used: u64,
        usage: Usage,
    },
    Outcome {
        stop_reason: StopReason,
        usage: Usage,
        /// The failure that ended the run, when it did not end cleanly. Recorded so a
        /// *failed* run is replayable too: without it the audit trail simply stops, and
        /// `budget_exceeded`/`policy_denied` are indistinguishable from a crash (R26/D21).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<crate::domain::error::ErrorCode>,
    },
}

impl SessionEntryKind {
    /// The serialised tag, for a renderer that must not depend on `Debug` output.
    pub fn tag(&self) -> &'static str {
        match self {
            SessionEntryKind::Input(_) => "input",
            SessionEntryKind::Assistant(_) => "assistant",
            SessionEntryKind::ProviderSelected(_) => "provider_selected",
            SessionEntryKind::PolicyRecorded(_) => "policy_recorded",
            SessionEntryKind::ToolCall(_) => "tool_call",
            SessionEntryKind::PolicyDecision { .. } => "policy_decision",
            SessionEntryKind::ApprovalResolved { .. } => "approval_resolved",
            SessionEntryKind::ToolResult(_) => "tool_result",
            SessionEntryKind::ProviderLimited { .. } => "provider_limited",
            SessionEntryKind::ProviderFallback { .. } => "provider_fallback",
            SessionEntryKind::ContextPolicy { .. } => "context_policy",
            SessionEntryKind::TurnUsage { .. } => "turn_usage",
            SessionEntryKind::SpendLimit { .. } => "spend_limit",
            SessionEntryKind::Outcome { .. } => "outcome",
        }
    }
}

/// What a recorded run's log says about how it ended. Derived from the last entry only: a
/// log that stops before its `Outcome` never recorded how the run finished, and saying so
/// is more honest than guessing (`running` is a live registry fact, not a file fact).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionState {
    /// The log ends with an `Outcome` that is not a cancellation.
    Finished,
    /// The log ends with an `Outcome` whose stop reason is `Cancelled`.
    Cancelled,
    /// The log ends with an `Outcome` that records a failure code.
    Failed,
    /// The log has no recorded `Outcome` (the daemon stopped mid-run).
    Incomplete,
}

impl SessionState {
    /// The wire/CLI spelling, matching the runtime's live state vocabulary where they overlap.
    pub fn as_str(self) -> &'static str {
        match self {
            SessionState::Finished => "finished",
            SessionState::Cancelled => "cancelled",
            SessionState::Failed => "failed",
            SessionState::Incomplete => "incomplete",
        }
    }

    /// Derive the state from the last recorded entry.
    pub fn of(last: Option<&SessionEntryKind>, entries: usize) -> Self {
        if entries == 0 {
            return SessionState::Incomplete;
        }
        match last {
            Some(SessionEntryKind::Outcome {
                stop_reason: StopReason::Cancelled,
                ..
            }) => SessionState::Cancelled,
            Some(SessionEntryKind::Outcome { error: Some(_), .. }) => SessionState::Failed,
            Some(SessionEntryKind::Outcome { .. }) => SessionState::Finished,
            _ => SessionState::Incomplete,
        }
    }
}

/// One recorded run, as the sessions listing reports it. `entries` is the number of records
/// read back from its log; the timestamps are the first and last entry timestamps.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionRecord {
    pub run_id: String,
    pub state: SessionState,
    pub entries: u64,
    pub started_ms: u64,
    pub updated_ms: u64,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(kind: SessionEntryKind) -> SessionEntry {
        SessionEntry {
            timestamp_ms: 7,
            kind,
        }
    }

    #[test]
    fn an_entry_is_a_flat_tagged_record() {
        let json = serde_json::to_value(entry(SessionEntryKind::Input(Message::user("hi"))))
            .expect("serialise");
        assert_eq!(json["timestamp_ms"], 7);
        assert_eq!(json["kind"], "input");
        // An internally tagged newtype variant carries its content's fields flat.
        assert_eq!(json["role"], "User");
        assert_eq!(json["content"]["Text"]["text"], "hi");
        let back: SessionEntry = serde_json::from_value(json).expect("deserialise");
        assert_eq!(back, entry(SessionEntryKind::Input(Message::user("hi"))));
    }

    #[test]
    fn provider_selected_carries_effort_only_when_set() {
        use crate::domain::effort::Effort;

        let bare = entry(SessionEntryKind::ProviderSelected(ModelSelection::new(
            "demo",
            "demo-model",
        )));
        let json = serde_json::to_value(&bare).expect("serialise");
        assert!(json.get("effort").is_none(), "absent by default: {json}");
        // An older log without `effort` still parses.
        let old: SessionEntry = serde_json::from_value(json).expect("legacy record parses");
        assert_eq!(old, bare);

        let with_effort = entry(SessionEntryKind::ProviderSelected(
            ModelSelection::new("demo", "demo-model").with_effort(Some(Effort::XHigh)),
        ));
        let json = serde_json::to_value(&with_effort).expect("serialise");
        assert_eq!(json["effort"], "xhigh");
        let back: SessionEntry = serde_json::from_value(json).expect("deserialise");
        assert_eq!(back, with_effort);
    }

    #[test]
    fn every_kind_round_trips_through_json() {
        use crate::domain::approval::ApprovalOutcome;
        use crate::domain::policy::PolicyDecision;
        use crate::domain::tool::{ToolArguments, ToolId, ToolResult};

        let kinds = vec![
            SessionEntryKind::Input(Message::user("hi")),
            SessionEntryKind::Assistant(Message::assistant_text("hello")),
            SessionEntryKind::ProviderSelected(ModelSelection::new("demo", "demo-model")),
            SessionEntryKind::ProviderSelected(
                ModelSelection::new("demo", "demo-model")
                    .with_effort(Some(crate::domain::effort::Effort::High)),
            ),
            SessionEntryKind::PolicyRecorded(PolicySnapshot::default()),
            SessionEntryKind::ToolCall(ToolCall {
                id: ToolId::new("c1"),
                name: "echo".into(),
                arguments: ToolArguments::from_json(serde_json::json!({ "msg": "hi" })),
            }),
            SessionEntryKind::PolicyDecision {
                call_id: ToolId::new("c1"),
                decision: PolicyDecision::Allow,
            },
            SessionEntryKind::ApprovalResolved {
                call_id: ToolId::new("c1"),
                outcome: ApprovalOutcome::ApprovedForRun,
            },
            SessionEntryKind::ToolResult(ToolResult {
                call_id: ToolId::new("c1"),
                output: serde_json::json!({ "ok": true }),
                meta: None,
            }),
            SessionEntryKind::ProviderLimited {
                reason: "rate_limited".to_string(),
                wait_ms: 1000,
            },
            SessionEntryKind::ProviderFallback {
                from: "openai::test-model".to_string(),
                to: "openai::alt-model".to_string(),
                reason: "rate_limited".to_string(),
            },
            SessionEntryKind::ContextPolicy {
                policy: "prune".to_string(),
                window_tokens: Some(4000),
                estimated_tokens_in: 5000,
                estimated_tokens_out: 3900,
                removed_tool_results: 1,
                removed_messages: 0,
            },
            SessionEntryKind::TurnUsage {
                turn: 1,
                provider: "genai".to_string(),
                model: "openai::test-model".to_string(),
                usage: Usage::default(),
                cost_micros: Some(7),
            },
            SessionEntryKind::SpendLimit {
                cap: "max_total_tokens".to_string(),
                limit: 72,
                used: 75,
                usage: Usage::default(),
            },
            SessionEntryKind::Outcome {
                stop_reason: StopReason::Completed,
                usage: Usage::default(),
                error: None,
            },
        ];
        for kind in kinds {
            let original = entry(kind);
            let line = serde_json::to_string(&original).expect("serialise");
            let back: SessionEntry = serde_json::from_str(&line).expect("deserialise");
            assert_eq!(back, original, "round-trip: {line}");
        }
    }

    #[test]
    fn state_is_derived_from_the_last_entry() {
        let outcome = |reason| SessionEntryKind::Outcome {
            stop_reason: reason,
            usage: Usage::default(),
            error: None,
        };
        assert_eq!(SessionState::of(None, 0), SessionState::Incomplete);
        assert_eq!(
            SessionState::of(Some(&outcome(StopReason::Completed)), 3),
            SessionState::Finished
        );
        assert_eq!(
            SessionState::of(Some(&outcome(StopReason::Cancelled)), 2),
            SessionState::Cancelled
        );
        assert_eq!(
            SessionState::of(Some(&SessionEntryKind::Input(Message::user("hi"))), 1),
            SessionState::Incomplete
        );
    }
}
