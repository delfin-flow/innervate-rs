//! Provider contract (D6/R10): the seam the run loop streams from.

use std::future::Future;
use std::pin::Pin;

use futures_core::Stream;
use tokio_util::sync::CancellationToken;

use crate::domain::error::Error;
use crate::domain::request::ModelRequest;

/// A stream of provider-neutral events.
pub type ProviderStream = Pin<Box<dyn Stream<Item = ProviderEvent> + Send + 'static>>;

pub use crate::domain::provider::ProviderEvent;

/// Stable provider identity (audit + continuation).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderIdentity {
    pub provider: String,
    pub model: String,
}

/// A model provider the run loop can stream from. Implemented by the `genai` adapter
/// (note 04) and by the test double.
pub trait Provider: Send + Sync {
    /// Stream one assistant turn, yielding neutral `ProviderEvent`s until `RunEnded`.
    ///
    /// A connection/streaming failure before any event is returned as `Err`; everything
    /// after that is an in-band terminal event (`RunEnded`).
    fn stream<'a>(
        &'a self,
        request: &'a ModelRequest,
        cancel: CancellationToken,
    ) -> Pin<Box<dyn Future<Output = Result<ProviderStream, Error>> + Send + 'a>>;

    /// Name/id of the provider and model backing this turn.
    fn provider_identity(&self) -> ProviderIdentity;
}
