//! RunService contract (R2): the transport-neutral run entry both paths call.

use std::pin::Pin;

use futures_core::Stream;
use tokio_util::sync::CancellationToken;

use crate::domain::event::RunEvent;
use crate::domain::request::RunRequest;

/// A stream of run events.
pub type RunEventStream = Pin<Box<dyn Stream<Item = RunEvent> + Send + 'static>>;

/// Runs one request and streams its events.
///
/// This is the single contract the library path (an embedder's in-process call) and the
/// socket path (note 03's daemon) both call — R2's promise that the split is a protocol
/// split, not a second implementation, holds only because both reach this same trait.
///
/// Must be called within a Tokio runtime.
pub trait RunService: Send + Sync {
    fn run(&self, request: RunRequest, cancel: CancellationToken) -> RunEventStream;
}
