//! Network contract (R18): the narrow egress surface `http.get` executes through.
//!
//! The contract is deliberately one verb (`GET`) over one resource domain (one URL). It has no
//! vocabulary for headers, bodies, methods or redirects on the request side, because the model may
//! not set either: R18 says the egress decision is made **at connect time** on the address the
//! socket actually reaches, not on the URL string, so the interesting policy lives in the facade
//! behind this trait, not in the caller.
//!
//! The response is a canonical form (R14/R15): the facade filters headers down to
//! [`CANONICAL_RESPONSE_HEADERS`], decodes the body lossily and caps it, so the model never sees
//! `set-cookie`, an echoed credential or an unbounded payload.

use std::future::Future;
use std::pin::Pin;
use std::time::Duration;

use tokio_util::sync::CancellationToken;

use crate::domain::error::Error;

/// The response headers a model may see (lowercase, canonical order). Everything else — cookies,
/// auth challenges, hop-by-hop headers, server banners — is dropped before the model sees it
/// (R14/R15: the transform is data governance, not a channel for whatever the peer chose to send).
pub const CANONICAL_RESPONSE_HEADERS: [&str; 5] = [
    "cache-control",
    "content-length",
    "content-type",
    "etag",
    "last-modified",
];

/// A canonical `http.get` result: what the model is allowed to see, nothing more.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpResponse {
    /// The HTTP status code (a 3xx never reaches here: the facade refuses redirects).
    pub status: u16,
    /// The allow-listed response headers, lowercase names, in [`CANONICAL_RESPONSE_HEADERS`] order.
    pub headers: Vec<(String, String)>,
    /// The body, UTF-8 lossy, cut at the run's byte cap.
    pub body: String,
    /// Whether the body was cut at the cap (the model is told so, and does not retry blindly).
    pub truncated: bool,
}

/// One `GET` over the external network, with the run's host-owned budget attached.
///
/// `timeout` and `max_bytes` come from the run's `ResourceLimits` (R13), so the transfer's limits
/// are host-owned data rather than the tool's own guess; `cancel` is the R23 cancellation token.
pub trait Network: Send + Sync {
    fn get<'a>(
        &'a self,
        url: &'a str,
        timeout: Duration,
        max_bytes: u64,
        cancel: CancellationToken,
    ) -> Pin<Box<dyn Future<Output = Result<HttpResponse, Error>> + Send + 'a>>;
}
