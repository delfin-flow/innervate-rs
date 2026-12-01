//! The versioned wire protocol (R3/R5/R6): envelope types shared by client and runtime.
//!
//! Pure data — no I/O, no registry access. `facades/socket.rs` frames these envelopes over
//! a Unix socket; `components/runtime.rs` and `components/client.rs` speak them. The protocol
//! is versioned independently of the crate (R6): the handshake negotiates it at connect time.
//!
//! Every envelope carries a `schema_version` (the `--json` contract stamps the same field),
//! and is internally tagged by `type` so a parser can always tell what it holds.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::event::RunEventKind;

/// The protocol schema version stamped into every envelope (R6's protocol axis).
pub const SCHEMA_VERSION: u32 = 1;

/// The protocol version negotiated during the handshake.
pub const PROTOCOL_VERSION: u32 = 1;

/// The default hard maximum frame size in bytes (negotiated down during the handshake).
pub const DEFAULT_MAX_FRAME: usize = 1024 * 1024;

/// A protocol-level error code not in R5's nine stable machine codes.
///
/// `run_not_found` is the amendment this note adds to the envelope: an unknown/evicted run id
/// is a protocol condition, not a domain error, and R5 deliberately does not list it. The
/// requester records it as an R5 amendment.
pub const RUN_NOT_FOUND: &str = "run_not_found";

/// One framed envelope: `schema_version` plus an internally-tagged payload.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Envelope {
    pub schema_version: u32,
    #[serde(flatten)]
    pub payload: EnvelopePayload,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum EnvelopePayload {
    /// Handshake, both directions. Negotiates version, instance id, features and max frame.
    Hello(Hello),
    /// A client→server request carrying a request id (JSON-RPC-like).
    Request(Request),
    /// A successful server→client response to a [`Request`].
    Result { id: u64, result: Value },
    /// A failed server→client response to a [`Request`].
    Error { id: u64, error: ProtocolError },
    /// A server→client run event (unsolicited, after a `runs.start`/`runs.attach`).
    Event(Event),
}

impl Envelope {
    pub fn hello(hello: Hello) -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            payload: EnvelopePayload::Hello(hello),
        }
    }

    pub fn request(id: u64, method: impl Into<String>, params: Option<Value>) -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            payload: EnvelopePayload::Request(Request {
                id,
                method: method.into(),
                params,
            }),
        }
    }

    pub fn result(id: u64, result: Value) -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            payload: EnvelopePayload::Result { id, result },
        }
    }

    pub fn error(id: u64, error: ProtocolError) -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            payload: EnvelopePayload::Error { id, error },
        }
    }

    pub fn event(event: Event) -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            payload: EnvelopePayload::Event(event),
        }
    }
}

/// Handshake payload. The client opens with its capabilities; the server answers with its own.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Hello {
    pub protocol_version: u32,
    /// Server-side instance id; absent on the client's opening hello.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instance_id: Option<String>,
    #[serde(default)]
    pub features: Vec<String>,
    pub max_frame: u32,
}

/// A client→server request. `method` is a dotted name (`runs.start`, `runs.attach`, …).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Request {
    pub id: u64,
    pub method: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub params: Option<Value>,
}

/// A protocol error envelope. `code` is an R5 machine code or `run_not_found`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProtocolError {
    pub code: String,
    pub message: String,
    #[serde(default)]
    pub retryable: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<Value>,
}

impl ProtocolError {
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            retryable: false,
            detail: None,
        }
    }

    pub fn run_not_found(run_id: &str) -> Self {
        Self {
            code: RUN_NOT_FOUND.to_string(),
            message: format!("no such run: {run_id}"),
            retryable: false,
            detail: Some(serde_json::json!({ "run_id": run_id })),
        }
    }

    pub fn unsupported_version(expected: u32, got: u32) -> Self {
        Self {
            code: "unsupported_version".to_string(),
            message: format!("protocol version {got} is not supported (expected {expected})"),
            retryable: false,
            detail: Some(serde_json::json!({ "expected": expected, "got": got })),
        }
    }
}

/// A run event carried on the wire. Every event is stamped with its run's per-run `seq`
/// (R24) so a client can resume mid-run from a known `from_seq`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Event {
    pub run_id: String,
    pub seq: u64,
    pub event: RunEventKind,
}

/// Whether a run event is terminal (the last event a run emits).
pub fn is_terminal(kind: &RunEventKind) -> bool {
    matches!(
        kind,
        RunEventKind::RunFinished { .. }
            | RunEventKind::RunFailed { .. }
            | RunEventKind::RunCancelled
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::error::ErrorCode;

    #[test]
    fn event_envelope_round_trips_with_schema_version_and_kind() {
        let envelope = Envelope::event(Event {
            run_id: "r1".into(),
            seq: 7,
            event: RunEventKind::TextDelta {
                text: "hi".to_string(),
            },
        });
        let json = serde_json::to_string(&envelope).expect("serialises");
        assert!(json.contains("\"schema_version\":1"), "{json}");
        assert!(json.contains(r#""type":"event""#), "{json}");
        assert!(json.contains(r#""kind":"text_delta""#), "{json}");
        let back: Envelope = serde_json::from_str(&json).expect("deserialises");
        assert_eq!(back, envelope);
    }

    #[test]
    fn terminal_detection_matches_every_terminal_variant() {
        assert!(is_terminal(&RunEventKind::RunCancelled));
        assert!(is_terminal(&RunEventKind::RunFinished {
            outcome: crate::domain::event::RunOutcome {
                stop_reason: crate::domain::event::StopReason::Completed,
                usage: Default::default(),
                turns: 1,
                tool_calls: 0,
            }
        }));
        assert!(is_terminal(&RunEventKind::RunFailed {
            error: crate::domain::error::Error::new(ErrorCode::Internal)
        }));
        assert!(!is_terminal(&RunEventKind::TextDelta { text: "x".into() }));
    }
}
