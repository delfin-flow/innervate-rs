//! Session contract (R26): an append-only event log; memory is the valid default.

use crate::domain::session::SessionEntry;

/// Storage for a session's append-only audit log. Optional: memory-only is a valid
/// default, and `NullSession` is the "disabled" null object (JigsawFlow §3.6).
pub trait Session: Send + Sync {
    fn append(&self, entry: SessionEntry);
    fn entries(&self) -> Vec<SessionEntry>;
}
