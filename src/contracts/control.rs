//! Control-plane contract (R3/R4): the socket OS surface behind one capability.
//!
//! Commands and components never touch the socket path or `std::fs` directly: boot registers the
//! [`Control`] capability, and a [`ServerSocket`] accepts connections producing per-connection
//! [`Transport`](crate::contracts::transport::Transport) objects (the same pattern as
//! [`SessionStore`](crate::contracts::session::SessionStore) producing [`Session`](crate::contracts::session::Session)s).

use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;

use crate::contracts::transport::Transport;
use crate::domain::error::Error;

/// A future producing one framed connection transport (the control-plane connect/accept shape).
pub type TransportFuture<'a> =
    Pin<Box<dyn Future<Output = Result<Arc<dyn Transport>, Error>> + Send + 'a>>;

/// The outcome of binding the control socket (R4 single-instance guard).
pub enum BindOutcome {
    Bound(Arc<dyn ServerSocket>),
    /// A live listener answers on the path: a second instance must exit with an error.
    InUse,
    /// The path exists but is not a reclaimable socket (symlink, regular file, foreign owner).
    Refused(String),
    /// The socket was stale (no live listener) and has been reclaimed.
    Reclaimed(Arc<dyn ServerSocket>),
}

/// A bound control listener: accepts connections and yields their framed transports.
pub trait ServerSocket: Send + Sync {
    fn accept<'a>(&'a self) -> TransportFuture<'a>;
}

/// The control-plane capability: runtime directory, lock, bind, unlink and client connect.
pub trait Control: Send + Sync {
    fn runtime_dir(&self) -> Result<PathBuf, Error>;
    fn control_socket_path(&self, dir: &Path) -> Result<PathBuf, Error>;
    fn prepare_dir(&self, dir: &Path) -> Result<(), Error>;
    /// Hold an advisory lock for the daemon's lifetime; dropping the handle releases it.
    fn acquire_lock(&self, dir: &Path) -> Result<Box<dyn Send + Sync>, Error>;
    fn bind<'a>(
        &'a self,
        path: &'a Path,
    ) -> Pin<Box<dyn Future<Output = Result<BindOutcome, Error>> + Send + 'a>>;
    fn connect<'a>(&'a self, path: &'a Path) -> TransportFuture<'a>;
    fn unlink(&self, path: &Path) -> Result<(), Error>;
}
