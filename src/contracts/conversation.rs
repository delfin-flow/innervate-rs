//! Conversation session contracts (D30): an engine-owned transcript that spans runs.
//!
//! The provider protocol is stateless — every turn resends the full message history — so the
//! conversation belongs to innervate. [`ConversationStore`] keeps one named, ordered transcript
//! of [`Message`]s per session id; the run loop loads it at start and saves it only on a clean
//! finish. Memory and file implementations fill the contract; the file layout is behind the
//! facade (R7).

use crate::domain::error::Error;
use crate::domain::message::Message;

pub use crate::domain::session_id::{is_valid_session_id, SESSION_ID_MAX, SESSION_ID_RULES};

/// One named conversation transcript (D30). `load` of a missing session is an empty transcript;
/// an unreadable or corrupt one is a typed error. `save` replaces the whole transcript atomically
/// at the store's durability level (process memory, or a file facade).
pub trait ConversationStore: Send + Sync {
    fn load(&self, session_id: &str) -> Result<Vec<Message>, Error>;
    fn save(&self, session_id: &str, messages: &[Message]) -> Result<(), Error>;
}
