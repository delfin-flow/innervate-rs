//! Tool contract (R12): a host-registered capability the loop can execute.

use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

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

/// The host's tool capability boundary (R6/R12): the registered catalogue of [`Tool`]s.
///
/// Boot registers one implementation; commands and the runtime resolve it instead of holding a
/// concrete catalogue built outside the registry. The snapshot it returns is still task-scoped:
/// a run carries the catalogue it starts with and cannot change shape mid-conversation.
pub trait ToolRegistry: Send + Sync {
    fn catalogue(&self) -> ToolCatalog;
}

/// The task-scoped catalogue snapshot for one run (R6/R12).
///
/// A snapshot, not the live registry: a tool cannot change shape mid-conversation.
/// It holds the executable `Tool` contract objects and the metadata published to the model.
#[derive(Clone, Default)]
pub struct ToolCatalog {
    tools: BTreeMap<String, Arc<dyn Tool>>,
}

impl ToolCatalog {
    pub fn new() -> Self {
        Self {
            tools: BTreeMap::new(),
        }
    }

    /// Add a tool to the snapshot, keyed by its name.
    pub fn with(mut self, tool: Arc<dyn Tool>) -> Self {
        self.tools.insert(tool.name().to_string(), tool);
        self
    }

    pub fn get(&self, name: &str) -> Option<&Arc<dyn Tool>> {
        self.tools.get(name)
    }

    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.tools.keys().map(|s| s.as_str())
    }

    /// The task-scoped view a run under `allowed` would see (R12/R13): `None` allows everything,
    /// `Some(list)` keeps exactly the named tools. Ordering is stable (name order).
    ///
    /// This is presentation, not authority: the run still authorises every call against its own
    /// snapshot (`Policy`), so a filtered view can never widen what a run may execute.
    pub fn filtered(&self, allowed: Option<&[String]>) -> Self {
        let Some(allowed) = allowed else {
            return self.clone();
        };
        let tools = self
            .tools
            .iter()
            .filter(|(name, _)| allowed.iter().any(|permitted| permitted == *name))
            .map(|(name, tool)| (name.clone(), Arc::clone(tool)))
            .collect();
        Self { tools }
    }

    pub fn len(&self) -> usize {
        self.tools.len()
    }

    pub fn is_empty(&self) -> bool {
        self.tools.is_empty()
    }

    /// The serialisable form published to the model (R12: name, description, schema, effect).
    pub fn to_model_value(&self) -> Value {
        let tools: Vec<Value> = self
            .tools
            .values()
            .map(|tool| {
                serde_json::json!({
                    "name": tool.name(),
                    "description": tool.description(),
                    "input_schema": tool.input_schema(),
                    "effect": effect_to_value(tool.effect()),
                })
            })
            .collect();
        Value::Array(tools)
    }
}

fn effect_to_value(effect: Effect) -> Value {
    serde_json::json!({
        "class": match effect.class {
            crate::domain::effect::EffectClass::ReadOnly => "read_only",
            crate::domain::effect::EffectClass::Write => "write",
            crate::domain::effect::EffectClass::Destructive => "destructive",
        },
        "external_network": effect.external_network,
        "credential_bearing": effect.credential_bearing,
        "idempotent": effect.idempotent,
    })
}
