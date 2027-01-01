//! The file-backed conversation store (D30): one NDJSON transcript per session id.
//!
//! Layout: `$XDG_STATE_HOME/innervate/conversations/<session_id>.ndjson`, falling back to
//! `~/.local/state/innervate/conversations/`. The directory is `0700` and owned by the effective
//! uid, each transcript is `0600`, and a session id is validated before it is ever turned into a
//! path — no user string is concatenated into a filename. A symlink or foreign-owned entry is
//! refused (R21).
//!
//! **Whole-transcript writes are atomic.** `save` serialises every `Message` as one newline-
//! terminated line, writes a private temp file in the same directory (`create_new` + `0600`),
//! and renames it over the transcript. A crash leaves either the previous committed transcript
//! or the new one, never a half-written mix. The reader still tolerates a torn trailing line
//! (dropped) while refusing middle corruption as a typed error (`conversation_corrupt`), so a
//! damaged transcript is never silently presented as a shorter conversation.
//!
//! **Construction is pure, preparation is lazy.** [`FileConversationStore::at`] /
//! [`FileConversationStore::from_state_dir`] only resolve the path; `prepare` verifies/creates
//! the private directory on the first `save`. `load` never creates anything: a missing directory
//! or transcript is an empty conversation.
//!
//! `unsafe` is confined to this OS seam (`libc::geteuid`, which std does not expose) — the
//! same relaxation the session and socket facades make, and only for the ownership check.

#![allow(unsafe_code)]

use std::fs::OpenOptions;
use std::io::Write;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::json;

use crate::contracts::conversation::ConversationStore;
use crate::domain::error::{Error, ErrorCode};
use crate::domain::message::Message;
use crate::domain::session_id::{is_valid_session_id, SESSION_ID_RULES};

/// The state directory this store owns, below the XDG state root.
const STATE_SUBDIR: &str = "innervate";
/// The conversations directory name (one NDJSON file per session id inside it).
pub const CONVERSATIONS_SUBDIR: &str = "conversations";
/// The transcript file extension.
pub const LOG_EXTENSION: &str = "ndjson";

/// Sequence for unique temp names within this process.
static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// The file-backed conversation store: a directory of whole-transcript NDJSON files.
pub struct FileConversationStore {
    dir: PathBuf,
}

impl FileConversationStore {
    /// A store rooted at an explicit directory (tests). No I/O.
    pub fn at(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    /// A store rooted at the XDG state directory.
    pub fn from_state_dir() -> Result<Self, Error> {
        Ok(Self::at(state_conversations_dir()?))
    }

    /// The directory this store reads and writes.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Create the directory `0700` and verify it is private. Runs on the write path before a
    /// transcript is written (R21). Lazy: constructing the store touches nothing.
    pub fn prepare(&self) -> Result<(), Error> {
        std::fs::create_dir_all(&self.dir).map_err(|e| {
            conversation_error(
                "conversation_dir_create",
                format!("cannot create conversation dir {}: {e}", self.dir.display()),
            )
        })?;
        if let Some(parent) = self.dir.parent() {
            // The `innervate` state directory belongs to us too; keep the whole path private.
            let _ = std::fs::set_permissions(parent, permissions(0o700));
        }
        std::fs::set_permissions(&self.dir, permissions(0o700)).map_err(|e| {
            conversation_error(
                "conversation_dir_perms",
                format!("cannot set 0700 on {}: {e}", self.dir.display()),
            )
        })?;

        let meta = std::fs::symlink_metadata(&self.dir).map_err(|e| {
            conversation_error(
                "conversation_dir_stat",
                format!("cannot stat conversation dir {}: {e}", self.dir.display()),
            )
        })?;
        if meta.file_type().is_symlink() || !meta.is_dir() {
            return Err(conversation_error(
                "conversation_dir_type",
                format!(
                    "conversation dir is not a real directory: {}",
                    self.dir.display()
                ),
            ));
        }
        let uid = unsafe { libc::geteuid() };
        if meta.uid() != uid {
            return Err(conversation_error(
                "conversation_dir_owner",
                format!(
                    "conversation dir is owned by uid {} (expected {uid}): {}",
                    meta.uid(),
                    self.dir.display()
                ),
            ));
        }
        if meta.mode() & 0o777 != 0o700 {
            return Err(conversation_error(
                "conversation_dir_perms",
                format!(
                    "conversation dir is mode {:04o} (expected 0700): {}",
                    meta.mode() & 0o777,
                    self.dir.display()
                ),
            ));
        }
        Ok(())
    }

    /// The transcript path for a validated session id.
    fn path_for(&self, session_id: &str) -> Result<PathBuf, Error> {
        if !is_valid_session_id(session_id) {
            return Err(conversation_error(
                "session_invalid_id",
                format!("not a valid session id: {session_id:?} ({SESSION_ID_RULES})"),
            ));
        }
        Ok(self.dir.join(format!("{session_id}.{LOG_EXTENSION}")))
    }

    /// Verify an existing directory entry before reading/writing: no symlink, a real file, ours.
    fn check_existing_file(path: &Path) -> Result<(), Error> {
        match std::fs::symlink_metadata(path) {
            Ok(meta) => {
                if meta.file_type().is_symlink() || !meta.is_file() {
                    return Err(conversation_error(
                        "conversation_file_type",
                        format!(
                            "conversation transcript is not a real file: {}",
                            path.display()
                        ),
                    ));
                }
                let uid = unsafe { libc::geteuid() };
                if meta.uid() != uid {
                    return Err(conversation_error(
                        "conversation_owner",
                        format!(
                            "conversation transcript is owned by uid {} (expected {uid}): {}",
                            meta.uid(),
                            path.display()
                        ),
                    ));
                }
                Ok(())
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(conversation_error(
                "conversation_stat",
                format!(
                    "cannot stat conversation transcript {}: {e}",
                    path.display()
                ),
            )),
        }
    }

    /// Verify the directory is safe to read from (without creating it). `false` = absent.
    fn readable_dir(&self) -> Result<bool, Error> {
        match std::fs::symlink_metadata(&self.dir) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(conversation_error(
                "conversation_dir_stat",
                format!("cannot stat conversation dir {}: {e}", self.dir.display()),
            )),
            Ok(meta) => {
                if meta.file_type().is_symlink() || !meta.is_dir() {
                    return Err(conversation_error(
                        "conversation_dir_type",
                        format!(
                            "conversation dir is not a real directory: {}",
                            self.dir.display()
                        ),
                    ));
                }
                let uid = unsafe { libc::geteuid() };
                if meta.uid() != uid {
                    return Err(conversation_error(
                        "conversation_dir_owner",
                        format!(
                            "conversation dir is owned by uid {} (expected {uid}): {}",
                            meta.uid(),
                            self.dir.display()
                        ),
                    ));
                }
                Ok(true)
            }
        }
    }
}

impl ConversationStore for FileConversationStore {
    fn load(&self, session_id: &str) -> Result<Vec<Message>, Error> {
        let path = self.path_for(session_id)?;
        if !self.readable_dir()? {
            return Ok(Vec::new());
        }
        Self::check_existing_file(&path)?;
        let bytes = match std::fs::read(&path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => {
                return Err(conversation_error(
                    "conversation_read",
                    format!(
                        "cannot read conversation transcript {}: {e}",
                        path.display()
                    ),
                ))
            }
        };
        decode_messages(&path, &bytes)
    }

    fn save(&self, session_id: &str, messages: &[Message]) -> Result<(), Error> {
        let path = self.path_for(session_id)?;
        self.prepare()?;
        Self::check_existing_file(&path)?;

        let mut bytes = Vec::new();
        for message in messages {
            let line = serde_json::to_vec(message).map_err(|e| {
                conversation_error(
                    "conversation_encode",
                    format!("cannot encode conversation message: {e}"),
                )
            })?;
            bytes.extend_from_slice(&line);
            bytes.push(b'\n');
        }

        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp_path = self
            .dir
            .join(format!(".{session_id}.{}.{seq}.tmp", std::process::id()));
        let write_result = (|| -> Result<(), Error> {
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&tmp_path)
                .map_err(|e| {
                    conversation_error(
                        "conversation_write",
                        format!(
                            "cannot create conversation temp file {}: {e}",
                            tmp_path.display()
                        ),
                    )
                })?;
            file.write_all(&bytes).map_err(|e| {
                conversation_error(
                    "conversation_write",
                    format!("cannot write conversation transcript: {e}"),
                )
            })?;
            file.flush().map_err(|e| {
                conversation_error(
                    "conversation_write",
                    format!("cannot flush conversation transcript: {e}"),
                )
            })?;
            drop(file);
            std::fs::rename(&tmp_path, &path).map_err(|e| {
                conversation_error(
                    "conversation_write",
                    format!(
                        "cannot replace conversation transcript {}: {e}",
                        path.display()
                    ),
                )
            })
        })();
        if write_result.is_err() {
            let _ = std::fs::remove_file(&tmp_path);
        }
        write_result
    }
}

fn decode_messages(path: &Path, bytes: &[u8]) -> Result<Vec<Message>, Error> {
    // A crash can leave one trailing line without its newline: drop that tail, never the file.
    let complete = match bytes.iter().rposition(|b| *b == b'\n') {
        Some(last) => &bytes[..=last],
        None => &bytes[..0],
    };

    let mut messages = Vec::new();
    for (index, line) in complete.split(|b| *b == b'\n').enumerate() {
        if line.is_empty() {
            continue;
        }
        match serde_json::from_slice::<Message>(line) {
            Ok(message) => messages.push(message),
            Err(e) => {
                return Err(conversation_error(
                    "conversation_corrupt",
                    format!(
                        "conversation transcript {} is corrupt (line {}): {e}",
                        path.display(),
                        index + 1
                    ),
                ))
            }
        }
    }
    Ok(messages)
}

/// The conversations directory: `$XDG_STATE_HOME/innervate/conversations`, else
/// `~/.local/state/innervate/conversations`.
pub fn state_conversations_dir() -> Result<PathBuf, Error> {
    let state = if let Some(xdg) = std::env::var_os("XDG_STATE_HOME") {
        PathBuf::from(xdg)
    } else if let Some(home) = std::env::var_os("HOME") {
        PathBuf::from(home).join(".local").join("state")
    } else {
        return Err(conversation_error(
            "conversation_dir_unresolved",
            "neither XDG_STATE_HOME nor HOME is set: the conversation dir cannot be resolved"
                .to_string(),
        ));
    };
    Ok(state.join(STATE_SUBDIR).join(CONVERSATIONS_SUBDIR))
}

fn conversation_error(kind: &str, message: String) -> Error {
    Error::with_detail(
        ErrorCode::Internal,
        json!({ "kind": kind, "message": message }),
    )
}

fn permissions(mode: u32) -> std::fs::Permissions {
    use std::os::unix::fs::PermissionsExt;
    std::fs::Permissions::from_mode(mode)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::tool::{ToolArguments, ToolCall, ToolId, ToolResult};

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "innervate-conversations-{}-{tag}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    fn store(tag: &str) -> (FileConversationStore, PathBuf) {
        let root = temp_dir(tag);
        let store = FileConversationStore::at(root.join(CONVERSATIONS_SUBDIR));
        store.prepare().expect("prepare");
        (store, root)
    }

    fn transcript() -> Vec<Message> {
        let call = ToolCall {
            id: ToolId::new("c1"),
            name: "echo".into(),
            arguments: ToolArguments::from_json(json!({ "msg": "hi" })),
        };
        let result = ToolResult {
            call_id: ToolId::new("c1"),
            output: json!({ "echoed": "hi" }),
            meta: None,
        };
        vec![
            Message::system("instructions"),
            Message::user("hi"),
            Message::assistant_tool_calls(vec![call]),
            Message::tool_result(result),
            Message::assistant_text("done"),
        ]
    }

    #[test]
    fn a_transcript_round_trips_and_save_replaces_the_whole_file() {
        let (store, _root) = store("round-trip");
        let messages = transcript();
        store.save("alpha", &messages).expect("save");
        assert_eq!(store.load("alpha").expect("load"), messages);

        let replaced = vec![Message::user("new"), Message::assistant_text("answer")];
        store.save("alpha", &replaced).expect("replace");
        assert_eq!(store.load("alpha").expect("load"), replaced);
    }

    #[test]
    fn a_missing_transcript_or_directory_is_empty() {
        let root = temp_dir("missing");
        let store = FileConversationStore::at(root.join(CONVERSATIONS_SUBDIR));
        assert!(store.load("absent").expect("load missing").is_empty());
        assert!(
            !store.dir().exists(),
            "load never creates the conversations directory"
        );

        store.prepare().expect("prepare");
        assert!(store.load("absent").expect("load missing").is_empty());
        assert!(!store.dir().join("absent.ndjson").exists());
    }

    #[test]
    fn the_directory_is_0700_and_each_transcript_is_0600() {
        let (store, _root) = store("modes");
        store.save("modes", &[Message::user("hi")]).expect("save");

        let dir_meta = std::fs::metadata(store.dir()).expect("dir metadata");
        assert_eq!(dir_meta.mode() & 0o777, 0o700);
        let file_meta = std::fs::metadata(store.dir().join("modes.ndjson")).expect("transcript");
        assert_eq!(file_meta.mode() & 0o777, 0o600);
        assert_eq!(file_meta.uid(), unsafe { libc::geteuid() });
    }

    #[test]
    fn a_symlinked_transcript_or_directory_is_refused() {
        let (store, root) = store("symlink-file");
        let elsewhere = root.join("elsewhere.ndjson");
        std::fs::write(&elsewhere, b"").expect("write target");
        let link = store.dir().join("linked.ndjson");
        std::os::unix::fs::symlink(&elsewhere, &link).expect("symlink");

        let error = store.load("linked").expect_err("load refuses symlink");
        assert_eq!(
            error.detail().expect("detail")["kind"],
            "conversation_file_type"
        );
        let error = store
            .save("linked", &[Message::user("x")])
            .expect_err("save refuses symlink");
        assert_eq!(
            error.detail().expect("detail")["kind"],
            "conversation_file_type"
        );

        let target = root.join("real-dir");
        std::fs::create_dir_all(&target).expect("target dir");
        let link_dir = root.join("linked-dir");
        std::os::unix::fs::symlink(&target, &link_dir).expect("dir symlink");
        let linked_store = FileConversationStore::at(&link_dir);
        let error = linked_store
            .load("alpha")
            .expect_err("load refuses symlinked dir");
        assert_eq!(
            error.detail().expect("detail")["kind"],
            "conversation_dir_type"
        );
        assert!(linked_store.save("alpha", &[Message::user("x")]).is_err());
    }

    #[test]
    fn a_torn_trailing_line_is_dropped_and_middle_corruption_is_refused() {
        let (store, _root) = store("corrupt");
        let messages = vec![Message::user("one"), Message::assistant_text("two")];
        store.save("s", &messages).expect("save");
        let path = store.dir().join("s.ndjson");

        // A crash tail without a newline is dropped; the committed prefix remains.
        let mut bytes = std::fs::read(&path).expect("read");
        bytes.extend_from_slice(br#"{"role":"User","content":{"Text":{"te"#);
        std::fs::write(&path, &bytes).expect("write torn tail");
        assert_eq!(store.load("s").expect("load with torn tail"), messages);

        // A hole in the middle is a typed error, never a silently shorter conversation.
        let mut bytes = std::fs::read(&path).expect("read");
        bytes.extend_from_slice(b"{ not json }\n");
        bytes.extend_from_slice(&serde_json::to_vec(&Message::user("three")).expect("serialise"));
        bytes.push(b'\n');
        std::fs::write(&path, &bytes).expect("write corrupt middle");
        let error = store.load("s").expect_err("load refuses corruption");
        assert_eq!(
            error.detail().expect("detail")["kind"],
            "conversation_corrupt"
        );
    }

    #[test]
    fn session_ids_are_validated_before_they_become_paths() {
        let (store, root) = store("validation");
        let too_long = "x".repeat(crate::domain::session_id::SESSION_ID_MAX + 1);
        for bad in ["", "../escape", "a/b", ".hidden", "a b", too_long.as_str()] {
            for outcome in [
                store.load(bad).map(|_| ()),
                store.save(bad, &[Message::user("x")]),
            ] {
                let error = outcome.expect_err("invalid id refused");
                assert_eq!(
                    error.detail().expect("detail")["kind"],
                    "session_invalid_id",
                    "{bad:?}"
                );
            }
        }
        for good in ["alpha", "run_1", "a.b-c"] {
            store.save(good, &[Message::user("x")]).expect("valid id");
            assert_eq!(store.load(good).expect("load valid").len(), 1);
        }
        assert!(!root.join("escape.ndjson").exists());
    }

    #[test]
    fn the_state_dir_resolves_from_the_environment() {
        let dir = state_conversations_dir().expect("state dir");
        assert!(dir.ends_with(format!("{STATE_SUBDIR}/{CONVERSATIONS_SUBDIR}")));
    }
}
