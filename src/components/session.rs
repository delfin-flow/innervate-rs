//! Session storage (R26): the memory implementation (default) and the null object.
//!
//! Memory is a *valid* default, not a stub: one shared log for the whole embedder, which is
//! exactly the pre-file behaviour (the daemon's runs vanish with it). The file store is the
//! optional durability, behind the facade.

use std::sync::{Arc, Mutex};

use crate::contracts::session::{Session, SessionStore};
use crate::domain::error::{Error, ErrorCode};
use crate::domain::session::{SessionEntry, SessionRecord};

/// The in-memory append-only session log (the valid default).
///
/// The entry buffer is shared through an `Arc` so a run-scoped handle opened by the loop
/// writes into the same log the host is holding: in memory there is one log, not one per run.
#[derive(Default)]
pub struct MemorySession {
    entries: Arc<Mutex<Vec<SessionEntry>>>,
}

impl MemorySession {
    pub fn new() -> Self {
        Self::default()
    }

    fn view(&self) -> Arc<dyn Session> {
        Arc::new(MemorySession {
            entries: Arc::clone(&self.entries),
        })
    }
}

impl Session for MemorySession {
    fn append(&self, entry: SessionEntry) {
        self.entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(entry);
    }

    fn entries(&self) -> Vec<SessionEntry> {
        self.entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }
}

impl SessionStore for MemorySession {
    fn open(&self, _run_id: &str) -> Arc<dyn Session> {
        self.view()
    }

    /// Nothing durable was recorded: memory keeps no run identity, so the daemon's
    /// `sessions` listing is the in-memory registry alone (unchanged behaviour).
    fn recorded(&self) -> Result<Vec<SessionRecord>, Error> {
        Ok(Vec::new())
    }

    fn replay(&self, run_id: &str) -> Result<Vec<SessionEntry>, Error> {
        Err(Error::with_detail(
            ErrorCode::Internal,
            serde_json::json!({
                "kind": "session_not_recorded",
                "message": format!(
                    "run {run_id} has no recorded log: the session store is memory-only"
                ),
            }),
        ))
    }
}

/// The "disabled" null object (JigsawFlow §3.6): satisfies both contracts, stores nothing.
#[derive(Default)]
pub struct NullSession;

impl Session for NullSession {
    fn append(&self, _entry: SessionEntry) {}

    fn entries(&self) -> Vec<SessionEntry> {
        Vec::new()
    }
}

impl SessionStore for NullSession {
    fn open(&self, _run_id: &str) -> Arc<dyn Session> {
        Arc::new(NullSession)
    }

    fn recorded(&self) -> Result<Vec<SessionRecord>, Error> {
        Ok(Vec::new())
    }

    fn replay(&self, run_id: &str) -> Result<Vec<SessionEntry>, Error> {
        Err(Error::with_detail(
            ErrorCode::Internal,
            serde_json::json!({
                "kind": "session_not_recorded",
                "message": format!("run {run_id} has no recorded log: session storage is disabled"),
            }),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::message::{Message, MessageContent};
    use crate::domain::session::SessionEntryKind;

    #[test]
    fn memory_session_appends_in_order() {
        let session = MemorySession::default();
        session.append(SessionEntry {
            timestamp_ms: 1,
            kind: SessionEntryKind::Input(Message::user("hi")),
        });
        session.append(SessionEntry {
            timestamp_ms: 2,
            kind: SessionEntryKind::Assistant(Message {
                role: crate::domain::message::Role::Assistant,
                content: MessageContent::Text {
                    text: "hello".into(),
                },
            }),
        });
        let entries = session.entries();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].timestamp_ms, 1);
        assert_eq!(entries[1].timestamp_ms, 2);
    }

    #[test]
    fn a_run_scoped_handle_writes_into_the_one_memory_log() {
        let store = MemorySession::default();
        let run = store.open("run-1");
        run.append(SessionEntry {
            timestamp_ms: 3,
            kind: SessionEntryKind::Input(Message::user("hi")),
        });
        assert_eq!(store.entries().len(), 1);
        assert!(store.recorded().expect("memory lists nothing").is_empty());
        assert!(store.replay("run-1").is_err());
    }

    #[test]
    fn null_session_never_stores() {
        let session = NullSession;
        session.append(SessionEntry {
            timestamp_ms: 1,
            kind: SessionEntryKind::Input(Message::user("hi")),
        });
        assert!(session.entries().is_empty());
        assert!(session.open("run-1").entries().is_empty());
        assert!(session.recorded().expect("null lists nothing").is_empty());
        assert!(session.replay("run-1").is_err());
    }
}
