//! ApprovalSource contract (R20): who answers an approval request.

use std::future::Future;
use std::pin::Pin;

use crate::domain::approval::{ApprovalOutcome, ApprovalRequest};

/// The party that answers an approval request (the approval CLI in note 03/04).
///
/// Implementations may block; the loop applies the bounded wait and treats a non-answer
/// as `Expired` — fail closed, never an implicit yes.
pub trait ApprovalSource: Send + Sync {
    fn request<'a>(
        &'a self,
        request: &'a ApprovalRequest,
    ) -> Pin<Box<dyn Future<Output = ApprovalOutcome> + Send + 'a>>;
}
