//! Session contracts (R26): an append-only event log; memory is the valid default.
//!
//! Two traits, one responsibility each. [`Session`] is the single append-only log the run
//! loop writes to — it never grows a second method for storage, async or a database.
//! [`SessionStore`] is what *opens* a log per run and reads recorded ones back: the loop
//! asks it for the log of the run it is about to drive, and the daemon asks it what is on
//! disk. Memory and the "disabled" null object implement both; the file store lives behind
//! the facade, so no OS call leaks into a component (R7).

use std::sync::Arc;

use crate::domain::error::Error;
use crate::domain::session::{SessionEntry, SessionRecord};

/// Storage for a session's append-only audit log. Optional: memory-only is a valid
/// default, and `NullSession` is the "disabled" null object (JigsawFlow §3.6).
pub trait Session: Send + Sync {
    fn append(&self, entry: SessionEntry);
    fn entries(&self) -> Vec<SessionEntry>;
}

/// Where a run's log lives (R26). `open` never fails: the record is written as the run
/// proceeds and an I/O failure must not convert a run into a failure of its own; the
/// implementation reports what it could not record instead. Reading is fallible, because
/// "this run was never recorded" and "this log is corrupt" are answers the caller acts on.
pub trait SessionStore: Send + Sync {
    /// The log for one run. Creating it is lazy (the first append creates the record).
    fn open(&self, run_id: &str) -> Arc<dyn Session>;

    /// Every run this store has recorded, sorted by run id. Empty when the store keeps
    /// nothing durable (memory).
    fn recorded(&self) -> Result<Vec<SessionRecord>, Error>;

    /// One run's entries, in append order. A missing or corrupt log is a typed error.
    fn replay(&self, run_id: &str) -> Result<Vec<SessionEntry>, Error>;
}
