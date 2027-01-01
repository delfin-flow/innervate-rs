//! The context policy seam (D38): invoked before each provider request.
//!
//! Two engine implementations ship (`domain::context::{PruneContextPolicy, NoContextPolicy}`);
//! a host embedding the crate may supply its own policy on the run request, which wins over
//! the configured engine policy.

use crate::domain::context::ContextOutcome;
use crate::domain::message::Message;

/// A context-management policy: given the message list about to be dispatched and the
/// declared window for the effective model (if any), return the list to send.
pub trait ContextPolicy: Send + Sync {
    /// Stable name recorded in the context-policy session entry.
    fn name(&self) -> &str;

    /// Apply the policy. Pure and deterministic: the same input produces the same outcome.
    fn apply(&self, messages: &[Message], window_tokens: Option<u64>) -> ContextOutcome;
}
