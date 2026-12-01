//! Operational budgets (R25): turns, tool calls, time, bytes, subprocess resources.

use serde::{Deserialize, Serialize};
use std::time::Duration;

/// Operational budgets for a run (R25). All fields optional: `None` = unbounded.
///
/// Durations are stored as milliseconds so they serialise without a clock dependency.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Budget {
    pub max_turns: Option<u64>,
    pub max_tool_calls: Option<u64>,
    pub max_wall_time_ms: Option<u64>,
    pub max_tool_runtime_ms: Option<u64>,
    pub max_bytes_in: Option<u64>,
    pub max_bytes_out: Option<u64>,
    pub max_subprocess_cpu_ms: Option<u64>,
    pub max_subprocess_memory_bytes: Option<u64>,
}

impl Budget {
    pub fn max_wall_time(&self) -> Option<Duration> {
        self.max_wall_time_ms.map(Duration::from_millis)
    }

    pub fn max_tool_runtime(&self) -> Option<Duration> {
        self.max_tool_runtime_ms.map(Duration::from_millis)
    }
}
