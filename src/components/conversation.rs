//! Conversation storage (D30): the memory implementation (default) and its null object.
//!
//! Memory is a valid default for the daemon's lifetime: the transcript survives between runs
//! of the process and vanishes when the daemon stops. The file store is the optional durability,
//! behind the facade.

use std::collections::HashMap;
use std::sync::Mutex;

use serde_json::json;

use crate::contracts::conversation::ConversationStore;
use crate::domain::error::{Error, ErrorCode};
use crate::domain::message::Message;
use crate::domain::session_id::{is_valid_session_id, SESSION_ID_RULES};

/// The in-memory conversation store: one transcript per session id for the process lifetime.
#[derive(Default)]
pub struct MemoryConversation {
    conversations: Mutex<HashMap<String, Vec<Message>>>,
}

impl MemoryConversation {
    pub fn new() -> Self {
        Self::default()
    }
}

fn invalid_id(session_id: &str) -> Error {
    Error::with_detail(
        ErrorCode::Internal,
        json!({
            "kind": "session_invalid_id",
            "message": format!("not a valid session id: {session_id:?} ({SESSION_ID_RULES})"),
        }),
    )
}

impl ConversationStore for MemoryConversation {
    fn load(&self, session_id: &str) -> Result<Vec<Message>, Error> {
        if !is_valid_session_id(session_id) {
            return Err(invalid_id(session_id));
        }
        Ok(self
            .conversations
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(session_id)
            .cloned()
            .unwrap_or_default())
    }

    fn save(&self, session_id: &str, messages: &[Message]) -> Result<(), Error> {
        if !is_valid_session_id(session_id) {
            return Err(invalid_id(session_id));
        }
        self.conversations
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(session_id.to_string(), messages.to_vec());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_conversation_round_trips_and_missing_is_empty() {
        let store = MemoryConversation::new();
        assert!(store.load("alpha").expect("missing is empty").is_empty());

        let messages = vec![
            Message::user("first"),
            Message::assistant_text("answer"),
            Message::user("second"),
        ];
        store.save("alpha", &messages).expect("save");
        assert_eq!(store.load("alpha").expect("load"), messages);
        assert!(store.load("beta").expect("separate session").is_empty());
    }

    #[test]
    fn memory_conversation_validates_the_session_id() {
        let store = MemoryConversation::new();
        let error = store.load("../escape").expect_err("invalid id refused");
        assert_eq!(
            error.detail().expect("detail")["kind"],
            "session_invalid_id"
        );
        let error = store
            .save("../escape", &[Message::user("x")])
            .expect_err("invalid id refused");
        assert_eq!(
            error.detail().expect("detail")["kind"],
            "session_invalid_id"
        );
    }
}
