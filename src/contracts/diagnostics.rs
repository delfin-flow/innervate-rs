//! Diagnostics contract (D17/R32): where a module's own report goes.
//!
//! The containment guard is the only producer today: when a singleton panics it must say so
//! **somewhere the operator reads**, and it must not reach for a global logger to do it. A
//! contract keeps the locator at one (R8): the guard is handed the reporter, the reporter is
//! registered like every other capability, and a test can assert on what was reported without
//! capturing a process-wide stream.
//!
//! Pure vocabulary only — printing is the facade's job (`facades/diagnostics.rs`).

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

/// The sink a component reports through. Implementations must not fail (a report that cannot be
/// written is dropped, not retried) — reporting is an observation channel, never control flow.
pub trait Diagnostics: Send + Sync {
    fn report(&self, event: Diagnostic);
}
