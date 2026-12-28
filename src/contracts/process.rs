//! Process contract (R16): the argv-only execution surface the `process.run` and `git.read`
//! tools run through.
//!
//! The contract owns no authority. The caller (the tool) builds `argv` from validated
//! arguments, supplies a **scrubbed** environment map rather than inheriting the parent's
//! (R21), and takes the deadline and the output cap from the run's host-owned snapshot (R13).
//! The facade is the only place the OS is touched.

use std::collections::BTreeMap;
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::time::Duration;

use tokio_util::sync::CancellationToken;

use crate::domain::error::Error;

/// One controlled execution request.
///
/// Everything is owned so the trait stays object-safe and the call site free of lifetime
/// plumbing. `argv` is passed straight to the OS: no shell ever parses it (R16).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessRequest {
    /// The program and its arguments, in order. `argv[0]` is the executable.
    pub argv: Vec<String>,
    /// The working directory, already canonical and authorised (R14/R15).
    pub cwd: PathBuf,
    /// The child's **complete** environment; the supervisor clears the inherited one (R21).
    pub env: BTreeMap<String, String>,
    /// Bytes written to the child's stdin; `None` closes stdin immediately.
    pub stdin: Option<Vec<u8>>,
    /// The per-call deadline (R23). Hitting it terminates the process group.
    pub timeout: Duration,
    /// The cap applied to stdout and to stderr, independently (R16).
    pub max_output_bytes: usize,
    /// Per-subprocess CPU rlimit in milliseconds (R25/S11), applied before exec.
    pub max_cpu_ms: Option<u64>,
    /// Per-subprocess virtual-memory rlimit in bytes (R25/S11), applied before exec.
    pub max_memory_bytes: Option<u64>,
}

/// One completed execution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessOutput {
    /// The exit code, or `None` when the process was terminated by a signal.
    pub exit_code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    /// Whether that stream exceeded [`ProcessRequest::max_output_bytes`]. The excess is drained
    /// and discarded, so the child never blocks on a full pipe.
    pub stdout_truncated: bool,
    pub stderr_truncated: bool,
    /// Whether the deadline elapsed and the supervisor terminated the process group. The shipped
    /// tools turn this into `tool_failed { kind: "process_timeout" }`: a timeout is never a
    /// successful tool result (R20). A cancel is a typed `cancelled` error instead.
    pub timed_out: bool,
}

/// The process supervisor contract (R16/R23).
///
/// An implementation spawns `argv` directly (no shell), in its own process group, with a cleared
/// environment replaced by `env`, stdin null unless provided, and stdout/stderr capped. A cancel
/// or a deadline terminates the **group** — SIGTERM, then SIGKILL after a short grace — and reaps
/// it, so a grandchild never outlives the call (R16: a dropped child does not kill descendants).
/// A cancel is a typed `cancelled` error; a deadline is reported with `timed_out: true`.
pub trait Process: Send + Sync {
    fn run(
        &self,
        request: ProcessRequest,
        cancel: CancellationToken,
    ) -> Pin<Box<dyn Future<Output = Result<ProcessOutput, Error>> + Send + '_>>;
}
