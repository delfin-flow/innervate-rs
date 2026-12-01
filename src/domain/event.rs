//! Provider-neutral run events (R24) and the run outcome.
//!
//! Every `RunEvent` carries a per-run monotonic `seq`; note 03's reconnect/attach depends
//! on it. This is the event vocabulary the CLI and the socket both stream.

use serde::{Deserialize, Serialize};

use super::approval::{ApprovalId, ApprovalOutcome, ApprovalRequest};
use super::error::Error;
use super::tool::{ToolArguments, ToolId, ToolResult};
use super::usage::Usage;

/// A normalised provider stop reason (per message).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StopReason {
    Completed,
    ToolCall,
    MaxTokens,
    ContentFilter,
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
