//! Policy contract (R13): host-owned authorisation, immutable for the run.

use crate::domain::effect::Effect;
use crate::domain::policy::{PolicyDecision, PolicySnapshot};
use crate::domain::tool::ToolCall;

/// Decides whether one complete tool call may run, against the run's immutable snapshot.
///
/// The call arrives with the resource already canonicalised (R14 step 2) and the tool's declared
/// effect, so the policy authorises the object that will actually be opened rather than a string
/// the model chose (R15).
pub trait Policy: Send + Sync {
    fn authorize(
        &self,
        call: &ToolCall,
        effect: Effect,
        resource: Option<&str>,
        snapshot: &PolicySnapshot,
    ) -> PolicyDecision;
}
