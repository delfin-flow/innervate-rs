//! Operational budgets (R25): turns, tool calls, time, bytes, subprocess resources.

use serde::{Deserialize, Serialize};
use std::time::Duration;

use crate::domain::error::{Error, ErrorCode};

/// The in-flight tool-call cap when the host sets none (R23). Conservative by default: parallel
/// fan-out is an optimisation, never an unbounded burst.
pub const DEFAULT_MAX_OUTSTANDING_CALLS: usize = 4;

/// The most permits a run may ever hand out, whatever the config says. A ceiling, not a promise:
/// the loop sizes its semaphore at `min(declared, this)`.
pub const MAX_IN_FLIGHT_CALLS: usize = 1024;

/// Operational budgets for a run (R25). All fields optional: `None` = unbounded.
///
/// Durations are stored as milliseconds so they serialise without a clock dependency.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Budget {
    pub max_turns: Option<u64>,
    pub max_tool_calls: Option<u64>,
    /// Maximum tool calls in flight at once (R23). `None` = the default cap; `Some(1)` is
    /// serial execution; `Some(0)` is a configuration error, never an implicit choice.
    pub max_outstanding_calls: Option<u64>,
    pub max_wall_time_ms: Option<u64>,
    pub max_tool_runtime_ms: Option<u64>,
    /// Cumulative provider input bytes per run (R25/S11).
    pub max_bytes_in: Option<u64>,
    /// Cumulative provider output bytes per run (R25/S11).
    pub max_bytes_out: Option<u64>,
    /// Per-subprocess CPU rlimit in milliseconds (R25/S11).
    pub max_subprocess_cpu_ms: Option<u64>,
    /// Per-subprocess virtual-memory rlimit in bytes (R25/S11).
    pub max_subprocess_memory_bytes: Option<u64>,
}

impl Budget {
    /// The effective in-flight cap: the declared value, else [`DEFAULT_MAX_OUTSTANDING_CALLS`].
    /// Zero is refused rather than silently treated as "serial" or "unbounded" (R20).
    pub fn outstanding_call_cap(&self) -> Result<usize, Error> {
        match self.max_outstanding_calls {
            None => Ok(DEFAULT_MAX_OUTSTANDING_CALLS),
            Some(0) => Err(Error::with_detail(
                ErrorCode::Internal,
                serde_json::json!({
                    "kind": "config",
                    "message": "max_outstanding_calls must be at least 1",
                }),
            )),
            // A ceiling, not a promise of that many workers; clamping keeps a mistyped config
            // from turning into an allocation the runtime cannot satisfy.
            Some(n) => Ok(usize::try_from(n)
                .unwrap_or(usize::MAX)
                .min(MAX_IN_FLIGHT_CALLS)),
        }
    }

    pub fn max_wall_time(&self) -> Option<Duration> {
        self.max_wall_time_ms.map(Duration::from_millis)
    }

    pub fn max_tool_runtime(&self) -> Option<Duration> {
        self.max_tool_runtime_ms.map(Duration::from_millis)
    }
}
