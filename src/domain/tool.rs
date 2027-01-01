//! Tool identity, calls (completed form only), results and the catalogue snapshot.

use std::fmt;

use serde::{Deserialize, Serialize};
use serde_json::Value;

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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contracts::tool::{Tool, ToolCatalog};
    use crate::domain::effect::Effect;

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

    /// A tool that exists only for the filter test: identity plus a name.
    struct NamedTool(&'static str);

    impl Tool for NamedTool {
        fn id(&self) -> &ToolId {
            static ID: std::sync::OnceLock<ToolId> = std::sync::OnceLock::new();
            ID.get_or_init(|| ToolId::new("test.named"))
        }
        fn name(&self) -> &str {
            self.0
        }
        fn description(&self) -> &str {
            "filter fixture"
        }
        fn effect(&self) -> Effect {
            Effect::read_only()
        }
        fn input_schema(&self) -> Value {
            Value::Object(Default::default())
        }
        fn execute<'a>(
            &'a self,
            _arguments: &'a ToolArguments,
            _limits: &'a crate::domain::policy::ResourceLimits,
            _cancel: tokio_util::sync::CancellationToken,
        ) -> std::pin::Pin<
            Box<
                dyn std::future::Future<Output = Result<Value, crate::domain::error::Error>>
                    + Send
                    + 'a,
            >,
        > {
            Box::pin(async { Ok(Value::Null) })
        }
    }

    fn catalogue() -> ToolCatalog {
        ToolCatalog::new()
            .with(std::sync::Arc::new(NamedTool("a")) as std::sync::Arc<dyn Tool>)
            .with(std::sync::Arc::new(NamedTool("b")) as std::sync::Arc<dyn Tool>)
            .with(std::sync::Arc::new(NamedTool("c")) as std::sync::Arc<dyn Tool>)
    }

    #[test]
    fn filtered_keeps_exactly_the_named_tools() {
        let all = catalogue();
        assert_eq!(all.len(), 3, "no rule keeps everything");
        assert_eq!(
            all.filtered(None).names().collect::<Vec<_>>(),
            ["a", "b", "c"]
        );

        let allowed = vec!["b".to_string()];
        let narrowed = all.filtered(Some(&allowed));
        assert_eq!(narrowed.names().collect::<Vec<_>>(), ["b"]);
        assert!(narrowed.get("a").is_none());

        // An empty allow-list admits nothing (fail closed), an unknown name adds nothing.
        assert!(all.filtered(Some(&[])).is_empty());
        let unknown = vec!["nope".to_string()];
        assert!(all.filtered(Some(&unknown)).is_empty());
        // The source catalogue is untouched: filtering is a view, not a mutation.
        assert_eq!(all.len(), 3);
    }
}
