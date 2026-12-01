//! Policy contract (R13): host-owned authorisation, immutable for the run.

use crate::domain::policy::{PolicyDecision, PolicySnapshot};
use crate::domain::tool::ToolCall;

/// Decides whether one complete tool call may run, against the run's immutable snapshot.
pub trait Policy: Send + Sync {
    fn authorize(&self, call: &ToolCall, snapshot: &PolicySnapshot) -> PolicyDecision;
}
