//! Provider contract (D6/R10): the seam the run loop streams from.

use std::future::Future;
use std::pin::Pin;

use futures_core::Stream;
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use crate::domain::error::Error;
use crate::domain::event::StopReason;
use crate::domain::request::ModelRequest;
use crate::domain::tool::ToolId;
use crate::domain::usage::Usage;

/// A stream of provider-neutral events.
pub type ProviderStream = Pin<Box<dyn Stream<Item = ProviderEvent> + Send + 'static>>;

/// Provider-neutral streaming events (the lower half of R24).
///
/// The adapter owns accumulation and must never emit a dispatchable call before it is
/// complete (R22). `ToolCallReady` is the only event the loop may validate and dispatch
/// from; `ToolCallStarted` carries no arguments and must not dispatch.
#[derive(Debug, Clone, PartialEq)]
pub enum ProviderEvent {
    TextDelta {
        text: String,
    },
    ToolCallStarted {
        call_id: ToolId,
        tool_name: String,
    },
    ToolCallReady {
        call_id: ToolId,
        tool_name: String,
        arguments: Value,
    },
    UsageUpdated {
        usage: Usage,
    },
    RunEnded {
        stop_reason: StopReason,
        provider_details: Value,
    },
}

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
