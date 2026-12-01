//! Confinement contract (R15): the kernel boundary the host can put around the daemon.
//!
//! Pure vocabulary only — the domain owns the rules and the status, the facade owns the syscalls.
//! A component asks this contract two things: *what is enforced now* (so `runtime.status` and
//! `tools.list` can never claim more than the kernel does) and *apply these rules* (at daemon
//! start, before the run loop serves anything).

use crate::domain::confinement::{ConfinementRules, ConfinementStatus};
use crate::domain::error::Error;

/// The OS confinement boundary (R15). One implementation per backend; this milestone ships
/// Landlock.
pub trait Confinement: Send + Sync {
    /// Apply `rules` to the current process and its future children.
    ///
    /// Fails closed (R20): a requested confinement that the kernel cannot enforce is an error
    /// when `rules.required` is set, never a silently unconfined start.
    fn apply(&self, rules: &ConfinementRules) -> Result<ConfinementStatus, Error>;

    /// What the kernel is enforcing right now, as reported to the host.
    fn status(&self) -> ConfinementStatus;
}
