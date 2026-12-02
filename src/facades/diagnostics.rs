//! The diagnostics facades: stderr (the shipped sink) and the null object.
//!
//! stderr is the honest minimum and the only place a daemon's own report may go (R1: stdout is
//! the protocol's, a client's; nothing here writes to it). One line per event, the same shape
//! the rest of the daemon's operator messages use.

use crate::contracts::diagnostics::{Diagnostic, Diagnostics};

/// Writes one line per event to stderr. Never panics: a formatting or write failure is dropped.
pub struct StderrDiagnostics;

impl Diagnostics for StderrDiagnostics {
    fn report(&self, event: Diagnostic) {
        let level = match event.level {
            crate::contracts::diagnostics::Level::Error => "error",
            crate::contracts::diagnostics::Level::Warn => "warn",
            crate::contracts::diagnostics::Level::Info => "info",
        };
        let detail = event
            .detail
            .as_ref()
            .map(|detail| format!(" {detail}"))
            .unwrap_or_default();
        eprintln!(
            "innervate: {level}: {}: {}{detail}",
            event.module, event.message
        );
    }
}

/// Keeps nothing. The default for a test or an embedder that has no operator to talk to.
#[derive(Default)]
pub struct NullDiagnostics;

impl Diagnostics for NullDiagnostics {
    fn report(&self, _event: Diagnostic) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_null_sink_accepts_every_level() {
        let sink = NullDiagnostics;
        sink.report(Diagnostic::error("fs", "boom"));
        sink.report(Diagnostic::warn("fs", "degraded").with_detail(serde_json::json!({ "a": 1 })));
        sink.report(Diagnostic::info("fs", "fine"));
    }
}
