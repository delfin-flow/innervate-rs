//! Provider-agnostic tool-call fragment accumulator.
//!
//! The spike (note 01) established that `genai` 0.7.6 exposes raw per-delta argument
//! fragments and no per-call completion signal — the R22 hazard. This component is the
//! ~50-line accumulation the `genai` adapter (note 04) runs: key by `call_id`, first
//! non-empty name wins, concatenate argument fragments verbatim, parse JSON only at the
//! completion boundary. The run loop itself never sees a fragment.

use std::collections::BTreeMap;

use crate::contracts::provider::ProviderEvent;
use crate::domain::error::{Error, ErrorCode};
use crate::domain::tool::ToolId;

/// Accumulates raw fragments into complete tool calls, emitting neutral events.
#[derive(Default)]
pub struct Accumulator {
    calls: BTreeMap<ToolId, BufferedCall>,
    order: Vec<ToolId>,
}

struct BufferedCall {
    name: String,
    args: String,
}

impl Accumulator {
    pub fn new() -> Self {
        Self::default()
    }

    /// Feed one raw delta (`call_id` may be synthetic; `name` is empty on non-first
    /// deltas; `args_fragment` is this delta's argument string). Returns the events to
    /// emit — `ToolCallStarted` only when a call's name is first seen, nothing while a
    /// call is still accumulating.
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
            }
        });

        // First non-empty name wins; later deltas carry "" and must not overwrite it.
        if !name.is_empty() && entry.name.is_empty() {
            entry.name = name.to_string();
            events.push(ProviderEvent::ToolCallStarted {
                call_id: id,
                tool_name: name.to_string(),
            });
        }

        // Concatenate argument fragments verbatim — no parsing during accumulation.
        entry.args.push_str(args_fragment);
        events
    }

    /// The completion boundary: parse each buffered call's accumulated arguments and emit
    /// `ToolCallReady` in first-seen order. A failed parse fails closed (`tool_invalid_input`);
    /// it never dispatches a partial call.
    pub fn complete(&mut self) -> Result<Vec<ProviderEvent>, Error> {
        let mut events = Vec::with_capacity(self.order.len());
        for id in &self.order {
            let call = self.calls.get(id).expect("ordered ids are buffered");
            let arguments: serde_json::Value = serde_json::from_str(&call.args).map_err(|e| {
                Error::with_detail(
                    ErrorCode::ToolInvalidInput,
                    serde_json::json!({ "parse_error": e.to_string(), "call_id": id.as_str() }),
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
        // Three deltas for one call; nothing dispatchable before complete().
        let mut acc = Accumulator::new();
        let mut emitted = acc.push_delta("call_1".into(), "fs.read", "{\"path\":\"");
        assert_eq!(emitted.len(), 1, "first name-bearing delta emits started");
        emitted.extend(acc.push_delta("call_1".into(), "", "/etc/hosts"));
        emitted.extend(acc.push_delta("call_1".into(), "", "\"}"));

        assert!(emitted
            .iter()
            .all(|e| matches!(e, ProviderEvent::ToolCallStarted { .. })));

        let ready = acc.complete().expect("parses at boundary");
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
        let ready = acc.complete().expect("parses");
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
        // The spike's finding: a repeated id is ambiguous and must be surfaced to the
        // loop — the accumulator keys by id and does not silently split. Here a later
        // empty-name delta with the same id merges into the first call.
        let mut acc = Accumulator::new();
        acc.push_delta("call_x".into(), "fs.read", "{\"p\":");
        acc.push_delta("call_x".into(), "", "1}");
        let ready = acc.complete().expect("parses");
        assert_eq!(ready.len(), 1);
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
        let err = acc.complete().unwrap_err();
        assert_eq!(err.code(), ErrorCode::ToolInvalidInput);
    }
}
