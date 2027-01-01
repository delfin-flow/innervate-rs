//! Transport contract (R3): pluggable message transport behind the socket path.

use std::future::Future;
use std::pin::Pin;

use crate::domain::error::Error;

/// A framed message channel between client and runtime. Note 03 implements the Unix
/// socket transport (`$XDG_RUNTIME_DIR/<app>/v1/`, `0700` dir, `0600` socket); this fixes
/// the seam so socket specifics never leak into command handlers.
///
/// A transport is a per-connection object produced by the registered
/// [`Control`](crate::contracts::control::Control) capability — the same pattern as a
/// [`SessionStore`](crate::contracts::session::SessionStore) producing `Session`s. Components
/// hold `Arc<dyn Transport>`; the concrete socket type is never part of a component signature.
///
/// Framing is length-prefixed with a hard maximum: an oversized length is rejected before
/// allocation (a byte stream is not messages).
pub trait Transport: Send + Sync {
    /// The hard maximum frame size in bytes.
    fn max_frame_size(&self) -> usize;

    /// Send one framed message.
    fn send<'a>(
        &'a self,
        frame: &'a [u8],
    ) -> Pin<Box<dyn Future<Output = Result<(), Error>> + Send + 'a>>;

    /// Receive one framed message.
    fn receive<'a>(&'a self) -> Pin<Box<dyn Future<Output = Result<Vec<u8>, Error>> + Send + 'a>>;
}
