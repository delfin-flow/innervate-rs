//! The file-backed session store (R26): an append-only NDJSON log, one file per run.
//!
//! Layout: `$XDG_STATE_HOME/innervate/sessions/<run_id>.ndjson`, falling back to
//! `~/.local/state/innervate/sessions/`. The directory is `0700` and owned by the effective
//! uid, each log is `0600`, and a run id is validated before it is ever turned into a path —
//! no user string is concatenated into a filename. `prepare` refuses to write when the
//! directory cannot be made private (R21).
//!
//! **Construction is pure, preparation is lazy.** [`FileSessionStore::at`] /
//! [`FileSessionStore::from_state_dir`] only resolve the path; the `0700` verification runs on
//! the first append and its success is cached in the run's append handle (Lightweight
//! Initialization Pattern, JigsawFlow §5). Boot therefore performs no file-system work while it
//! constructs the store, and the R21 guarantee still holds: `prepare` runs before the first byte
//! of a record is written, so a directory that cannot be made private is never written into.
//!
//! **A record is an entry, not a prompt.** One line per [`SessionEntry`], newline-terminated,
//! appended in the loop's order: input, provider selection, assistant turns, tool calls,
//! policy decisions and their resolutions, transformed tool results, and the outcome. The raw
//! tool output is never here (R15/R26) and neither is a credential: the log carries what the
//! contract defines, nothing read from the environment (R21).
//!
//! **Durability policy — no fsync per entry.** Each append is one `write_all` of a complete
//! newline-terminated line, so the record lands in the kernel page cache and no partial line
//! can be *interleaved* with another. An `fsync` per entry would put a disk round trip in the
//! run loop for an audit log whose tail a crash may lose anyway; instead the reader tolerates
//! exactly the crash case — a trailing line without its newline is dropped — and `replay`
//! refuses a log with a hole in the middle rather than pretending it read a whole run. A clean
//! process exit (and the daemon's `stop`) flushes the cache, which is the restart case the
//! story cares about.
//!
//! `unsafe` is confined to this OS seam (`libc::geteuid`, which std does not expose) — the
//! same relaxation the socket facade makes, and only for the ownership check.

#![allow(unsafe_code)]

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use serde_json::json;

use crate::contracts::session::{Session, SessionStore};
use crate::domain::error::{Error, ErrorCode};
use crate::domain::session::{SessionEntry, SessionRecord, SessionState};

/// The state directory this store owns, below the XDG state root.
const STATE_SUBDIR: &str = "innervate";
/// The sessions directory name (one NDJSON file per run inside it).
pub const SESSIONS_SUBDIR: &str = "sessions";
/// The log file extension.
pub const LOG_EXTENSION: &str = "ndjson";
/// A run id is a filename: bound it well below `NAME_MAX`.
const RUN_ID_MAX: usize = 128;

/// The file-backed store: a directory of append-only logs.
pub struct FileSessionStore {
    dir: PathBuf,
}

impl FileSessionStore {
    /// A store rooted at an explicit directory (tests, and the CLI's read path). No I/O.
    pub fn at(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    /// A store rooted at the XDG state directory.
    pub fn from_state_dir() -> Result<Self, Error> {
        Ok(Self::at(state_sessions_dir()?))
    }

    /// The directory this store reads and writes.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Create the directory `0700` and verify it is private. This is the write path: a state
    /// directory that cannot be made `0700` or that belongs to another uid is refused before a
    /// single record is written (R21). Lazy: [`Session::append`] calls it on the first append of a
    /// run, so constructing the store touches nothing.
    pub fn prepare(&self) -> Result<(), Error> {
        std::fs::create_dir_all(&self.dir).map_err(|e| {
            session_error(
                "session_dir_create",
                format!("cannot create session dir {}: {e}", self.dir.display()),
            )
        })?;
        if let Some(parent) = self.dir.parent() {
            // The `innervate` state directory belongs to us too; keep the whole path private.
            let _ = std::fs::set_permissions(parent, permissions(0o700));
        }
        std::fs::set_permissions(&self.dir, permissions(0o700)).map_err(|e| {
            session_error(
                "session_dir_perms",
                format!("cannot set 0700 on {}: {e}", self.dir.display()),
            )
        })?;

        let meta = std::fs::symlink_metadata(&self.dir).map_err(|e| {
            session_error(
                "session_dir_stat",
                format!("cannot stat session dir {}: {e}", self.dir.display()),
            )
        })?;
        if meta.file_type().is_symlink() || !meta.is_dir() {
            return Err(session_error(
                "session_dir_type",
                format!(
                    "session dir is not a real directory: {}",
                    self.dir.display()
                ),
            ));
        }
        let uid = unsafe { libc::geteuid() };
        if meta.uid() != uid {
            return Err(session_error(
                "session_dir_owner",
                format!(
                    "session dir is owned by uid {} (expected {uid}): {}",
                    meta.uid(),
                    self.dir.display()
                ),
            ));
        }
        if meta.mode() & 0o777 != 0o700 {
            return Err(session_error(
                "session_dir_perms",
                format!(
                    "session dir is mode {:04o} (expected 0700): {}",
                    meta.mode() & 0o777,
                    self.dir.display()
                ),
            ));
        }
        Ok(())
    }

    /// The log path for a validated run id.
    fn path_for(&self, run_id: &str) -> Result<PathBuf, Error> {
        validate_run_id(run_id)?;
        Ok(self.dir.join(format!("{run_id}.{LOG_EXTENSION}")))
    }
}

impl SessionStore for FileSessionStore {
    fn open(&self, run_id: &str) -> Arc<dyn Session> {
        Arc::new(FileSession {
            store: FileSessionStore {
                dir: self.dir.clone(),
            },
            run_id: run_id.to_string(),
            handle: Mutex::new(None),
            prepared: OnceLock::new(),
            unrecorded: Mutex::new(Vec::new()),
            reported: Mutex::new(false),
        })
    }

    fn recorded(&self) -> Result<Vec<SessionRecord>, Error> {
        let read_dir = match std::fs::read_dir(&self.dir) {
            Ok(read_dir) => read_dir,
            // No directory means nothing was ever recorded — an empty listing, not an error.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => {
                return Err(session_error(
                    "session_dir_read",
                    format!("cannot read session dir {}: {e}", self.dir.display()),
                ))
            }
        };

        let mut records = Vec::new();
        for entry in read_dir {
            let entry = entry.map_err(|e| {
                session_error(
                    "session_dir_read",
                    format!("cannot read session dir {}: {e}", self.dir.display()),
                )
            })?;
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some(LOG_EXTENSION) {
                continue;
            }
            let Some(run_id) = path.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            // A listing tolerates a damaged log the same way a reader does: report what can
            // be read. `replay` is the surface that refuses a corrupt one.
            let entries = read_entries(&path, Strictness::Tolerant)?;
            records.push(SessionRecord {
                run_id: run_id.to_string(),
                state: SessionState::of(entries.last().map(|e| &e.kind), entries.len()),
                entries: entries.len() as u64,
                started_ms: entries.first().map(|e| e.timestamp_ms).unwrap_or(0),
                updated_ms: entries.last().map(|e| e.timestamp_ms).unwrap_or(0),
            });
        }
        records.sort_by(|a, b| a.run_id.cmp(&b.run_id));
        Ok(records)
    }

    fn replay(&self, run_id: &str) -> Result<Vec<SessionEntry>, Error> {
        let path = self.path_for(run_id)?;
        if !path.exists() {
            return Err(not_recorded(run_id));
        }
        read_entries(&path, Strictness::Strict)
    }
}

/// One run's log: a cached append handle plus what could not be written.
struct FileSession {
    store: FileSessionStore,
    run_id: String,
    /// The append handle, opened on the first append (`create_new` + `0600`).
    handle: Mutex<Option<File>>,
    /// The lazy first-access initialisation of the store's directory, cached — including a
    /// refusal, so a directory that cannot be made private is not retried on every append.
    prepared: OnceLock<Result<(), Error>>,
    /// Entries the file system refused. They are shown to the host but are not on disk.
    unrecorded: Mutex<Vec<SessionEntry>>,
    /// At most one stderr line about a failed append: a broken disk must not flood the log.
    reported: Mutex<bool>,
}

impl FileSession {
    fn report(&self, error: &dyn std::fmt::Display) {
        let mut reported = self.reported.lock().unwrap_or_else(|p| p.into_inner());
        if !*reported {
            *reported = true;
            eprintln!("innervate: cannot record session {}: {error}", self.run_id);
        }
    }

    /// Prepare the store's directory once per run, on first access, and cache the outcome.
    fn ensure_prepared(&self) -> Result<(), Error> {
        match self.prepared.get_or_init(|| self.store.prepare()) {
            Ok(()) => Ok(()),
            Err(error) => Err(error.clone()),
        }
    }

    /// Open the append handle for the first time: `create_new` when the run is new (so the
    /// file is created `0600` with no window at another mode), append when it is not.
    fn open_append(&self, path: &Path) -> std::io::Result<File> {
        let file = match OpenOptions::new()
            .create_new(true)
            .append(true)
            .mode(0o600)
            .open(path)
        {
            Ok(file) => file,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                // A second session for the same run continues the log; it never truncates.
                let file = OpenOptions::new().append(true).open(path)?;
                let _ = std::fs::set_permissions(path, permissions(0o600));
                file
            }
            Err(e) => return Err(e),
        };
        Ok(file)
    }
}

impl Session for FileSession {
    fn append(&self, entry: SessionEntry) {
        let path = match self.store.path_for(&self.run_id) {
            Ok(path) => path,
            Err(error) => {
                self.report(&error);
                self.unrecorded
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .push(entry);
                return;
            }
        };
        let mut line = match serde_json::to_vec(&entry) {
            Ok(line) => line,
            Err(error) => {
                self.report(&error);
                self.unrecorded
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .push(entry);
                return;
            }
        };
        line.push(b'\n');

        let mut handle = self.handle.lock().unwrap_or_else(|p| p.into_inner());
        if handle.is_none() {
            // Lazy first-access init: the store's directory is verified/created 0700 once per
            // run, before the first record is opened (R21). A refusal is reported and the entry
            // kept in memory — the daemon serves with no durable log rather than not at all.
            if let Err(error) = self.ensure_prepared() {
                drop(handle);
                self.report(&error);
                self.unrecorded
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .push(entry);
                return;
            }
            match self.open_append(&path) {
                Ok(file) => *handle = Some(file),
                Err(error) => {
                    drop(handle);
                    self.report(&error);
                    self.unrecorded
                        .lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .push(entry);
                    return;
                }
            }
        }
        // The handle is set by the arm above; an impossible `None` here is still a typed
        // internal failure, never an `expect` on an invariant spanning two blocks.
        let Some(file) = handle.as_mut() else {
            drop(handle);
            let error = Error::with_detail(
                ErrorCode::Internal,
                json!({ "kind": "session_handle_missing" }),
            );
            self.report(&error);
            self.unrecorded
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .push(entry);
            return;
        };
        // One `write_all` per entry: a record is never interleaved with another.
        if let Err(error) = file.write_all(&line) {
            drop(handle);
            self.report(&error);
            self.unrecorded
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .push(entry);
        }
    }

    fn entries(&self) -> Vec<SessionEntry> {
        let mut entries = match self.store.path_for(&self.run_id) {
            Ok(path) => read_entries(&path, Strictness::Tolerant).unwrap_or_default(),
            Err(_) => Vec::new(),
        };
        entries.extend(
            self.unrecorded
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .iter()
                .cloned(),
        );
        entries
    }
}

/// Whether an unreadable line is skipped (a reader reporting what it can) or refused (the
/// replay surface, where a hole would be a lie).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Strictness {
    Tolerant,
    Strict,
}

fn read_entries(path: &Path, strictness: Strictness) -> Result<Vec<SessionEntry>, Error> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => {
            return Err(session_error(
                "session_read",
                format!("cannot read session log {}: {e}", path.display()),
            ))
        }
    };

    // A crash can leave one record without its newline: drop that tail, never the file.
    let complete = match bytes.iter().rposition(|b| *b == b'\n') {
        Some(last) if last + 1 < bytes.len() => &bytes[..=last],
        _ => &bytes[..],
    };

    let mut entries = Vec::new();
    for (index, line) in complete.split(|b| *b == b'\n').enumerate() {
        if line.is_empty() {
            continue;
        }
        match serde_json::from_slice::<SessionEntry>(line) {
            Ok(entry) => entries.push(entry),
            Err(_) if strictness == Strictness::Tolerant => continue,
            Err(e) => {
                return Err(session_error(
                    "session_corrupt",
                    format!(
                        "session log {} is corrupt (line {}): {e}",
                        path.display(),
                        index + 1
                    ),
                ))
            }
        }
    }
    Ok(entries)
}

/// Validate a run id before it becomes a filename: no separator, no traversal, no dot file.
fn validate_run_id(run_id: &str) -> Result<(), Error> {
    let valid = !run_id.is_empty()
        && run_id.len() <= RUN_ID_MAX
        && !run_id.starts_with('.')
        && run_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));
    if valid {
        return Ok(());
    }
    Err(session_error(
        "session_invalid_run_id",
        format!("not a valid run id: {run_id:?}"),
    ))
}

/// The sessions directory: `$XDG_STATE_HOME/innervate/sessions`, else
/// `~/.local/state/innervate/sessions`.
pub fn state_sessions_dir() -> Result<PathBuf, Error> {
    let state = if let Some(xdg) = std::env::var_os("XDG_STATE_HOME") {
        PathBuf::from(xdg)
    } else if let Some(home) = std::env::var_os("HOME") {
        PathBuf::from(home).join(".local").join("state")
    } else {
        return Err(session_error(
            "session_dir_unresolved",
            "neither XDG_STATE_HOME nor HOME is set: the session dir cannot be resolved"
                .to_string(),
        ));
    };
    Ok(state.join(STATE_SUBDIR).join(SESSIONS_SUBDIR))
}

fn session_error(kind: &str, message: String) -> Error {
    Error::with_detail(
        ErrorCode::Internal,
        json!({ "kind": kind, "message": message }),
    )
}

fn not_recorded(run_id: &str) -> Error {
    session_error(
        "session_not_recorded",
        format!("no recorded session for run {run_id}"),
    )
}

fn permissions(mode: u32) -> std::fs::Permissions {
    use std::os::unix::fs::PermissionsExt;
    std::fs::Permissions::from_mode(mode)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::approval::ApprovalOutcome;
    use crate::domain::event::StopReason;
    use crate::domain::message::Message;
    use crate::domain::policy::{PolicyDecision, PolicySnapshot};
    use crate::domain::request::ModelSelection;
    use crate::domain::session::SessionEntryKind;
    use crate::domain::tool::{ToolArguments, ToolCall, ToolId, ToolResult};
    use crate::domain::usage::Usage;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("innervate-sessions-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    fn store(tag: &str) -> (FileSessionStore, PathBuf) {
        let root = temp_dir(tag);
        let store = FileSessionStore::at(root.join(SESSIONS_SUBDIR));
        store.prepare().expect("prepare");
        (store, root)
    }

    fn entry(timestamp_ms: u64, kind: SessionEntryKind) -> SessionEntry {
        SessionEntry { timestamp_ms, kind }
    }

    fn every_kind() -> Vec<SessionEntryKind> {
        vec![
            SessionEntryKind::Input(Message::user("hi")),
            SessionEntryKind::ProviderSelected(ModelSelection::new("demo", "demo-model")),
            SessionEntryKind::ProviderSelected(
                ModelSelection::new("demo", "demo-model")
                    .with_effort(Some(crate::domain::effort::Effort::Medium)),
            ),
            SessionEntryKind::PolicyRecorded(PolicySnapshot::default()),
            SessionEntryKind::Assistant(Message::assistant_text("hello")),
            SessionEntryKind::ToolCall(ToolCall {
                id: ToolId::new("c1"),
                name: "echo".into(),
                arguments: ToolArguments::from_json(json!({ "msg": "hi" })),
            }),
            SessionEntryKind::PolicyDecision {
                call_id: ToolId::new("c1"),
                decision: PolicyDecision::Allow,
            },
            SessionEntryKind::ApprovalResolved {
                call_id: ToolId::new("c1"),
                outcome: ApprovalOutcome::AutoApproved,
            },
            SessionEntryKind::ToolResult(ToolResult {
                call_id: ToolId::new("c1"),
                output: json!({ "echoed": "hi" }),
                meta: None,
            }),
            SessionEntryKind::ProviderLimited {
                reason: "rate_limited".to_string(),
                wait_ms: 1000,
            },
            SessionEntryKind::ProviderFallback {
                from: "openai::test-model".to_string(),
                to: "openai::alt-model".to_string(),
                reason: "provider_error".to_string(),
            },
            SessionEntryKind::SpendLimit {
                cap: "max_total_tokens".to_string(),
                limit: 72,
                used: 75,
                usage: Usage::default(),
            },
            SessionEntryKind::Outcome {
                stop_reason: StopReason::Completed,
                usage: Usage::default(),
                error: None,
            },
        ]
    }

    #[test]
    fn construction_resolves_the_path_and_the_first_append_creates_the_directory() {
        let root = temp_dir("lazy");
        let dir = root.join(SESSIONS_SUBDIR);

        // Construct → register: resolving the directory is pure, so nothing exists yet.
        let store = FileSessionStore::at(&dir);
        assert!(!dir.exists(), "constructing the store creates no directory");
        let session = store.open("run-lazy");
        assert!(!dir.exists(), "opening a run creates no directory either");

        // The first append is the init point: the directory is created `0700` before the write.
        session.append(entry(1, SessionEntryKind::Input(Message::user("hi"))));
        assert!(dir.is_dir(), "the first append creates the state directory");
        let mode = std::fs::metadata(&dir).expect("metadata").mode() & 0o777;
        assert_eq!(mode, 0o700);
        assert_eq!(session.entries().len(), 1);
    }

    #[test]
    fn an_unprepared_directory_keeps_the_entries_in_memory_instead_of_writing_through() {
        let root = temp_dir("refused");
        let blocker = root.join("blocker");
        std::fs::write(&blocker, b"not a directory").expect("blocker file");

        // A store rooted on a file cannot prepare; the append is reported and kept in memory.
        let store = FileSessionStore::at(&blocker);
        let session = store.open("run-refused");
        session.append(entry(1, SessionEntryKind::Input(Message::user("hi"))));
        assert_eq!(session.entries().len(), 1);
        assert_eq!(
            std::fs::read(&blocker).expect("blocker is still a file"),
            b"not a directory"
        );
    }

    #[test]
    fn every_entry_kind_round_trips_through_the_log() {
        let (store, _root) = store("round-trip");
        let session = store.open("run-1");
        let entries: Vec<SessionEntry> = every_kind()
            .into_iter()
            .enumerate()
            .map(|(i, kind)| entry(i as u64, kind))
            .collect();
        for entry in &entries {
            session.append(entry.clone());
        }
        assert_eq!(session.entries(), entries);
        assert_eq!(store.replay("run-1").expect("replay"), entries);
    }

    #[test]
    fn the_directory_is_0700_and_each_log_is_0600() {
        let (store, _root) = store("modes");
        let session = store.open("run-modes");
        session.append(entry(1, SessionEntryKind::Input(Message::user("hi"))));

        let dir_meta = std::fs::metadata(store.dir()).expect("dir metadata");
        assert_eq!(dir_meta.mode() & 0o777, 0o700);
        let file_meta = std::fs::metadata(store.dir().join("run-modes.ndjson")).expect("log");
        assert_eq!(file_meta.mode() & 0o777, 0o600);
        assert_eq!(file_meta.uid(), unsafe { libc::geteuid() });
    }

    #[test]
    fn a_second_session_for_the_same_run_appends_and_never_truncates() {
        let (store, _root) = store("collision");
        store
            .open("run-dup")
            .append(entry(1, SessionEntryKind::Input(Message::user("one"))));
        store
            .open("run-dup")
            .append(entry(2, SessionEntryKind::Input(Message::user("two"))));
        assert_eq!(store.replay("run-dup").expect("replay").len(), 2);
    }

    #[test]
    fn a_truncated_trailing_line_is_dropped_not_fatal() {
        let (store, _root) = store("truncated");
        store
            .open("run-cut")
            .append(entry(1, SessionEntryKind::Input(Message::user("one"))));
        let path = store.dir().join("run-cut.ndjson");
        let mut bytes = std::fs::read(&path).expect("read");
        bytes.extend_from_slice(br#"{"timestamp_ms":2,"kind":"outpu"#);
        std::fs::write(&path, bytes).expect("write");

        let session = store.open("run-cut");
        assert_eq!(session.entries().len(), 1);
    }

    #[test]
    fn a_hole_in_the_middle_is_a_typed_error_for_replay_and_skipped_for_reading() {
        let (store, _root) = store("corrupt");
        store
            .open("run-bad")
            .append(entry(1, SessionEntryKind::Input(Message::user("one"))));
        let path = store.dir().join("run-bad.ndjson");
        let mut bytes = std::fs::read(&path).expect("read");
        bytes.extend_from_slice(b"{ not json }\n");
        bytes.extend_from_slice(
            &serde_json::to_vec(&entry(2, SessionEntryKind::Input(Message::user("two"))))
                .expect("serialise"),
        );
        bytes.push(b'\n');
        std::fs::write(&path, bytes).expect("write");

        let error = store.replay("run-bad").expect_err("replay refuses");
        assert_eq!(error.detail().expect("detail")["kind"], "session_corrupt");
        assert_eq!(store.open("run-bad").entries().len(), 2);
        // A listing still reports what it could read.
        let records = store.recorded().expect("recorded");
        assert_eq!(records[0].entries, 2);
    }

    #[test]
    fn recorded_lists_state_and_counts_per_run() {
        let (store, _root) = store("recorded");
        let finished = store.open("run-b");
        finished.append(entry(10, SessionEntryKind::Input(Message::user("hi"))));
        finished.append(entry(
            11,
            SessionEntryKind::Outcome {
                stop_reason: StopReason::Completed,
                usage: Usage::default(),
                error: None,
            },
        ));
        let cancelled = store.open("run-a");
        cancelled.append(entry(20, SessionEntryKind::Input(Message::user("hi"))));
        cancelled.append(entry(
            21,
            SessionEntryKind::Outcome {
                stop_reason: StopReason::Cancelled,
                usage: Usage::default(),
                error: None,
            },
        ));
        let incomplete = store.open("run-c");
        incomplete.append(entry(30, SessionEntryKind::Input(Message::user("hi"))));

        let records = store.recorded().expect("recorded");
        let ids: Vec<&str> = records.iter().map(|r| r.run_id.as_str()).collect();
        assert_eq!(ids, vec!["run-a", "run-b", "run-c"], "sorted by run id");
        assert_eq!(records[0].state, SessionState::Cancelled);
        assert_eq!(records[1].state, SessionState::Finished);
        assert_eq!(records[1].entries, 2);
        assert_eq!(records[1].started_ms, 10);
        assert_eq!(records[1].updated_ms, 11);
        assert_eq!(records[2].state, SessionState::Incomplete);
    }

    #[test]
    fn run_ids_are_validated_before_they_become_paths() {
        let too_long = "x".repeat(RUN_ID_MAX + 1);
        for bad in ["", "../escape", "a/b", ".hidden", "a b", too_long.as_str()] {
            assert!(
                validate_run_id(bad).is_err(),
                "{bad:?} must not be a filename"
            );
        }
        for good in ["1a2b3c4d-0", "run_1", "run.with-dots"] {
            validate_run_id(good).expect("valid run id");
        }
        let (store, _root) = store("validation");
        let error = store.replay("../escape").expect_err("refused");
        assert_eq!(
            error.detail().expect("detail")["kind"],
            "session_invalid_run_id"
        );
    }

    #[test]
    fn a_missing_log_is_not_recorded_not_a_panic() {
        let (store, _root) = store("missing");
        let error = store.replay("run-absent").expect_err("missing");
        assert_eq!(
            error.detail().expect("detail")["kind"],
            "session_not_recorded"
        );
        assert!(store.recorded().expect("recorded").is_empty());
    }

    #[test]
    fn prepare_refuses_a_foreign_directory() {
        let root = temp_dir("foreign");
        let dir = root.join(SESSIONS_SUBDIR);
        std::fs::create_dir_all(&dir).expect("dir");
        std::fs::set_permissions(&dir, permissions(0o777)).expect("chmod");
        let store = FileSessionStore::at(&dir);
        // `prepare` makes it 0700 again rather than refusing a directory we own; what it must
        // never accept is a path that is not a directory.
        store.prepare().expect("owned dir is made private");
        let meta = std::fs::metadata(&dir).expect("metadata");
        assert_eq!(meta.mode() & 0o777, 0o700);

        let file = root.join("not-a-dir");
        std::fs::write(&file, b"x").expect("write file");
        assert!(FileSessionStore::at(&file).prepare().is_err());
    }

    #[test]
    fn the_state_dir_resolves_from_the_environment() {
        // Resolution is pure: it reads the environment, and the fallback never panics.
        let dir = state_sessions_dir().expect("state dir");
        assert!(dir.ends_with(format!("{STATE_SUBDIR}/{SESSIONS_SUBDIR}")));
    }
}
