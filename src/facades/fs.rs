//! The file-system facade (R15): the only place the `fs.*` tools touch the OS.
//!
//! Two guarantees, in this order:
//!
//! 1. **Canonicalise before authorising** (R14 step 2). [`RealFs::canonicalize`] joins a relative
//!    path against the run's base directory, normalises it lexically, refuses a `..` that escapes
//!    the base, and — unless the host opted in — refuses any symlink component (R15: a string
//!    check cannot make `fs.read` safe on its own).
//! 2. **Open the object, not the string** (R15 TOCTOU). Every data operation takes the canonical
//!    path, opens its parent directory with `cap_std::fs::Dir` and opens the last component
//!    *relative to that dirfd*. `cap-std` refuses `..`, absolute and `..`-escaping symlink
//!    resolution relative to the opened directory, so the directory the policy authorised is the
//!    one the object is opened against.
//!
//! Byte and entry caps are applied while reading (`Read::take`), never by allocating the whole
//! file first. This facade is not a sandbox: R15 says the perimeter is the OS confinement (S4d).
//!
//! **Construction is pure.** [`RealFs::new`] only records the run-scoped temp root; the directory
//! is created on the facade's first use and cached (`OnceLock`), the Lightweight Initialization
//! Pattern (JigsawFlow §5). Boot therefore performs no file-system work while it constructs. The
//! one exception to laziness is the daemon's pre-run confinement step, which needs the path to
//! exist before it can be granted to Landlock and creates it there.

use std::future::Future;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::OnceLock;

use cap_std::ambient_authority;
use cap_std::fs::Dir;
use serde_json::json;

use crate::contracts::fs::{Fs, FsStat};
use crate::domain::error::{Error, ErrorCode};
use crate::domain::policy::normalise;

/// The real file-system facade: a run-scoped temp directory plus dirfd-relative access.
pub struct RealFs {
    temp_root: PathBuf,
    /// The lazy first-access initialisation: `Ok(())` once the run-scoped temp root exists.
    ready: OnceLock<Result<(), Error>>,
}

impl RealFs {
    /// The default run-scoped temp root: one directory per process under the system temp dir.
    pub fn default_temp_root() -> PathBuf {
        std::env::temp_dir().join(format!("innervate-run-{}", std::process::id()))
    }

    /// Configure the facade. **No I/O**: the run-scoped temp root is created on the facade's first
    /// use (construct → register → run, with lazy init — JigsawFlow §0/§5).
    pub fn new(temp_root: PathBuf) -> Self {
        Self {
            temp_root,
            ready: OnceLock::new(),
        }
    }

    /// The run-scoped temp directory `fs.write_tmp` writes into.
    pub fn temp_root(&self) -> &Path {
        &self.temp_root
    }

    /// Create the run-scoped temp root once, on first access, and cache the outcome.
    fn ensure_temp_root(&self) -> Result<(), Error> {
        match self.ready.get_or_init(|| {
            std::fs::create_dir_all(&self.temp_root).map_err(|e| fs_error("create_temp_root", e))
        }) {
            Ok(()) => Ok(()),
            Err(error) => Err(error.clone()),
        }
    }
}

impl Fs for RealFs {
    fn canonicalize<'a>(
        &'a self,
        path: &'a str,
        base: Option<&'a str>,
        follow_symlinks: bool,
    ) -> Pin<Box<dyn Future<Output = Result<String, Error>> + Send + 'a>> {
        Box::pin(async move {
            self.ensure_temp_root()?;
            canonicalize(path, base, follow_symlinks)
        })
    }

    fn read<'a>(
        &'a self,
        path: &'a str,
        max_bytes: Option<u64>,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<u8>, Error>> + Send + 'a>> {
        Box::pin(async move {
            self.ensure_temp_root()?;
            let (dir, name) = open_parent(path)?;
            let file = dir.open(&name).map_err(|e| io_error("read", e))?;
            read_capped(file, max_bytes)
        })
    }

    fn write<'a>(
        &'a self,
        path: &'a str,
        data: &'a [u8],
        max_bytes: Option<u64>,
    ) -> Pin<Box<dyn Future<Output = Result<(), Error>> + Send + 'a>> {
        Box::pin(async move {
            self.ensure_temp_root()?;
            if let Some(cap) = max_bytes {
                if data.len() as u64 > cap {
                    return Err(cap_error("write", "write_cap_exceeded", cap));
                }
            }
            let (dir, name) = open_parent(path)?;
            let mut file = dir.create(&name).map_err(|e| io_error("write", e))?;
            std::io::Write::write_all(&mut file, data).map_err(|e| io_error("write", e))
        })
    }

    fn list<'a>(
        &'a self,
        path: &'a str,
        max_entries: Option<u64>,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<String>, Error>> + Send + 'a>> {
        Box::pin(async move {
            self.ensure_temp_root()?;
            let (dir, name) = open_parent(path)?;
            let target = dir.open_dir(&name).map_err(|e| io_error("list", e))?;
            let mut entries = Vec::new();
            for entry in target.entries().map_err(|e| io_error("list", e))? {
                let entry = entry.map_err(|e| io_error("list", e))?;
                if let Some(cap) = max_entries {
                    if entries.len() as u64 >= cap {
                        return Err(cap_error("list", "list_cap_exceeded", cap));
                    }
                }
                entries.push(entry.file_name().to_string_lossy().into_owned());
            }
            entries.sort();
            Ok(entries)
        })
    }

    fn stat<'a>(
        &'a self,
        path: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<FsStat, Error>> + Send + 'a>> {
        Box::pin(async move {
            self.ensure_temp_root()?;
            let (dir, name) = open_parent(path)?;
            match dir.symlink_metadata(&name) {
                Ok(meta) => Ok(FsStat {
                    exists: true,
                    is_file: meta.is_file(),
                    is_dir: meta.is_dir(),
                    size_bytes: meta.len(),
                }),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(FsStat {
                    exists: false,
                    is_file: false,
                    is_dir: false,
                    size_bytes: 0,
                }),
                Err(e) => Err(io_error("stat", e)),
            }
        })
    }

    fn prepare_temp_root(&self) -> Result<PathBuf, Error> {
        self.ensure_temp_root()?;
        Ok(self.temp_root.clone())
    }

    fn create_dir_all(&self, path: &str) -> Result<(), Error> {
        std::fs::create_dir_all(path).map_err(|e| fs_error("create_dir_all", e))
    }

    fn write_file(&self, path: &str, data: &[u8]) -> Result<(), Error> {
        std::fs::write(path, data).map_err(|e| fs_error("write_file", e))
    }

    fn remove_file(&self, path: &str) -> Result<(), Error> {
        match std::fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(fs_error("remove_file", e)),
        }
    }
}

/// Resolve `path` for authorisation (R14 step 2). See the module docs.
fn canonicalize(path: &str, base: Option<&str>, follow_symlinks: bool) -> Result<String, Error> {
    if path.is_empty() || path.contains('\0') {
        return Err(Error::with_detail(
            ErrorCode::ToolInvalidInput,
            json!({ "reason": "invalid_resource_path" }),
        ));
    }
    let base = match base {
        Some(base) => PathBuf::from(base),
        None => std::env::current_dir().map_err(|e| fs_error("current_dir", e))?,
    };
    let joined = if Path::new(path).is_absolute() {
        PathBuf::from(path)
    } else {
        let base = normalise(&base).ok_or_else(|| {
            Error::with_detail(
                ErrorCode::Internal,
                json!({ "kind": "invalid_base", "base": base.to_string_lossy() }),
            )
        })?;
        let joined = normalise(&base.join(path)).ok_or_else(|| {
            Error::with_detail(
                ErrorCode::PolicyDenied,
                json!({ "kind": "path_escape", "path": path }),
            )
        })?;
        // A relative path may not climb above the run's base directory (R15).
        if !joined.starts_with(&base) {
            return Err(Error::with_detail(
                ErrorCode::PolicyDenied,
                json!({ "kind": "path_escape", "path": path }),
            ));
        }
        joined
    };
    let normal = normalise(&joined).ok_or_else(|| {
        Error::with_detail(
            ErrorCode::PolicyDenied,
            json!({ "kind": "path_escape", "path": path }),
        )
    })?;

    if follow_symlinks {
        resolve_symlinks(&normal)
    } else {
        refuse_symlinks(&normal)?;
        Ok(normal.to_string_lossy().into_owned())
    }
}

/// Resolve symlinks in the parent chain (which must exist) and in the final component when it
/// exists; a not-yet-created final component is legal (`fs.write`).
fn resolve_symlinks(path: &Path) -> Result<String, Error> {
    let parent = path.parent().ok_or_else(|| {
        Error::with_detail(
            ErrorCode::ToolInvalidInput,
            json!({ "reason": "resource_has_no_parent" }),
        )
    })?;
    let name = path.file_name().ok_or_else(|| {
        Error::with_detail(
            ErrorCode::ToolInvalidInput,
            json!({ "reason": "resource_has_no_name" }),
        )
    })?;
    let real_parent = std::fs::canonicalize(parent).map_err(|e| io_error("canonicalize", e))?;
    let candidate = real_parent.join(name);
    let resolved = match std::fs::canonicalize(&candidate) {
        Ok(real) => real,
        Err(_) => candidate,
    };
    Ok(resolved.to_string_lossy().into_owned())
}

/// Refuse any symlink component. A missing component after the first is left to the open step
/// (only the object being created may be absent).
fn refuse_symlinks(path: &Path) -> Result<(), Error> {
    let mut walk = PathBuf::new();
    for component in path.components() {
        walk.push(component.as_os_str());
        match std::fs::symlink_metadata(&walk) {
            Ok(meta) if meta.file_type().is_symlink() => {
                return Err(Error::with_detail(
                    ErrorCode::PolicyDenied,
                    json!({
                        "kind": "symlink_refused",
                        "component": walk.to_string_lossy(),
                    }),
                ))
            }
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(io_error("symlink_check", e)),
        }
    }
    Ok(())
}

/// Split a canonical path into the parent directory handle and the final component.
fn open_parent(path: &str) -> Result<(Dir, String), Error> {
    let path = Path::new(path);
    if !path.is_absolute() {
        return Err(Error::with_detail(
            ErrorCode::ToolInvalidInput,
            json!({ "reason": "resource_not_canonical" }),
        ));
    }
    let name = path.file_name().ok_or_else(|| {
        Error::with_detail(
            ErrorCode::ToolInvalidInput,
            json!({ "reason": "resource_has_no_name" }),
        )
    })?;
    let parent = path.parent().unwrap_or_else(|| Path::new("/"));
    let dir = Dir::open_ambient_dir(parent, ambient_authority())
        .map_err(|e| io_error("open_parent", e))?;
    Ok((dir, name.to_string_lossy().into_owned()))
}

/// Read at most `max_bytes` + 1 and refuse when the file is larger (never the whole file first).
fn read_capped(mut file: cap_std::fs::File, max_bytes: Option<u64>) -> Result<Vec<u8>, Error> {
    match max_bytes {
        Some(cap) => {
            let mut buf = Vec::new();
            let mut limited = (&mut file).take(cap.saturating_add(1));
            limited
                .read_to_end(&mut buf)
                .map_err(|e| io_error("read", e))?;
            if buf.len() as u64 > cap {
                return Err(cap_error("read", "read_cap_exceeded", cap));
            }
            Ok(buf)
        }
        None => {
            let mut buf = Vec::new();
            file.read_to_end(&mut buf)
                .map_err(|e| io_error("read", e))?;
            Ok(buf)
        }
    }
}

fn cap_error(op: &str, kind: &str, cap: u64) -> Error {
    Error::with_detail(
        ErrorCode::ToolFailed,
        json!({ "kind": kind, "op": op, "cap": cap }),
    )
}

fn io_error(op: &str, error: std::io::Error) -> Error {
    if error.kind() == std::io::ErrorKind::NotFound {
        return Error::with_detail(
            ErrorCode::ToolInvalidInput,
            json!({ "kind": "resource_not_found", "op": op, "error": error.to_string() }),
        );
    }
    Error::with_detail(
        ErrorCode::ToolFailed,
        json!({ "kind": "fs", "op": op, "error": error.to_string() }),
    )
}

fn fs_error(op: &str, error: std::io::Error) -> Error {
    Error::with_detail(
        ErrorCode::Internal,
        json!({ "kind": "fs", "op": op, "error": error.to_string() }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("innervate-fs-{}-{}", std::process::id(), name));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create scratch dir");
        std::fs::canonicalize(dir).expect("canonical scratch dir")
    }

    fn blocking<F: Future>(future: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime")
            .block_on(future)
    }

    #[test]
    fn canonicalize_resolves_relative_paths_against_the_base() {
        let root = scratch("canon");
        let file = root.join("a.txt");
        std::fs::write(&file, b"hi").unwrap();

        let resolved = canonicalize("a.txt", Some(root.to_str().unwrap()), false).unwrap();
        assert_eq!(resolved, file.to_string_lossy());
    }

    #[test]
    fn canonicalize_refuses_dotdot_traversal_above_the_base() {
        let root = scratch("dotdot");
        let inner = root.join("inner");
        std::fs::create_dir_all(&inner).unwrap();
        std::fs::write(root.join("secret.txt"), b"secret").unwrap();

        // A `..` that stays inside the base is normalised, not refused.
        std::fs::write(inner.join("a.txt"), b"a").unwrap();
        let inside = canonicalize("../inner/a.txt", Some(inner.to_str().unwrap()), false).unwrap();
        assert_eq!(inside, inner.join("a.txt").to_string_lossy());

        // A `..` that climbs above the base is a typed refusal (R15).
        let escape = canonicalize("../secret.txt", Some(inner.to_str().unwrap()), false);
        assert_eq!(escape.unwrap_err().code(), ErrorCode::PolicyDenied);
    }

    #[test]
    fn canonicalize_refuses_symlinks_unless_the_host_opts_in() {
        let root = scratch("symlink");
        let outside = scratch("symlink-outside");
        std::fs::write(outside.join("secret.txt"), b"secret").unwrap();
        let link = root.join("link");
        std::os::unix::fs::symlink(outside.join("secret.txt"), &link).unwrap();

        let err = canonicalize("link", Some(root.to_str().unwrap()), false).unwrap_err();
        assert_eq!(err.code(), ErrorCode::PolicyDenied);
        assert_eq!(err.detail().unwrap()["kind"], "symlink_refused");

        let followed = canonicalize("link", Some(root.to_str().unwrap()), true).unwrap();
        assert_eq!(
            followed,
            std::fs::canonicalize(outside.join("secret.txt"))
                .unwrap()
                .to_string_lossy()
        );
    }

    #[test]
    fn construction_does_no_io_and_the_first_access_creates_the_temp_root() {
        let root = scratch("lazy");
        let temp_root = root.join("tmp");
        // Construct → register: the facade records the path and touches nothing.
        let fs = RealFs::new(temp_root.clone());
        assert!(
            !temp_root.exists(),
            "construction performs no file-system work"
        );

        // First access is the init point; the outcome is cached at component level.
        blocking(fs.stat(temp_root.to_str().unwrap())).unwrap();
        assert!(
            temp_root.is_dir(),
            "the first call creates the run temp root"
        );
        // A second access is idempotent: the cached `Ok` is reused, not re-derived.
        assert!(blocking(fs.stat(temp_root.to_str().unwrap())).is_ok());
    }

    #[test]
    fn read_applies_the_byte_cap_without_reading_the_whole_file() {
        let root = scratch("read");
        let fs = RealFs::new(root.join("tmp"));
        let file = root.join("big.txt");
        std::fs::write(&file, vec![b'x'; 64]).unwrap();

        let read = blocking(fs.read(file.to_str().unwrap(), Some(1024))).unwrap();
        assert_eq!(read.len(), 64);

        let err = blocking(fs.read(file.to_str().unwrap(), Some(8))).unwrap_err();
        assert_eq!(err.code(), ErrorCode::ToolFailed);
        assert_eq!(err.detail().unwrap()["kind"], "read_cap_exceeded");
    }

    #[test]
    fn write_applies_the_byte_cap_and_creates_the_file_relative_to_its_parent() {
        let root = scratch("write");
        let fs = RealFs::new(root.join("tmp"));
        let target = root.join("out.txt");

        let err = blocking(fs.write(target.to_str().unwrap(), b"0123456789", Some(4))).unwrap_err();
        assert_eq!(err.detail().unwrap()["kind"], "write_cap_exceeded");

        blocking(fs.write(target.to_str().unwrap(), b"ok", Some(16))).unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"ok");
    }

    #[test]
    fn list_applies_the_entry_cap_and_sorts() {
        let root = scratch("list");
        let fs = RealFs::new(root.join("tmp"));
        for name in ["b.txt", "a.txt", "c.txt"] {
            std::fs::write(root.join(name), b"").unwrap();
        }
        let path = root.to_str().unwrap();

        let entries = blocking(fs.list(path, Some(10))).unwrap();
        assert_eq!(entries, vec!["a.txt", "b.txt", "c.txt", "tmp"]);

        let err = blocking(fs.list(path, Some(3))).unwrap_err();
        assert_eq!(err.detail().unwrap()["kind"], "list_cap_exceeded");
    }

    #[test]
    fn stat_reports_absence_without_erroring() {
        let root = scratch("stat");
        let fs = RealFs::new(root.join("tmp"));
        let missing = root.join("nope.txt");

        let stat = blocking(fs.stat(missing.to_str().unwrap())).unwrap();
        assert!(!stat.exists);
        assert_eq!(stat.size_bytes, 0);

        std::fs::write(&missing, b"1234").unwrap();
        let stat = blocking(fs.stat(missing.to_str().unwrap())).unwrap();
        assert!(stat.exists && stat.is_file && !stat.is_dir);
        assert_eq!(stat.size_bytes, 4);
    }

    #[test]
    fn a_non_canonical_path_is_refused_below_the_facade() {
        let root = scratch("noncanon");
        let fs = RealFs::new(root.join("tmp"));
        let err = blocking(fs.read("relative.txt", None)).unwrap_err();
        assert_eq!(err.code(), ErrorCode::ToolInvalidInput);
        assert_eq!(err.detail().unwrap()["reason"], "resource_not_canonical");
    }
}
