//! ApprovalSource contract (R20): who answers an approval request.

use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::domain::approval::{ApprovalOutcome, ApprovalRequest};

/// The party that answers an approval request (the approval CLI in note 03/04).
///
/// Implementations may block; the loop applies the bounded wait and treats a non-answer
/// as `Expired` — fail closed, never an implicit yes.
pub trait ApprovalSource: Send + Sync {
    /// A fresh, unique approval token for one request, generated *before* the request event
    /// is emitted so a client can echo it back in its response (R20: late/duplicate
    /// responses are ignored deterministically).
    fn next_token(&self) -> String {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        COUNTER.fetch_add(1, Ordering::Relaxed).to_string()
    }

    fn request<'a>(
        &'a self,
        request: &'a ApprovalRequest,
    ) -> Pin<Box<dyn Future<Output = ApprovalOutcome> + Send + 'a>>;
}

/// The runtime-facing half of the approval protocol: the daemon routes a client's
/// `approval.respond` to the pending approval the [`ApprovalSource`] is waiting on, and
/// fail-closes a run's pending approvals when its client disconnects (R20).
///
/// This is a separate contract because it is cross-process machinery, not the loop's
/// in-process question of "who answers".
pub trait ApprovalRegistry: Send + Sync {
    /// Associate a token (seen in a run's `ApprovalRequired` event) with that run.
    fn bind(&self, run_id: &str, token: &str);
    /// Resolve a pending approval. Returns `false` for a late/duplicate/mismatched response,
    /// which the caller ignores deterministically.
    fn respond(&self, run_id: &str, call_id: &str, token: &str, outcome: ApprovalOutcome) -> bool;
    /// Fail-closed: resolve every pending approval for a run as `Expired` (used when the
    /// run's client disconnects).
    fn abort_run(&self, run_id: &str);
}
