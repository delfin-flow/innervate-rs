//! Fs contract (R12): the file-system surface the `fs.*` tools execute through (note 04).
//!
//! Every operation takes an already-authorised, canonical absolute path (the loop resolves it
//! before authorising, R14/R15) and the run's byte/entry cap, so the limit is host-owned data
//! rather than the tool's own guess.

use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;

use crate::domain::error::Error;

/// A minimal, statically-checkable view of a path (what `fs.stat` returns).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FsStat {
    pub exists: bool,
    pub is_file: bool,
    pub is_dir: bool,
    pub size_bytes: u64,
}

/// The file-system operations the narrow `fs.*` tools (R12) run against.
pub trait Fs: Send + Sync {
    /// Resolve a resource for authorisation (R14 step 2): join `path` against `base` when it is
    /// relative, normalise it lexically, refuse an escaping `..`, and resolve symlinks only when
    /// `follow_symlinks`. Returns the canonical absolute path the policy decides on.
    fn canonicalize<'a>(
        &'a self,
        path: &'a str,
        base: Option<&'a str>,
        follow_symlinks: bool,
    ) -> Pin<Box<dyn Future<Output = Result<String, Error>> + Send + 'a>>;

    /// `fs.read`, capped at `max_bytes` (read incrementally, never all at once).
    fn read<'a>(
        &'a self,
        path: &'a str,
        max_bytes: Option<u64>,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<u8>, Error>> + Send + 'a>>;

    /// `fs.write` / `fs.write_tmp`, capped at `max_bytes`.
    fn write<'a>(
        &'a self,
        path: &'a str,
        data: &'a [u8],
        max_bytes: Option<u64>,
    ) -> Pin<Box<dyn Future<Output = Result<(), Error>> + Send + 'a>>;

    /// `fs.list`, capped at `max_entries`.
    fn list<'a>(
        &'a self,
        path: &'a str,
        max_entries: Option<u64>,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<String>, Error>> + Send + 'a>>;

    /// `fs.stat`.
    fn stat<'a>(
        &'a self,
        path: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<FsStat, Error>> + Send + 'a>>;

    /// Host preparation: ensure the run-scoped temp root exists and return its path. Not a tool
    /// call — the daemon's pre-run confinement step needs a path that exists before it can grant
    /// it to the kernel boundary.
    fn prepare_temp_root(&self) -> Result<PathBuf, Error>;

    /// Host preparation: create a directory and its parents (never a tool call).
    fn create_dir_all(&self, path: &str) -> Result<(), Error>;

    /// Host preparation: write one file (config example). Never a tool call.
    fn write_file(&self, path: &str, data: &[u8]) -> Result<(), Error>;

    /// Host preparation: remove one file if present (socket cleanup). Never a tool call.
    fn remove_file(&self, path: &str) -> Result<(), Error>;
}
