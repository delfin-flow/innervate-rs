//! Session-id rules (D30): the filename boundary for conversation transcripts.

/// A session id is a filename: bound it well below `NAME_MAX` (the same limit as a run id).
pub const SESSION_ID_MAX: usize = 128;

/// The client-facing spelling of the session-id rules, shared by the CLI and the facade errors.
pub const SESSION_ID_RULES: &str =
    "a session id must be 1-128 characters from [A-Za-z0-9._-] and must not start with `.`";

/// Whether `session_id` may become a transcript filename (D30). No separator, no traversal,
/// no dot file.
pub fn is_valid_session_id(session_id: &str) -> bool {
    !session_id.is_empty()
        && session_id.len() <= SESSION_ID_MAX
        && !session_id.starts_with('.')
        && session_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_ids_follow_the_filename_rules() {
        for good in ["alpha", "run_1", "a.b-c", "A1._-z"] {
            assert!(is_valid_session_id(good), "{good:?} is valid");
        }
        let too_long = "x".repeat(SESSION_ID_MAX + 1);
        for bad in [
            "",
            "../escape",
            "a/b",
            ".hidden",
            "..",
            ".",
            "a b",
            "a\nb",
            too_long.as_str(),
        ] {
            assert!(!is_valid_session_id(bad), "{bad:?} must not be an id");
        }
    }
}
