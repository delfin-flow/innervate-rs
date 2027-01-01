//! Diagnostics vocabulary (D17/R32): levels and one reportable event.

use serde::Serialize;
use serde_json::Value;

/// How loud one event is: a singleton panic is `Error`, a degraded capability is `Warn`,
/// lifecycle steps are `Info`, and per-lookup detail (registry access) is `Trace`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    Trace,
    Info,
    Warn,
    Error,
}

impl Level {
    /// The name an operator types in `INNERVATE_LOG`. One token, no aliases.
    pub fn as_str(self) -> &'static str {
        match self {
            Level::Trace => "trace",
            Level::Info => "info",
            Level::Warn => "warn",
            Level::Error => "error",
        }
    }
}

/// One reportable event, attributed to the module that produced it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Diagnostic {
    pub level: Level,
    /// The registered capability's name (`"fs"`, `"provider"`, …), never a secret and never a
    /// path: the same name `runtime.status` reports.
    pub module: &'static str,
    pub message: String,
    /// Structured extra facts. Never carries a credential (R21) and never the raw output of a
    /// failing call.
    pub detail: Option<Value>,
}

impl Diagnostic {
    pub fn error(module: &'static str, message: impl Into<String>) -> Self {
        Self {
            level: Level::Error,
            module,
            message: message.into(),
            detail: None,
        }
    }

    pub fn warn(module: &'static str, message: impl Into<String>) -> Self {
        Self {
            level: Level::Warn,
            module,
            message: message.into(),
            detail: None,
        }
    }

    pub fn trace(module: &'static str, message: impl Into<String>) -> Self {
        Self {
            level: Level::Trace,
            module,
            message: message.into(),
            detail: None,
        }
    }

    pub fn info(module: &'static str, message: impl Into<String>) -> Self {
        Self {
            level: Level::Info,
            module,
            message: message.into(),
            detail: None,
        }
    }

    pub fn with_detail(mut self, detail: Value) -> Self {
        self.detail = Some(detail);
        self
    }
}
