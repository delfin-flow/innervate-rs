//! Provider-neutral streaming vocabulary (R22/R24): the events a `Provider` stream emits.
//!
//! Pure data: the adapter owns accumulation, and `ToolCallReady` is the only event the loop may
//! validate and dispatch from.

use serde_json::Value;

use super::event::StopReason;
use super::tool::ToolId;
use super::usage::Usage;

/// Provider-neutral streaming events (the lower half of R24).
///
/// The adapter owns accumulation and must never emit a dispatchable call before it is
/// complete (R22). `ToolCallReady` is the only event the loop may validate and dispatch
/// from; `ToolCallStarted` carries no arguments and must not dispatch.
#[derive(Debug, Clone, PartialEq)]
pub enum ProviderEvent {
    TextDelta {
        text: String,
    },
    ToolCallStarted {
        call_id: ToolId,
        tool_name: String,
    },
    ToolCallReady {
        call_id: ToolId,
        tool_name: String,
        arguments: Value,
    },
    UsageUpdated {
        usage: Usage,
    },
    RunEnded {
        stop_reason: StopReason,
        provider_details: Value,
    },
}
