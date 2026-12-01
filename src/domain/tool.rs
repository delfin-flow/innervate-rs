//! Tool identity, calls (completed form only), results and the catalogue snapshot.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::contracts::tool::Tool;

use super::effect::Effect;
use super::error::{Error, ErrorCode};

/// An opaque tool-call identifier, synthesised by the provider (R22).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct ToolId(pub String);

impl ToolId {
    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ToolId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Tool arguments, validated once at construction (R22: the JSON parse happens here,
/// never downstream).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolArguments(Value);

impl ToolArguments {
    /// Wrap an already-parsed value. Only called from the completion boundary.
    pub fn from_json(value: Value) -> Self {
        Self(value)
    }

    /// Parse a complete argument string exactly once.
    pub fn parse(s: &str) -> Result<Self, Error> {
        let value: Value = serde_json::from_str(s).map_err(|e| {
            Error::with_detail(
                ErrorCode::ToolInvalidInput,
                serde_json::json!({ "parse_error": e.to_string() }),
            )
        })?;
        Ok(Self(value))
    }

    pub fn as_value(&self) -> &Value {
        &self.0
    }

    pub fn into_value(self) -> Value {
        self.0
    }
}

/// A complete tool call. No partial form exists: this type is only constructed once the
/// arguments are accumulated and parsed (R22 — never dispatch from a partial delta).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolCall {
    pub id: ToolId,
    pub name: String,
    pub arguments: ToolArguments,
}

/// The transformed, model-safe tool result. Raw output never takes this type (R15/R20).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolResult {
    pub call_id: ToolId,
    pub output: Value,
    pub meta: Option<Value>,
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
            super::effect::EffectClass::ReadOnly => "read_only",
            super::effect::EffectClass::Write => "write",
            super::effect::EffectClass::Destructive => "destructive",
        },
        "external_network": effect.external_network,
        "credential_bearing": effect.credential_bearing,
        "idempotent": effect.idempotent,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments_parse_once_and_reject_garbage() {
        let ok = ToolArguments::parse(r#"{"path": "/etc/hosts"}"#).expect("valid json");
        assert_eq!(ok.as_value()["path"], "/etc/hosts");

        let bad = ToolArguments::parse("{not json");
        assert!(bad.is_err());
        assert_eq!(
            bad.unwrap_err().code(),
            ErrorCode::ToolInvalidInput,
            "malformed args are a typed error"
        );
    }

    #[test]
    fn catalogue_snapshots_names_and_lookup() {
        // A catalogue's shape is exercised through a real tool in the conformance
        // suite; here we only pin the empty/default shape.
        let empty = ToolCatalog::new();
        assert!(empty.is_empty());
        assert!(empty.get("anything").is_none());
        assert_eq!(empty.to_model_value(), Value::Array(vec![]));
    }
}
