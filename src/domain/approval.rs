//! Approval request and outcome (R20, R24): a bounded wait, three outcomes, fail closed.

use serde::{Deserialize, Serialize};

use super::tool::ToolCall;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct ApprovalId(pub u64);

impl ApprovalId {
    pub fn new(id: u64) -> Self {
        Self(id)
    }
}

/// An approval request with a bounded wait. The loop sets `wait_ms` from config and
/// applies it as a hard deadline; a client that never answers resolves to `Expired`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ApprovalRequest {
    pub id: ApprovalId,
    pub tool_call: ToolCall,
    pub wait_ms: u64,
    pub reason: String,
}

/// The three outcomes of an approval request (R20). Timeout and client loss both resolve
/// to `Expired` — never an implicit yes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ApprovalOutcome {
    Approved,
    Denied,
    Expired,
}
