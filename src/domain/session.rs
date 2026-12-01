//! Session entries (R26): the append-only audit log, not a flattened prompt.

use serde::{Deserialize, Serialize};

use super::event::StopReason;
use super::message::Message;
use super::policy::PolicyDecision;
use super::tool::{ToolCall, ToolId, ToolResult};
use super::usage::Usage;

/// One append-only entry. Timestamps are milliseconds since the Unix epoch (clock from
/// the `Clock` facade), so the log survives without a serialisation-specific time type.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionEntry {
    pub timestamp_ms: u64,
    pub kind: SessionEntryKind,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum SessionEntryKind {
    Input(Message),
    Assistant(Message),
    ToolCall(ToolCall),
    PolicyDecision {
        call_id: ToolId,
        decision: PolicyDecision,
    },
    ToolResult(ToolResult),
    Outcome {
        stop_reason: StopReason,
        usage: Usage,
    },
}
