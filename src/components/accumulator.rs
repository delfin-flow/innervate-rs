//! Provider-agnostic tool-call fragment accumulator.
//!
//! The spike (note 01) established that `genai` 0.7.6 exposes raw per-delta argument
//! fragments and no per-call completion signal — the R22 hazard. This component is the
//! accumulation the `genai` adapter (S4e) runs: key by `call_id`, first non-empty name
//! wins, concatenate argument fragments verbatim, parse JSON only at the completion
//! boundary. The run loop itself never sees a fragment.
//!
//! **Completeness is a provider signal, never a successful parse** (R22). `complete()`
//! refuses to hand out a call until the adapter has reported the provider's turn/stop
//! signal through [`Accumulator::finish_turn`]; the JSON parse happens after that marker,
//! so a buffer that merely happens to contain valid JSON is still not dispatchable.

use std::collections::BTreeMap;

use serde_json::json;

use crate::contracts::provider::ProviderEvent;
use crate::domain::error::{Error, ErrorCode};
use crate::domain::event::StopReason;
use crate::domain::tool::ToolId;

/// Accumulates raw fragments into complete tool calls, emitting neutral events.
#[derive(Default)]
pub struct Accumulator {
    calls: BTreeMap<ToolId, BufferedCall>,
    order: Vec<ToolId>,
    /// Set only by [`Accumulator::finish_turn`], from the provider's turn/stop signal.
    finished: bool,
}

struct BufferedCall {
    name: String,
    args: String,
    /// A later delta supplied a *different* non-empty name for the same id: the stream is
    /// ambiguous and must fail closed rather than pick one (R22).
    conflicting_name: bool,
}

impl Accumulator {
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether the provider's terminal signal has been seen.
    pub fn is_finished(&self) -> bool {
        self.finished
    }

    /// Feed one raw delta (`call_id` may be synthetic; `name` is empty on non-first
    /// deltas; `args_fragment` is this delta's argument string). Returns the events to
    /// emit — `ToolCallStarted` only when a call's name is first seen, nothing while a
    /// call is still accumulating.
    ///
    /// A duplicate id is merged by design (streamed fragments of one call repeat the id);
    /// a duplicate id carrying a different name marks the buffer as conflicting, which
    /// [`Accumulator::complete`] turns into a typed refusal. Deliberately no event is
    /// emitted for a conflicting name — nothing dispatchable may escape (R22).
    pub fn push_delta(
        &mut self,
        call_id: String,
        name: &str,
        args_fragment: &str,
    ) -> Vec<ProviderEvent> {
        let id = ToolId::new(call_id);
        let mut events = Vec::new();

        let entry = self.calls.entry(id.clone()).or_insert_with(|| {
            self.order.push(id.clone());
            BufferedCall {
                name: String::new(),
                args: String::new(),
                conflicting_name: false,
            }
        });

        // First non-empty name wins; later deltas carry "" and must not overwrite it.
        if !name.is_empty() {
            if entry.name.is_empty() {
                entry.name = name.to_string();
                events.push(ProviderEvent::ToolCallStarted {
                    call_id: id,
                    tool_name: name.to_string(),
                });
            } else if entry.name != name {
                entry.conflicting_name = true;
            }
        }

        // Concatenate argument fragments verbatim — no parsing during accumulation.
        entry.args.push_str(args_fragment);
        events
    }

    /// The provider reported the end of its turn: mark the buffer complete and parse each
    /// call's accumulated arguments, emitting `ToolCallReady` in first-seen order.
    ///
    /// `stop_reason` is the provider's own terminal signal; it is the completeness marker
    /// (not a parse result) and is kept for the audit trail of the call. A failed parse or
    /// a conflicting duplicate id fails closed (`tool_invalid_input`); it never dispatches
    /// a partial or ambiguous call.
    pub fn finish_turn(&mut self, _stop_reason: &StopReason) -> Result<Vec<ProviderEvent>, Error> {
        self.finished = true;
        self.complete()
    }

    /// The completion boundary. Only legal after [`Accumulator::finish_turn`] — calling it
    /// earlier is an internal error, because no provider signal has said the turn is done.
    pub fn complete(&mut self) -> Result<Vec<ProviderEvent>, Error> {
        if !self.finished {
            return Err(Error::with_detail(
                ErrorCode::Internal,
                json!({ "reason": "accumulator_not_finished" }),
            ));
        }

        for id in &self.order {
            if self.calls.get(id).is_some_and(|call| call.conflicting_name) {
                return Err(Error::with_detail(
                    ErrorCode::ToolInvalidInput,
                    json!({ "reason": "duplicate_call_id", "call_id": id.as_str() }),
                ));
            }
        }

        let mut events = Vec::with_capacity(self.order.len());
        for id in &self.order {
            // A provider may violate its own ordering: `order` names an id that was never
            // buffered. That is an internal protocol violation, not a crash.
            let call = self.calls.get(id).ok_or_else(|| {
                Error::with_detail(
                    ErrorCode::Internal,
                    json!({ "reason": "accumulator_id_not_buffered", "call_id": id.as_str() }),
                )
            })?;
            let arguments: serde_json::Value = serde_json::from_str(&call.args).map_err(|e| {
                Error::with_detail(
                    ErrorCode::ToolInvalidInput,
                    json!({ "parse_error": e.to_string(), "call_id": id.as_str() }),
                )
            })?;
            events.push(ProviderEvent::ToolCallReady {
                call_id: id.clone(),
                tool_name: call.name.clone(),
                arguments,
            });
        }
        Ok(events)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fragmented_arguments_dispatch_only_at_completion() {
        // Three deltas for one call; nothing dispatchable before the provider's end signal.
        let mut acc = Accumulator::new();
        let mut emitted = acc.push_delta("call_1".into(), "fs.read", "{\"path\":\"");
        assert_eq!(emitted.len(), 1, "first name-bearing delta emits started");
        emitted.extend(acc.push_delta("call_1".into(), "", "/etc/hosts"));
        emitted.extend(acc.push_delta("call_1".into(), "", "\"}"));

        assert!(emitted
            .iter()
            .all(|e| matches!(e, ProviderEvent::ToolCallStarted { .. })));

        // No terminal signal yet: completing is an internal error, not a dispatch.
        assert!(acc.complete().is_err());

        let ready = acc
            .finish_turn(&StopReason::ToolCall)
            .expect("parses after the end signal");
        assert_eq!(ready.len(), 1);
        match &ready[0] {
            ProviderEvent::ToolCallReady {
                call_id, arguments, ..
            } => {
                assert_eq!(call_id.as_str(), "call_1");
                assert_eq!(arguments["path"], "/etc/hosts");
            }
            other => panic!("expected ready, got {other:?}"),
        }
    }

    #[test]
    fn two_calls_one_message_are_distinct() {
        let mut acc = Accumulator::new();
        acc.push_delta("call_a".into(), "fs.read", "{\"path\":\"/a\"}");
        acc.push_delta("call_b".into(), "fs.write", "{\"path\":\"/b\"}");
        let ready = acc.finish_turn(&StopReason::ToolCall).expect("parses");
        assert_eq!(ready.len(), 2);
        let names: Vec<&str> = ready
            .iter()
            .map(|e| match e {
                ProviderEvent::ToolCallReady { tool_name, .. } => tool_name.as_str(),
                _ => "",
            })
            .collect();
        assert_eq!(names, vec!["fs.read", "fs.write"]);
    }

    #[test]
    fn repeated_call_id_collapses_to_one_buffer_key() {
        // Repeated id, empty name: the streamed fragments of one call merge.
        let mut acc = Accumulator::new();
        acc.push_delta("call_x".into(), "fs.read", "{\"p\":");
        acc.push_delta("call_x".into(), "", "1}");
        let ready = acc.finish_turn(&StopReason::ToolCall).expect("parses");
        assert_eq!(ready.len(), 1);
    }

    #[test]
    fn duplicate_call_id_with_a_different_name_fails_closed() {
        // Ambiguous ids are a typed refusal at the boundary, never a silent pick (R22).
        let mut acc = Accumulator::new();
        acc.push_delta("call_x".into(), "fs.read", "{}");
        acc.push_delta("call_x".into(), "fs.write", "{}");
        let err = acc.finish_turn(&StopReason::ToolCall).unwrap_err();
        assert_eq!(err.code(), ErrorCode::ToolInvalidInput);
        assert_eq!(
            err.detail().and_then(|d| d.get("reason")),
            Some(&json!("duplicate_call_id"))
        );
    }

    #[test]
    fn first_non_empty_name_wins() {
        let mut acc = Accumulator::new();
        let emitted = acc.push_delta("c".into(), "", "{}");
        assert!(emitted.is_empty(), "no started event without a name");
        let emitted = acc.push_delta("c".into(), "git.read", "");
        assert_eq!(emitted.len(), 1);
        assert!(matches!(
            emitted[0],
            ProviderEvent::ToolCallStarted { ref tool_name, .. } if tool_name == "git.read"
        ));
    }

    #[test]
    fn unparseable_arguments_fail_closed() {
        let mut acc = Accumulator::new();
        acc.push_delta("c".into(), "fs.read", "not json");
        let err = acc.finish_turn(&StopReason::ToolCall).unwrap_err();
        assert_eq!(err.code(), ErrorCode::ToolInvalidInput);
    }

    #[test]
    fn a_complete_looking_buffer_is_not_dispatchable_without_the_end_signal() {
        // The JSON parses, but no provider signal has completed the turn: fail closed.
        let mut acc = Accumulator::new();
        acc.push_delta("c".into(), "fs.read", "{\"path\":\"/a\"}");
        assert!(!acc.is_finished());
        let err = acc.complete().unwrap_err();
        assert_eq!(err.code(), ErrorCode::Internal);
        let ready = acc.finish_turn(&StopReason::ToolCall).expect("parses");
        assert_eq!(ready.len(), 1);
        assert!(acc.is_finished());
    }
}
