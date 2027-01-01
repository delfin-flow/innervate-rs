//! The Unix-socket transport facade (R3): the only place the socket OS surface is touched.
//!
//! Everything here is a facade: runtime-directory resolution and verification, the advisory
//! lock, the single-instance bind + stale-socket reclaim, and the length-prefixed framing
//! codec behind the [`Transport`] contract. Socket specifics never reach command handlers.
//!
//! `unsafe` is confined to this OS seam (`libc::geteuid` and `libc::flock`, which std does
//! not expose); the crate-level lint is `deny`, relaxed here for the facade alone.
#![allow(unsafe_code)]

use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::{UnixListener, UnixStream};

use crate::contracts::control::{BindOutcome, Control, ServerSocket};
use crate::contracts::transport::Transport;
use crate::domain::error::{Error, ErrorCode};

/// The control-socket file name inside the runtime directory.
pub const SOCKET_FILE: &str = "control.sock";
/// The advisory-lock file name inside the runtime directory (flock, never a PID file — R3).
pub const LOCK_FILE: &str = "runtime.lock";
/// `sockaddr_un.sun_path` is 108 bytes including the trailing NUL: reject paths at/over 108.
const SOCKET_PATH_MAX: usize = 108;
/// Length-prefix header size in bytes (big-endian u32).
pub const FRAME_HEADER_LEN: usize = 4;

// ---------------------------------------------------------------------------
// Runtime directory: resolution + verification (R3)
// ---------------------------------------------------------------------------

/// Resolve the runtime directory: `$XDG_RUNTIME_DIR/innervate/v1/` when set, else a
/// `0700` directory under the temp dir keyed by the effective uid.
pub fn runtime_dir() -> Result<PathBuf, Error> {
    if let Some(xdg) = std::env::var_os("XDG_RUNTIME_DIR") {
        let base = PathBuf::from(&xdg);
        if !base.is_absolute() {
            return Err(path_error(
                "runtime_dir_relative",
                format!("XDG_RUNTIME_DIR is not absolute: {}", base.display()),
            ));
        }
        return Ok(base.join("innervate").join("v1"));
    }
    let uid = unsafe { libc::geteuid() };
    Ok(std::env::temp_dir()
        .join(format!("innervate-{uid}"))
        .join("v1"))
}

/// The control-socket path, refusing a too-long path with an ENAMETOOLONG-shaped error
/// rather than silently truncating the `sun_path` (R3).
pub fn control_socket_path(dir: &Path) -> Result<PathBuf, Error> {
    let path = dir.join(SOCKET_FILE);
    let len = path.as_os_str().as_encoded_bytes().len();
    if len >= SOCKET_PATH_MAX {
        return Err(path_error(
            "enametoolong",
            format!(
                "control socket path is {len} bytes (limit {SOCKET_PATH_MAX}): {}",
                path.display()
            ),
        ));
    }
    Ok(path)
}

fn path_error(kind: &str, message: String) -> Error {
    Error::with_detail(
        ErrorCode::Internal,
        json!({ "kind": kind, "message": message }),
    )
}

/// Verify the runtime directory is safe before use: created `0700` if absent, owned by the
/// current user, and not a symlink (R3). The parent `innervate` directory is also refused as
/// a symlink so a hostile `v1` cannot be reached through one.
pub fn verify_or_create_dir(dir: &Path) -> Result<(), Error> {
    let uid = unsafe { libc::geteuid() };
    let parent = dir.parent().ok_or_else(|| {
        path_error(
            "runtime_dir_root",
            format!("runtime dir has no parent: {}", dir.display()),
        )
    })?;

    // The parent `innervate` dir must not be a symlink either.
    if let Some(grand) = parent.parent() {
        let _ = grand; // `$XDG_RUNTIME_DIR` itself may legitimately be anything.
    }
    if let Ok(meta) = std::fs::symlink_metadata(parent) {
        if meta.file_type().is_symlink() {
            return Err(path_error(
                "runtime_dir_symlink",
                format!("runtime dir parent is a symlink: {}", parent.display()),
            ));
        }
    }

    match std::fs::symlink_metadata(dir) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                return Err(path_error(
                    "runtime_dir_symlink",
                    format!("runtime dir is a symlink: {}", dir.display()),
                ));
            }
            if !meta.is_dir() {
                return Err(path_error(
                    "runtime_dir_not_dir",
                    format!("runtime path is not a directory: {}", dir.display()),
                ));
            }
            use std::os::unix::fs::MetadataExt;
            if meta.uid() != uid {
                return Err(path_error(
                    "runtime_dir_owner",
                    format!(
                        "runtime dir is owned by uid {} (expected {}): {}",
                        meta.uid(),
                        uid,
                        dir.display()
                    ),
                ));
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            std::fs::create_dir_all(dir).map_err(|e| {
                path_error(
                    "runtime_dir_create",
                    format!("cannot create runtime dir {}: {e}", dir.display()),
                )
            })?;
        }
        Err(e) => {
            return Err(path_error(
                "runtime_dir_stat",
                format!("cannot stat runtime dir {}: {e}", dir.display()),
            ));
        }
    }

    // Ensure `0700` on the runtime directory (R3).
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)).map_err(|e| {
        path_error(
            "runtime_dir_perms",
            format!("cannot set 0700 on {}: {e}", dir.display()),
        )
    })?;
    Ok(())
}

/// The advisory lock (R3): an `flock(LOCK_EX | LOCK_NB)` on a lock file held for the daemon's
/// lifetime. The returned [`std::fs::File`] must be kept alive; dropping it releases the lock.
pub fn acquire_lock(dir: &Path) -> Result<std::fs::File, Error> {
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::OpenOptionsExt;

    let path = dir.join(LOCK_FILE);
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(true)
        .read(true)
        .write(true)
        .mode(0o600)
        .open(&path)
        .map_err(|e| {
            path_error(
                "lock_open",
                format!("cannot open lock file {}: {e}", path.display()),
            )
        })?;

    let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
    if rc != 0 {
        let e = std::io::Error::last_os_error();
        if e.raw_os_error() == Some(libc::EWOULDBLOCK) {
            return Err(path_error(
                "already_running",
                "another instance holds the advisory lock".to_string(),
            ));
        }
        return Err(path_error(
            "lock_flock",
            format!("flock failed on {}: {e}", path.display()),
        ));
    }
    Ok(file)
}

/// Bind the control socket, applying the single-instance guard (R4): a live listener → error;
/// a stale socket → verified-then-reclaimed; a path that is not our own socket → refused
/// (never blind-unlink). A connect first, so a reclaim only happens after the path proves dead.
pub async fn bind_control_socket(path: &Path) -> Result<BindOutcome, Error> {
    match UnixListener::bind(path) {
        Ok(listener) => {
            secure_socket_file(path)?;
            Ok(BindOutcome::Bound(Arc::new(UnixServerSocket { listener })))
        }
        Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => {
            // The path exists. Verify it is our own, non-symlink socket before touching it.
            let meta = std::fs::symlink_metadata(path).map_err(|e| {
                path_error("sock_stat", format!("cannot stat {}: {e}", path.display()))
            })?;
            use std::os::unix::fs::{FileTypeExt, MetadataExt};
            if meta.file_type().is_symlink() {
                return Ok(BindOutcome::Refused(format!(
                    "control socket is a symlink, refusing to reclaim: {}",
                    path.display()
                )));
            }
            if !meta.file_type().is_socket() {
                return Ok(BindOutcome::Refused(format!(
                    "control socket path exists and is not a socket: {}",
                    path.display()
                )));
            }
            if meta.uid() != unsafe { libc::geteuid() } {
                return Ok(BindOutcome::Refused(format!(
                    "control socket is owned by uid {} (expected {}): {}",
                    meta.uid(),
                    unsafe { libc::geteuid() },
                    path.display()
                )));
            }
            // Connect to prove liveness: a live listener answers; a stale one refuses.
            match UnixStream::connect(path).await {
                Ok(_) => Ok(BindOutcome::InUse),
                Err(_) => {
                    std::fs::remove_file(path).map_err(|e| {
                        path_error(
                            "sock_unlink",
                            format!("cannot unlink stale socket {}: {e}", path.display()),
                        )
                    })?;
                    let listener = UnixListener::bind(path).map_err(|e| {
                        path_error(
                            "sock_rebind",
                            format!("cannot rebind {}: {e}", path.display()),
                        )
                    })?;
                    secure_socket_file(path)?;
                    Ok(BindOutcome::Reclaimed(Arc::new(UnixServerSocket {
                        listener,
                    })))
                }
            }
        }
        Err(e) => Err(path_error(
            "sock_bind",
            format!("cannot bind {}: {e}", path.display()),
        )),
    }
}

fn secure_socket_file(path: &Path) -> Result<(), Error> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).map_err(|e| {
        path_error(
            "sock_perms",
            format!("cannot set 0600 on {}: {e}", path.display()),
        )
    })
}

// ---------------------------------------------------------------------------
// The Control capability implementation
// ---------------------------------------------------------------------------

/// A bound Unix listener behind the [`ServerSocket`] contract.
pub struct UnixServerSocket {
    listener: UnixListener,
}

impl UnixServerSocket {
    pub fn new(listener: UnixListener) -> Self {
        Self { listener }
    }
}

impl ServerSocket for UnixServerSocket {
    fn accept<'a>(
        &'a self,
    ) -> std::pin::Pin<Box<dyn Future<Output = Result<Arc<dyn Transport>, Error>> + Send + 'a>>
    {
        Box::pin(async move {
            let (stream, _) = self.listener.accept().await.map_err(|e| {
                path_error("accept", format!("cannot accept a control connection: {e}"))
            })?;
            Ok(Arc::new(UnixSocketTransport::new(
                stream,
                crate::domain::protocol::DEFAULT_MAX_FRAME,
            )) as Arc<dyn Transport>)
        })
    }
}

/// The registered control-plane capability: the only path to the socket OS surface.
#[derive(Default)]
pub struct UnixControl;

impl Control for UnixControl {
    fn runtime_dir(&self) -> Result<PathBuf, Error> {
        runtime_dir()
    }

    fn control_socket_path(&self, dir: &Path) -> Result<PathBuf, Error> {
        control_socket_path(dir)
    }

    fn prepare_dir(&self, dir: &Path) -> Result<(), Error> {
        verify_or_create_dir(dir)
    }

    fn acquire_lock(&self, dir: &Path) -> Result<Box<dyn Send + Sync>, Error> {
        acquire_lock(dir).map(|file| Box::new(file) as Box<dyn Send + Sync>)
    }

    fn bind<'a>(
        &'a self,
        path: &'a Path,
    ) -> std::pin::Pin<Box<dyn Future<Output = Result<BindOutcome, Error>> + Send + 'a>> {
        Box::pin(async move { bind_control_socket(path).await })
    }

    fn connect<'a>(
        &'a self,
        path: &'a Path,
    ) -> std::pin::Pin<Box<dyn Future<Output = Result<Arc<dyn Transport>, Error>> + Send + 'a>>
    {
        Box::pin(async move {
            let stream = UnixStream::connect(path).await.map_err(|e| {
                path_error(
                    "connect",
                    format!("cannot connect to {}: {e}", path.display()),
                )
            })?;
            Ok(Arc::new(UnixSocketTransport::new(
                stream,
                crate::domain::protocol::DEFAULT_MAX_FRAME,
            )) as Arc<dyn Transport>)
        })
    }

    fn unlink(&self, path: &Path) -> Result<(), Error> {
        match std::fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(path_error(
                "sock_unlink",
                format!("cannot unlink {}: {e}", path.display()),
            )),
        }
    }
}

// ---------------------------------------------------------------------------
// Framing codec (pure functions, unit-tested in-module)
// ---------------------------------------------------------------------------

/// Encode a body into a length-prefixed frame, refusing a body that exceeds `max` before
/// allocating the frame (R3: reject oversized before allocating).
pub fn encode_frame(body: &[u8], max: usize) -> Result<Vec<u8>, Error> {
    if body.len() > max {
        return Err(frame_too_large(body.len(), max));
    }
    let mut out = Vec::with_capacity(FRAME_HEADER_LEN + body.len());
    out.extend_from_slice(&(body.len() as u32).to_be_bytes());
    out.extend_from_slice(body);
    Ok(out)
}

/// Decode the declared frame length from a 4-byte header (does not allocate).
pub fn decode_frame_len(header: &[u8; FRAME_HEADER_LEN]) -> usize {
    u32::from_be_bytes(*header) as usize
}

/// Refuse a declared frame length that exceeds `max` — before any buffer of that size is
/// allocated (R3).
pub fn check_frame_len(len: usize, max: usize) -> Result<(), Error> {
    if len > max {
        return Err(frame_too_large(len, max));
    }
    Ok(())
}

fn frame_too_large(len: usize, max: usize) -> Error {
    Error::with_detail(
        ErrorCode::Internal,
        json!({ "kind": "frame_too_large", "len": len, "max": max }),
    )
}

// ---------------------------------------------------------------------------
// The Transport implementation over a single connection
// ---------------------------------------------------------------------------

/// A framed [`Transport`] over one Unix socket connection (R3). Read and write halves are
/// held independently so a server can stream events while reading requests.
pub struct UnixSocketTransport {
    write: Arc<tokio::sync::Mutex<OwnedWriteHalf>>,
    read: Arc<tokio::sync::Mutex<OwnedReadHalf>>,
    max_frame_size: usize,
}

impl UnixSocketTransport {
    pub fn new(stream: UnixStream, max_frame_size: usize) -> Self {
        let (read, write) = stream.into_split();
        Self {
            write: Arc::new(tokio::sync::Mutex::new(write)),
            read: Arc::new(tokio::sync::Mutex::new(read)),
            max_frame_size,
        }
    }
}

impl Transport for UnixSocketTransport {
    fn max_frame_size(&self) -> usize {
        self.max_frame_size
    }

    fn send<'a>(
        &'a self,
        frame: &'a [u8],
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), Error>> + Send + 'a>> {
        Box::pin(async move {
            let encoded = encode_frame(frame, self.max_frame_size)?;
            let mut write = self.write.lock().await;
            write.write_all(&encoded).await.map_err(|e| {
                Error::with_detail(
                    ErrorCode::Internal,
                    json!({ "kind": "socket_write", "error": e.to_string() }),
                )
            })
        })
    }

    fn receive<'a>(
        &'a self,
    ) -> std::pin::Pin<Box<dyn Future<Output = Result<Vec<u8>, Error>> + Send + 'a>> {
        Box::pin(async move {
            let mut read = self.read.lock().await;
            let mut header = [0u8; FRAME_HEADER_LEN];
            read.read_exact(&mut header).await.map_err(|e| {
                Error::with_detail(
                    ErrorCode::Internal,
                    json!({ "kind": "socket_read_header", "error": e.to_string() }),
                )
            })?;
            let len = decode_frame_len(&header);
            // Reject an oversized length before allocating `len` bytes (R3).
            check_frame_len(len, self.max_frame_size)?;
            let mut body = vec![0u8; len];
            read.read_exact(&mut body).await.map_err(|e| {
                Error::with_detail(
                    ErrorCode::Internal,
                    json!({ "kind": "socket_read_body", "error": e.to_string() }),
                )
            })?;
            Ok(body)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encode_round_trips_the_length_prefix() {
        let frame = encode_frame(b"hello", 1024).expect("encodes");
        assert_eq!(&frame[..4], &5u32.to_be_bytes());
        assert_eq!(&frame[4..], b"hello");
    }

    #[test]
    fn oversized_body_is_refused_before_allocation() {
        let err = encode_frame(&[0u8; 64], 32).unwrap_err();
        let detail = err.detail().expect("detail");
        assert_eq!(detail["kind"], "frame_too_large");
    }

    #[test]
    fn decode_reports_the_declared_length_without_allocating() {
        let header = (1024u32).to_be_bytes();
        assert_eq!(decode_frame_len(&header), 1024);
    }

    #[test]
    fn declared_length_over_max_is_rejected() {
        let header = (1024u32).to_be_bytes();
        let len = decode_frame_len(&header);
        let err = check_frame_len(len, 512).unwrap_err();
        assert_eq!(err.detail().unwrap()["kind"], "frame_too_large");
        // And a valid length passes.
        check_frame_len(512, 512).expect("within max");
    }

    #[test]
    fn socket_path_length_is_bounded() {
        // A directory whose socket path would exceed 108 bytes must be refused, not truncated.
        let long = "/tmp/".to_string() + &"x".repeat(120);
        let dir = Path::new(&long);
        assert!(control_socket_path(dir).is_err());
    }
}
