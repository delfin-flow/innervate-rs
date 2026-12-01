//! Transform contract (R14/R15): data governance, never the security perimeter.

use serde_json::Value;

use crate::domain::error::Error;
use crate::domain::tool::ToolCall;

/// Transforms a raw tool output into a model-safe result.
///
/// The transform is data governance (redaction, normalisation, size/shape capping,
/// refusal) for consistency and model-context hygiene — not a sandbox, not a
/// prompt-injection detector. It either returns a well-defined canonical form or
/// refuses; refusing never falls back to raw output (R20).
pub trait Transform: Send + Sync {
    fn transform(&self, raw: &Value, call: &ToolCall) -> Result<Value, Error>;
}
