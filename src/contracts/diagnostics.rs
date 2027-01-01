//! Diagnostics contract (D17/R32): where a module's own report goes.
//!
//! Pure vocabulary lives in the domain (`domain/diagnostics.rs`); this module fixes the sink
//! seam a component reports through.

pub use crate::domain::diagnostics::{Diagnostic, Level};

/// The sink a component reports through. Implementations must not fail (a report that cannot be
/// written is dropped, not retried) — reporting is an observation channel, never control flow.
pub trait Diagnostics: Send + Sync {
    fn report(&self, event: Diagnostic);
}
