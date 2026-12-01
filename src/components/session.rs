//! Session storage (R26): the memory implementation (default) and the null object.

use std::sync::Mutex;

use crate::contracts::session::Session;
use crate::domain::session::SessionEntry;

/// The in-memory append-only session log (the valid default; file storage is note 04).
#[derive(Default)]
pub struct MemorySession {
    entries: Mutex<Vec<SessionEntry>>,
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

/// The "disabled" null object (JigsawFlow §3.6): satisfies the contract, stores nothing.
#[derive(Default)]
pub struct NullSession;

impl Session for NullSession {
    fn append(&self, _entry: SessionEntry) {}

    fn entries(&self) -> Vec<SessionEntry> {
        Vec::new()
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
    fn null_session_never_stores() {
        let session = NullSession;
        session.append(SessionEntry {
            timestamp_ms: 1,
            kind: SessionEntryKind::Input(Message::user("hi")),
        });
        assert!(session.entries().is_empty());
    }
}
