//! Context management (D38): declared per-model context windows, the deterministic token
//! estimate, the switchable [`ContextPolicy`] seam and the two engine-provided policies.
//!
//! Everything here is pure: the estimate is a deterministic 4-bytes-per-token approximation
//! of the neutral message list (no tokenizer dependency, no clock, no I/O), and the engine
//! default policy only ever replaces old tool-result payloads with a canonical placeholder.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::contracts::context::ContextPolicy;
use crate::domain::message::{Message, MessageContent, Role};
use crate::domain::tool::ToolResult;

/// The declared context window of one model, in tokens.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ContextWindow {
    /// The maximum estimated request size in tokens for this model. Must be at least 1.
    pub tokens: u64,
}

/// Per-model declared context windows: provider name → model string → window (D38).
/// Mirrors [`crate::domain::pricing::PricingTable`], keyed the same way.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ContextWindowTable {
    windows: BTreeMap<String, BTreeMap<String, ContextWindow>>,
}

impl ContextWindowTable {
    pub fn tokens(&self, provider: &str, model: &str) -> Option<u64> {
        self.windows
            .get(provider)
            .and_then(|models| models.get(model))
            .map(|window| window.tokens)
    }

    pub fn insert(&mut self, provider: &str, model: &str, tokens: u64) -> &mut Self {
        self.windows
            .entry(provider.to_string())
            .or_default()
            .insert(model.to_string(), ContextWindow { tokens });
        self
    }

    pub fn is_empty(&self) -> bool {
        self.windows.is_empty()
    }

    /// Every declared (provider, model, tokens) triple, sorted deterministically.
    pub fn entries(&self) -> Vec<(String, String, u64)> {
        self.windows
            .iter()
            .flat_map(|(provider, models)| {
                models
                    .iter()
                    .map(move |(model, window)| (provider.clone(), model.clone(), window.tokens))
            })
            .collect()
    }
}

impl From<BTreeMap<String, BTreeMap<String, ContextWindow>>> for ContextWindowTable {
    fn from(windows: BTreeMap<String, BTreeMap<String, ContextWindow>>) -> Self {
        Self { windows }
    }
}

/// Which engine context policy runs before each provider request (D38). A host-supplied
/// policy hook on the run request wins when both are configured.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContextPolicyMode {
    /// Deterministic pruning of the oldest tool-result payloads (the engine default).
    #[default]
    Prune,
    /// No pruning: the window guard still refuses an over-window request before dispatch.
    None,
}

impl ContextPolicyMode {
    /// The config/CLI spelling.
    pub fn as_str(self) -> &'static str {
        match self {
            ContextPolicyMode::Prune => "prune",
            ContextPolicyMode::None => "none",
        }
    }

    pub fn parse(word: &str) -> Option<Self> {
        match word {
            "prune" => Some(ContextPolicyMode::Prune),
            "none" => Some(ContextPolicyMode::None),
            _ => None,
        }
    }
}

/// The deterministic token estimate (D38): four bytes of neutral message content per token,
/// rounded up. Deliberately simple and provider-independent — a declared window is compared
/// against the same estimate every time, so pruning decisions replay exactly.
pub const BYTES_PER_TOKEN: u64 = 4;

/// Estimate the token count of a neutral message list. Counts message overhead plus content
/// bytes (text, tool-argument JSON, tool-result JSON), then divides by [`BYTES_PER_TOKEN`]
/// rounding up. Never fails and never touches the network or disk.
pub fn estimate_tokens(messages: &[Message]) -> u64 {
    let mut bytes: u64 = 0;
    for message in messages {
        bytes = bytes.saturating_add(4); // per-message framing overhead
        match &message.content {
            MessageContent::Text { text } => {
                bytes = bytes.saturating_add(text.len() as u64);
            }
            MessageContent::ToolCalls { calls } => {
                for call in calls {
                    bytes = bytes.saturating_add(call.name.len() as u64);
                    bytes = bytes.saturating_add(call.id.as_str().len() as u64);
                    bytes =
                        bytes.saturating_add(call.arguments.as_value().to_string().len() as u64);
                }
            }
            MessageContent::ToolResult(result) => {
                bytes = bytes.saturating_add(result.call_id.as_str().len() as u64);
                bytes = bytes.saturating_add(result.output.to_string().len() as u64);
            }
        }
    }
    bytes.div_ceil(BYTES_PER_TOKEN)
}

/// What a policy application produced: the messages to dispatch and what was removed.
#[derive(Debug, Clone, PartialEq)]
pub struct ContextOutcome {
    /// The message list actually dispatched to the provider.
    pub messages: Vec<Message>,
    /// How many tool-result payloads were pruned/replaced.
    pub removed_tool_results: u64,
    /// How many whole messages were dropped.
    pub removed_messages: u64,
}

/// The engine default policy: prune the oldest tool-result payloads first (D38).
///
/// A pruned tool result keeps its message and `call_id` — so the assistant's tool-call
/// decision and the provider's call/result pairing stay intact — and its payload is replaced
/// with `{"pruned": true}`. System messages, user messages (the current task) and assistant
/// messages (decisions) are never touched. Tool results are pruned oldest-first; the most
/// recent result is kept whenever enough older ones free the window, and is pruned last if
/// the request still does not fit. If the request still exceeds the declared window after
/// every tool result is pruned, the loop terminates with `context_window_exceeded` before
/// dispatch.
#[derive(Debug, Clone, Copy, Default)]
pub struct PruneContextPolicy;

impl ContextPolicy for PruneContextPolicy {
    fn name(&self) -> &str {
        "prune"
    }

    fn apply(&self, messages: &[Message], window_tokens: Option<u64>) -> ContextOutcome {
        let Some(window) = window_tokens else {
            return ContextOutcome {
                messages: messages.to_vec(),
                removed_tool_results: 0,
                removed_messages: 0,
            };
        };
        let mut out = messages.to_vec();
        if estimate_tokens(&out) <= window {
            return ContextOutcome {
                messages: out,
                removed_tool_results: 0,
                removed_messages: 0,
            };
        }
        // Oldest tool results first; the most recent is pruned last if still needed.
        let tool_indices: Vec<usize> = out
            .iter()
            .enumerate()
            .filter(|(_, message)| {
                message.role == Role::Tool
                    && matches!(message.content, MessageContent::ToolResult(_))
            })
            .map(|(index, _)| index)
            .collect();
        let mut removed = 0u64;
        for index in tool_indices {
            if let MessageContent::ToolResult(result) = &out[index].content {
                let pruned = ToolResult {
                    call_id: result.call_id.clone(),
                    output: json!({ "pruned": true }),
                    meta: None,
                };
                out[index] = Message::tool_result(pruned);
                removed = removed.saturating_add(1);
                if estimate_tokens(&out) <= window {
                    break;
                }
            }
        }
        ContextOutcome {
            messages: out,
            removed_tool_results: removed,
            removed_messages: 0,
        }
    }
}

/// The "none" policy: no pruning at all (the window guard still runs).
#[derive(Debug, Clone, Copy, Default)]
pub struct NoContextPolicy;

impl ContextPolicy for NoContextPolicy {
    fn name(&self) -> &str {
        "none"
    }

    fn apply(&self, messages: &[Message], _window_tokens: Option<u64>) -> ContextOutcome {
        ContextOutcome {
            messages: messages.to_vec(),
            removed_tool_results: 0,
            removed_messages: 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::tool::{ToolArguments, ToolCall, ToolId};

    fn tool_round(call_id: &str, payload: &str) -> Vec<Message> {
        let call = ToolCall {
            id: ToolId::new(call_id),
            name: "fs.read".into(),
            arguments: ToolArguments::from_json(json!({ "path": "x" })),
        };
        vec![
            Message::assistant_tool_calls(vec![call]),
            Message::tool_result(ToolResult {
                call_id: ToolId::new(call_id),
                output: json!({ "text": payload }),
                meta: None,
            }),
        ]
    }

    #[test]
    fn estimate_is_deterministic_and_grows_with_content() {
        let small = vec![Message::user("hi")];
        let big = vec![Message::user("hi".repeat(400))];
        assert_eq!(estimate_tokens(&small), estimate_tokens(&small));
        assert!(estimate_tokens(&big) > estimate_tokens(&small));
        assert_eq!(estimate_tokens(&[]), 0);
    }

    #[test]
    fn the_table_keys_by_provider_then_model() {
        let mut table = ContextWindowTable::default();
        table.insert("genai", "openai::x", 128_000);
        assert_eq!(table.tokens("genai", "openai::x"), Some(128_000));
        assert_eq!(table.tokens("openai", "openai::x"), None);
        assert_eq!(table.entries().len(), 1);
    }

    #[test]
    fn prune_replaces_oldest_tool_results_and_keeps_the_latest() {
        let mut messages = vec![Message::system("be careful"), Message::user("task")];
        messages.extend(tool_round("c1", &"a".repeat(4000)));
        messages.extend(tool_round("c2", &"b".repeat(4000)));
        messages.extend(tool_round("c3", &"c".repeat(4000)));
        let full = estimate_tokens(&messages);

        // A window smaller than the full request forces pruning, but big enough for one round.
        let outcome = PruneContextPolicy.apply(&messages, Some(full - 900));
        assert!(outcome.removed_tool_results >= 1);
        let after = estimate_tokens(&outcome.messages);
        assert!(after < full, "pruning must reduce the estimate");
        assert_eq!(outcome.messages[0], Message::system("be careful"));
        assert_eq!(outcome.messages[1], Message::user("task"));
        // The most recent tool result is kept verbatim.
        let last = outcome.messages.last().expect("last");
        match &last.content {
            MessageContent::ToolResult(result) => {
                assert_eq!(result.call_id.as_str(), "c3");
                assert!(result.output.to_string().contains("cccc"));
            }
            other => panic!("expected tool result, got {other:?}"),
        }
        // An older one was replaced with the canonical placeholder while keeping its call id.
        let pruned = &outcome.messages[3];
        match &pruned.content {
            MessageContent::ToolResult(result) => {
                assert_eq!(result.output, json!({ "pruned": true }));
                assert!(result.call_id.as_str() == "c1" || result.call_id.as_str() == "c2");
            }
            other => panic!("expected tool result, got {other:?}"),
        }
    }

    #[test]
    fn prune_is_a_no_op_under_the_window_or_with_none_policy() {
        let messages = tool_round("c1", "payload");
        let outcome = PruneContextPolicy.apply(&messages, Some(10_000));
        assert_eq!(outcome.messages, messages);
        assert_eq!(outcome.removed_tool_results, 0);
        assert_eq!(NoContextPolicy.apply(&messages, Some(1)).messages, messages);
    }
}
