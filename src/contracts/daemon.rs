//! Daemon contract (R2): the socket-serving host surface behind one capability.
//!
//! Boot registers the runtime component behind this contract so commands resolve the daemon
//! rather than a concrete component type. The daemon is guarded like every other module: a
//! panicking serve call retires it to its null object (which refuses serving and names the
//! module) until restart.

use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;

use crate::contracts::control::ServerSocket;
use crate::domain::config::Limits;
use crate::domain::error::Error;
use crate::domain::policy::PolicySnapshot;
use crate::domain::pricing::PricingTable;

/// The control-socket daemon: its instance identity and its serve loop.
pub trait Daemon: Send + Sync {
    /// The daemon's instance id (the handshake value and the `status` field, D19).
    fn instance_id(&self) -> String;

    /// Serve the control socket until `stop` or a signal; the socket is unlinked on exit (R4).
    fn serve<'a>(
        &'a self,
        listener: Arc<dyn ServerSocket>,
        policy: PolicySnapshot,
        limits: Limits,
        pricing: PricingTable,
        socket_path: PathBuf,
    ) -> Pin<Box<dyn Future<Output = Result<(), Error>> + Send + 'a>>;
}
