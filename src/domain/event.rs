//! Provider-neutral run events (R24) and the run outcome.
//!
//! Every `RunEvent` carries a per-run monotonic `seq`; note 03's reconnect/attach depends
//! on it. This is the event vocabulary the CLI and the socket both stream.

use serde::{Deserialize, Serialize};

use super::approval::{ApprovalId, ApprovalOutcome, ApprovalRequest};
use super::error::Error;
use super::tool::{ToolArguments, ToolId, ToolResult};
use super::usage::Usage;

/// The `StopReason::Other` marker a provider adapter uses when a mid-stream failure must be
/// terminal in-band (the contract allows `Err` only before the first event). The run loop
/// turns it into `RunFailed`, never a finished run: a failure must not look like an answer.
pub const PROVIDER_ERROR_STOP_REASON: &str = "provider_error";

/// A normalised provider stop reason (per message).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StopReason {
    Completed,
    ToolCall,
    MaxTokens,
    ContentFilter,
    /// The turn was cut short by the caller's cancellation token. A terminal, neutral
    /// outcome — never a generic failure and never retried (R20).
    Cancelled,
    Other(String),
}

/// One run event.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RunEvent {
    pub seq: u64,
    pub kind: RunEventKind,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RunEventKind {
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
        arguments: ToolArguments,
    },
    ApprovalRequired {
        request: ApprovalRequest,
    },
    ApprovalResolved {
        request_id: ApprovalId,
        outcome: ApprovalOutcome,
    },
    ToolStarted {
        call_id: ToolId,
        tool_name: String,
    },
    ToolFinished {
        call_id: ToolId,
        tool_name: String,
        result: ToolResult,
    },
    UsageUpdated {
        usage: Usage,
    },
    /// A recoverable provider limit the loop is waiting out (D23/S8): why the run paused and
    /// for how long. Never emitted when the wait does not fit the host's retry budget.
    ProviderLimited {
        reason: String,
        wait_ms: u64,
    },
    /// A provider-turn failure before any neutral event advanced the run to the next model in
    /// the chain (D33): the failing model, the next model, and why (a D23 limit reason or
    /// `provider_error`). The same turn is retried immediately on the new model, no wait.
    ProviderFallback {
        from: String,
        to: String,
        reason: String,
    },
    RunFinished {
        outcome: RunOutcome,
    },
    RunFailed {
        error: Error,
    },
    RunCancelled,
}

/// The outcome carried by `RunFinished`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RunOutcome {
    pub stop_reason: StopReason,
    pub usage: Usage,
    pub turns: u64,
    pub tool_calls: u64,
}
