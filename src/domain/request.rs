//! Request types: the provider turn request and the run request.

use serde_json::Value;

use super::budget::Budget;
use super::config::Limits;
use super::message::Message;
use super::policy::PolicySnapshot;
use super::tool::ToolCatalog;

/// A single provider turn request (what the loop passes to `Provider::stream`).
///
/// `provider_details` is the opaque provider-native escape hatch (R10/R24); provider
/// clients are never flattened to a weakest common denominator, but the neutral core
/// stays provider-free.
#[derive(Clone)]
pub struct ModelRequest {
    pub messages: Vec<Message>,
    pub tools: ToolCatalog,
    pub budget: Budget,
    pub provider_details: Value,
}

/// A run request: everything the run loop needs for one run.
#[derive(Clone)]
pub struct RunRequest {
    pub messages: Vec<Message>,
    pub tools: ToolCatalog,
    pub policy: PolicySnapshot,
    pub budget: Budget,
    pub limits: Limits,
    pub provider_details: Value,
    /// The base directory a relative resource path is resolved against (R14). `None` lets the
    /// filesystem facade use the process working directory; a host embedding the library sets it
    /// explicitly so a relative path never depends on how the process was started.
    pub cwd: Option<String>,
}
