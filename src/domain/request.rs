//! Request types: the provider turn request and the run request.

use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::budget::Budget;
use super::config::Limits;
use super::context::{ContextPolicyMode, ContextWindowTable};
use super::effort::Effort;
use super::message::Message;
use super::policy::PolicySnapshot;
use super::pricing::PricingTable;
use crate::contracts::context::ContextPolicy;
use crate::contracts::tool::ToolCatalog;

/// A typed provider/model selection (D10/R31: R6's provider axis).
///
/// A run's default selection lives in config; an expert call overrides it per request so a
/// reasoning-only query can run a cheaper model than its parent. It is never inferred from
/// the messages — it is carried explicitly and recorded in the session log (R26).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelSelection {
    pub provider: String,
    pub model: String,
    /// Optional reasoning effort for this selection (D29); `None` = provider default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<Effort>,
}

impl ModelSelection {
    pub fn new(provider: impl Into<String>, model: impl Into<String>) -> Self {
        Self {
            provider: provider.into(),
            model: model.into(),
            effort: None,
        }
    }

    /// Attach (or clear) the effort for this selection (D29).
    pub fn with_effort(mut self, effort: Option<Effort>) -> Self {
        self.effort = effort;
        self
    }
}

/// A single provider turn request (what the loop passes to `Provider::stream`).
///
/// `provider_details` is the opaque provider-native escape hatch (R10/R24); provider
/// clients are never flattened to a weakest common denominator, but the neutral core
/// stays provider-free.
///
/// `selection` overrides the boot-time provider/model for this one request (`None` = the
/// boot default). The expert capability (S5/D10) is one such request: an empty
/// [`ToolCatalog`] against the same contract, on a cheaper model.
#[derive(Clone)]
pub struct ModelRequest {
    pub messages: Vec<Message>,
    pub tools: ToolCatalog,
    pub budget: Budget,
    pub provider_details: Value,
    pub selection: Option<ModelSelection>,
}

/// A run request: everything the run loop needs for one run.
#[derive(Clone)]
pub struct RunRequest {
    /// The run's identity (R26). The session store writes that run's log under this id, so
    /// it travels with the request rather than being inferred from the transcript.
    pub run_id: String,
    pub messages: Vec<Message>,
    pub tools: ToolCatalog,
    pub policy: PolicySnapshot,
    pub budget: Budget,
    pub limits: Limits,
    /// Host-owned price table for `max_cost_micros` (D24/S9).
    pub pricing: PricingTable,
    pub provider_details: Value,
    /// The base directory a relative resource path is resolved against (R14). `None` lets the
    /// filesystem facade use the process working directory; a host embedding the library sets it
    /// explicitly so a relative path never depends on how the process was started.
    pub cwd: Option<String>,
    /// Per-run model override (D29); `None` = the boot provider's model.
    pub model: Option<String>,
    /// Per-run provider override (D29); `None` = the boot provider identity.
    pub provider: Option<String>,
    /// Per-run reasoning effort override (D29); `None` = no effort sent (provider default),
    /// unless a host folds its config default into the request.
    pub effort: Option<Effort>,
    /// The ordered model fallback chain (D33): when a provider turn fails before any neutral
    /// event, the loop advances to the next model here and retries the same turn. Empty = no
    /// fallback. Model ids only; the chain stays on the boot adapter's provider.
    pub fallback_models: Vec<String>,
    /// Named conversation session (D30). `Some(id)` continues the stored transcript of `id`
    /// and saves the extended transcript on a clean finish; `None` = a stateless run.
    pub session_id: Option<String>,
    /// Per-run system prompt (D40): placed at the front of each provider request and never
    /// written to the stored conversation transcript.
    pub system_prompt: Option<String>,
    /// Which engine context policy runs before each provider request (D38).
    pub context_policy: ContextPolicyMode,
    /// Declared per-model context windows in tokens (D38); empty = no window declared.
    pub context_windows: ContextWindowTable,
    /// Crate-level host context policy hook (D38). Wins over `context_policy` when present.
    pub context_policy_hook: Option<Arc<dyn ContextPolicy>>,
}
