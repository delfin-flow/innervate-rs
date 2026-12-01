//! Tool contract (R12): a host-registered capability the loop can execute.

use std::future::Future;
use std::pin::Pin;

use serde_json::Value;
use tokio_util::sync::CancellationToken;

use crate::domain::effect::Effect;
use crate::domain::error::Error;
use crate::domain::policy::ResourceLimits;
use crate::domain::tool::{ToolArguments, ToolId};

/// A capability the host registered and exposed to the model.
pub trait Tool: Send + Sync {
    fn id(&self) -> &ToolId;
    fn name(&self) -> &str;
    /// The "when to use / when not to use" description published to the model (R12).
    fn description(&self) -> &str;
    /// The effect declaration (R11): metadata, not authority.
    fn effect(&self) -> Effect;
    /// The JSON Schema for this tool's arguments.
    fn input_schema(&self) -> Value;
    /// The argument that names this tool's resource domain (R12), resolved to a canonical value
    /// and authorised **before** execution (R14 step 2). The default is `path`, the file-system
    /// convention; `process.run` names `cwd` and a resource-free tool returns `None`.
    fn resource_field(&self) -> Option<&'static str> {
        Some("path")
    }
    /// Execute with validated arguments, returning the raw output.
    ///
    /// The implementation validates `arguments` against [`Tool::input_schema`] and returns
    /// `tool_invalid_input` on mismatch (R22). `limits` carries the run's host-owned byte/entry
    /// caps (R13), so a tool never invents its own authority. The loop passes the raw output
    /// through the transform before the model sees it (R14/R15).
    ///
    /// **Reserved `$meta` envelope (D16).** A tool whose out-of-band accounting must not reach
    /// the model — today only an expert's provider `usage` (S5/D10) — returns an object with a
    /// `"$meta"` key. The loop lifts that value into `ToolResult.meta`, strips the key from the
    /// output, and rolls a `usage` block inside it up into the run's totals (R25). Any other
    /// tool keeps returning plain data; this is a convention on the output shape, not a new
    /// contract method.
    fn execute<'a>(
        &'a self,
        arguments: &'a ToolArguments,
        limits: &'a ResourceLimits,
        cancel: CancellationToken,
    ) -> Pin<Box<dyn Future<Output = Result<Value, Error>> + Send + 'a>>;
}
