//! The process supervisor facade (R16/R23): the only place a child process is spawned.
//!
//! Guarantees, in this order:
//!
//! 1. **argv-only.** The program and its arguments go straight to the OS; no shell ever parses
//!    them, so `|`, `>`, `$(…)` and quotes are ordinary characters.
//! 2. **Own process group.** The child is spawned with `process_group(0)`, so the group id is the
//!    child's pid. On cancel or deadline the whole group is signalled — SIGTERM, then SIGKILL
//!    after a short grace — and reaped; a grandchild cannot outlive the call (R16).
//! 3. **Scrubbed environment and descriptors.** The inherited environment is cleared and replaced
//!    by the caller's map (R21); stdin is null unless bytes were supplied; stdout/stderr are piped
//!    and capped, with the excess drained so the child never blocks on a full pipe.
//!
//! If the caller drops the future mid-flight (e.g. the loop's own tool deadline), the drop guard
//! SIGKILLs the group, so even that path cannot leave an orphan group behind.
//!
//! 4. **Subprocess rlimits (R25/S11).** When the run sets `max_subprocess_cpu_ms` or
//!    `max_subprocess_memory_bytes`, `RLIMIT_CPU` (whole seconds, rounded up) and `RLIMIT_AS`
//!    are applied in the pre-exec hook, before the child image starts. A child that trips a
//!    limit is reaped and reported as a typed `tool_failed` naming the limit.

// `pre_exec` is an `unsafe` OS seam (like the socket/flock calls); the closure only calls
// async-signal-safe `setrlimit` and returns an `io::Error` on failure.
#![allow(unsafe_code)]

use std::collections::BTreeMap;
use std::future::Future;
use std::io;
use std::pin::Pin;
use std::process::{ExitStatus, Stdio};
use std::time::Duration;

use nix::sys::resource::{rlim_t, setrlimit, Resource};
use nix::sys::signal::{killpg, Signal};
use nix::unistd::Pid;
use serde_json::json;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use crate::contracts::process::{Process, ProcessOutput, ProcessRequest};
use crate::domain::error::{Error, ErrorCode};

/// How long a terminated group gets between SIGTERM and SIGKILL, and how long a finished child's
/// pipes may take to reach EOF before the group is torn down.
const KILL_GRACE: Duration = Duration::from_millis(250);

/// The real process supervisor.
pub struct RealProcess {
    kill_grace: Duration,
}

impl RealProcess {
    pub fn new() -> Self {
        Self {
            kill_grace: KILL_GRACE,
        }
    }

    /// A supervisor with a different SIGTERM→SIGKILL grace (tests use a short one).
    pub fn with_kill_grace(kill_grace: Duration) -> Self {
        Self { kill_grace }
    }

    async fn execute(
        &self,
        request: ProcessRequest,
        cancel: CancellationToken,
    ) -> Result<ProcessOutput, Error> {
        let ProcessRequest {
            argv,
            cwd,
            env,
            stdin,
            timeout,
            max_output_bytes,
            max_cpu_ms,
            max_memory_bytes,
        } = request;
        if argv.is_empty() {
            return Err(invalid("argv_empty"));
        }
        if argv[0].is_empty() {
            return Err(invalid("argv0_empty"));
        }
        if argv.iter().any(|argument| argument.contains('\0')) {
            return Err(invalid("nul_in_argv"));
        }

        let mut command = Command::new(&argv[0]);
        command.args(&argv[1..]);
        command.current_dir(&cwd);
        command.env_clear();
        command.envs(&env);
        command.process_group(0);
        command.kill_on_drop(true);
        // R25/S11: the rlimits must be in place before exec, so they are set in the forked
        // child. CPU is a whole-second kernel limit; round a millisecond cap up.
        let cpu_seconds = max_cpu_ms.map(|ms| ms.div_ceil(1000));
        if cpu_seconds.is_some() || max_memory_bytes.is_some() {
            // SAFETY: the hook runs between fork and exec in the single-threaded child and
            // only invokes the async-signal-safe `setrlimit` syscall.
            unsafe {
                command.pre_exec(move || {
                    if let Some(seconds) = cpu_seconds {
                        let limit = rlim_t::try_from(seconds).unwrap_or(rlim_t::MAX);
                        setrlimit(Resource::RLIMIT_CPU, limit, limit)
                            .map_err(|error| io::Error::from_raw_os_error(error as i32))?;
                    }
                    if let Some(bytes) = max_memory_bytes {
                        let limit = rlim_t::try_from(bytes).unwrap_or(rlim_t::MAX);
                        setrlimit(Resource::RLIMIT_AS, limit, limit)
                            .map_err(|error| io::Error::from_raw_os_error(error as i32))?;
                    }
                    Ok(())
                });
            }
        }
        command.stdin(if stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        });
        command.stdout(Stdio::piped());
        command.stderr(Stdio::piped());

        let mut child = command.spawn().map_err(|error| {
            Error::with_detail(
                ErrorCode::ToolFailed,
                json!({
                    "kind": "spawn_failed",
                    "executable": argv[0],
                    "error": error.to_string(),
                }),
            )
        })?;
        let pid = child.id().ok_or_else(|| {
            Error::with_detail(ErrorCode::ToolFailed, json!({ "kind": "no_pid" }))
        })?;
        let mut guard = GroupGuard::new(pid);

        if let Some(bytes) = stdin {
            if let Some(mut writer) = child.stdin.take() {
                tokio::spawn(async move {
                    let _ = writer.write_all(&bytes).await;
                    let _ = writer.shutdown().await;
                });
            }
        }

        // Our own `Stdio::piped()` is an invariant, but a violated invariant is an internal
        // error, never a panic.
        let stdout = child.stdout.take().ok_or_else(|| {
            Error::with_detail(ErrorCode::Internal, json!({ "kind": "process_stdio" }))
        })?;
        let stderr = child.stderr.take().ok_or_else(|| {
            Error::with_detail(ErrorCode::Internal, json!({ "kind": "process_stdio" }))
        })?;
        let mut stdout_reader = tokio::spawn(read_capped(stdout, max_output_bytes));
        let mut stderr_reader = tokio::spawn(read_capped(stderr, max_output_bytes));

        let mut wait = Box::pin(child.wait());
        let exit = tokio::select! {
            status = &mut wait => Exit::Done(status),
            _ = cancel.cancelled() => Exit::Cancelled,
            _ = tokio::time::sleep(timeout) => Exit::TimedOut,
        };

        let (status, timed_out, cancelled) = match exit {
            Exit::Done(status) => {
                let status = status.map_err(|error| {
                    Error::with_detail(
                        ErrorCode::ToolFailed,
                        json!({ "kind": "wait_failed", "error": error.to_string() }),
                    )
                })?;
                (Some(status), false, false)
            }
            Exit::Cancelled => (None, false, true),
            Exit::TimedOut => (None, true, false),
        };

        if cancelled || timed_out {
            terminate_group(pid, &mut wait, self.kill_grace).await;
        }

        // A cancelled call discards its output; every other path collects what the pipes hold.
        // A descendant that inherited a pipe and outlived its parent is torn down here rather
        // than left to block the read forever.
        let ((stdout, stdout_truncated), (stderr, stderr_truncated)) = if cancelled {
            stdout_reader.abort();
            stderr_reader.abort();
            ((Vec::new(), true), (Vec::new(), true))
        } else {
            (
                drain(&mut stdout_reader, pid, self.kill_grace).await,
                drain(&mut stderr_reader, pid, self.kill_grace).await,
            )
        };

        guard.disarm();

        if cancelled {
            return Err(Error::new(ErrorCode::Cancelled));
        }
        // A child that tripped a configured rlimit is a tool-level failure naming the limit
        // (D18), never a partial success.
        if let Some(kind) = rlimit_hit(
            status.as_ref(),
            max_cpu_ms.is_some(),
            max_memory_bytes.is_some(),
        ) {
            return Err(Error::with_detail(
                ErrorCode::ToolFailed,
                json!({
                    "kind": kind,
                    "max_cpu_ms": max_cpu_ms,
                    "max_memory_bytes": max_memory_bytes,
                }),
            ));
        }
        Ok(ProcessOutput {
            exit_code: status.and_then(|status| status.code()),
            stdout: String::from_utf8_lossy(&stdout).into_owned(),
            stderr: String::from_utf8_lossy(&stderr).into_owned(),
            stdout_truncated,
            stderr_truncated,
            timed_out,
        })
    }
}

impl Default for RealProcess {
    fn default() -> Self {
        Self::new()
    }
}

impl Process for RealProcess {
    fn run(
        &self,
        request: ProcessRequest,
        cancel: CancellationToken,
    ) -> Pin<Box<dyn Future<Output = Result<ProcessOutput, Error>> + Send + '_>> {
        Box::pin(async move { self.execute(request, cancel).await })
    }
}

/// Which of the three outcomes the first `select!` observed.
enum Exit {
    Done(std::io::Result<ExitStatus>),
    Cancelled,
    TimedOut,
}

/// SIGTERM the group, give it a short grace, then SIGKILL and reap the child.
async fn terminate_group(
    pid: u32,
    wait: &mut Pin<Box<impl Future<Output = std::io::Result<ExitStatus>>>>,
    grace: Duration,
) {
    signal_group(pid, Signal::SIGTERM);
    if tokio::time::timeout(grace, &mut *wait).await.is_err() {
        signal_group(pid, Signal::SIGKILL);
        let _ = (&mut *wait).await;
    }
}

/// Collect a capped reader, tearing the group down if a descendant still holds the pipe open.
async fn drain(
    reader: &mut JoinHandle<std::io::Result<(Vec<u8>, bool)>>,
    pid: u32,
    grace: Duration,
) -> (Vec<u8>, bool) {
    match tokio::time::timeout(grace, &mut *reader).await {
        Ok(Ok(Ok(value))) => value,
        Ok(_) => (Vec::new(), true),
        Err(_) => {
            signal_group(pid, Signal::SIGKILL);
            match tokio::time::timeout(grace, &mut *reader).await {
                Ok(Ok(Ok(value))) => value,
                _ => {
                    reader.abort();
                    (Vec::new(), true)
                }
            }
        }
    }
}

/// Read a stream to EOF, keeping at most `cap` bytes but always draining.
async fn read_capped<R>(mut reader: R, cap: usize) -> std::io::Result<(Vec<u8>, bool)>
where
    R: AsyncRead + Unpin,
{
    let mut kept = Vec::new();
    let mut truncated = false;
    let mut chunk = [0u8; 8192];
    loop {
        let read = reader.read(&mut chunk).await?;
        if read == 0 {
            return Ok((kept, truncated));
        }
        let room = cap.saturating_sub(kept.len());
        if read > room {
            truncated = true;
        }
        kept.extend_from_slice(&chunk[..read.min(room)]);
    }
}

/// Send a signal to the process group led by `pid` (the child, spawned with `process_group(0)`).
/// A group that is already gone is not an error: the goal is "no process left", not "the signal
/// was delivered".
fn signal_group(pid: u32, signal: Signal) {
    let Ok(raw) = i32::try_from(pid) else {
        return;
    };
    if raw <= 0 {
        return;
    }
    let _ = killpg(Pid::from_raw(raw), signal);
}

/// Kills the group if the supervising future is dropped before it reaps the child.
struct GroupGuard {
    pid: u32,
    armed: bool,
}

impl GroupGuard {
    fn new(pid: u32) -> Self {
        Self { pid, armed: true }
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for GroupGuard {
    fn drop(&mut self) {
        if self.armed {
            signal_group(self.pid, Signal::SIGKILL);
        }
    }
}

/// A request the supervisor itself refuses (never a partial execution).
fn invalid(reason: &str) -> Error {
    Error::with_detail(
        ErrorCode::ToolInvalidInput,
        json!({ "reason": reason, "field": "argv" }),
    )
}

/// A scrubbed environment: nothing inherited from the daemon (R21). Public so the tool families
/// build their child environments from the same baseline.
pub fn scrubbed_env() -> BTreeMap<String, String> {
    BTreeMap::from([
        (
            "PATH".to_string(),
            "/usr/local/bin:/usr/bin:/bin".to_string(),
        ),
        ("LC_ALL".to_string(), "C".to_string()),
    ])
}

/// Which subprocess rlimit, if any, the child's exit status shows it tripped (S11/R25).
///
/// `RLIMIT_CPU` sends SIGXCPU, or SIGKILL when the soft and hard limits are equal; a memory
/// cap makes an allocation fail and the child terminate non-zero. Neither is our own kill: the
/// cancelled/timed-out paths are handled before this check.
fn rlimit_hit(
    status: Option<&ExitStatus>,
    cpu_limited: bool,
    memory_limited: bool,
) -> Option<&'static str> {
    use std::os::unix::process::ExitStatusExt;
    let status = status?;
    if cpu_limited
        && matches!(status.signal(), Some(signal) if signal == libc::SIGXCPU || signal == libc::SIGKILL)
    {
        return Some("subprocess_cpu_limit");
    }
    if memory_limited && !status.success() {
        return Some("subprocess_memory_limit");
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};

    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("innervate-proc-{}-{}", std::process::id(), name));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create scratch dir");
        std::fs::canonicalize(dir).expect("canonical scratch dir")
    }

    fn runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("runtime")
    }

    fn blocking<F: Future>(future: F) -> F::Output {
        runtime().block_on(future)
    }

    fn request(cwd: &Path, argv: &[&str]) -> ProcessRequest {
        ProcessRequest {
            argv: argv.iter().map(|value| value.to_string()).collect(),
            cwd: cwd.to_path_buf(),
            env: scrubbed_env(),
            stdin: None,
            timeout: Duration::from_secs(10),
            max_output_bytes: 64 * 1024,
            max_cpu_ms: None,
            max_memory_bytes: None,
        }
    }

    fn supervisor() -> RealProcess {
        RealProcess::with_kill_grace(Duration::from_millis(50))
    }

    /// Whether `pid` is still a running process (a zombie no longer runs).
    fn pid_running(pid: i32) -> bool {
        match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
            Ok(stat) => {
                // "<pid> (<comm>) <state> ..." — `comm` may contain spaces or parentheses.
                stat.rsplit_once(')')
                    .and_then(|(_, rest)| rest.trim().chars().next())
                    .is_some_and(|state| state != 'Z')
            }
            Err(_) => nix::sys::signal::kill(Pid::from_raw(pid), None).is_ok(),
        }
    }

    /// Create the FIFO the fixture publishes its grandchild pid on — a kernel rendezvous, so
    /// the reader cannot miss the write and nothing has to sleep on a clock.
    fn fifo(path: &Path) {
        let status = std::process::Command::new("mkfifo")
            .arg(path)
            .status()
            .expect("run mkfifo for the fixture");
        assert!(status.success(), "mkfifo {} failed", path.display());
    }

    /// Read the published grandchild pid. Blocks until the fixture's writer arrives: opening
    /// the FIFO for write and for read meet in the kernel, so there is no window to poll.
    fn published_pid(path: &Path) -> i32 {
        let text = std::fs::read_to_string(path).expect("the fixture publishes the grandchild pid");
        text.trim()
            .parse::<i32>()
            .expect("the fixture publishes a numeric pid")
    }

    /// Whether `pid` has exited, waiting on a pidfd so readiness is the process's real exit.
    /// A pid already gone (ESRCH) counts as exited; the bound is a hang guard, not a window.
    fn wait_exited(pid: i32) -> bool {
        use rustix::event::{poll, PollFd, PollFlags, Timespec};
        use rustix::io::Errno;
        use rustix::process::{pidfd_open, PidfdFlags};

        let Some(pid) = rustix::process::Pid::from_raw(pid) else {
            return false;
        };
        let fd = match pidfd_open(pid, PidfdFlags::empty()) {
            Ok(fd) => fd,
            Err(Errno::SRCH) => return true,
            Err(_) => return false,
        };
        let mut fds = [PollFd::new(&fd, PollFlags::IN)];
        let timeout = Timespec {
            tv_sec: 30,
            tv_nsec: 0,
        };
        match poll(&mut fds, Some(&timeout)) {
            Ok(0) => false,
            Ok(_) => fds[0].revents().contains(PollFlags::IN),
            Err(_) => false,
        }
    }

    fn assert_reaped(pid: i32, what: &str) {
        assert!(
            wait_exited(pid),
            "{what}: pid {pid} is still running after 30 s"
        );
    }

    #[test]
    fn runs_an_argv_without_a_shell_and_reports_the_exit_code() {
        let root = scratch("literal");
        let output = blocking(supervisor().run(
            request(&root, &["echo", "$(id); | > \"literal\""]),
            CancellationToken::new(),
        ))
        .expect("run");

        assert_eq!(
            output.stdout.trim_end_matches('\n'),
            "$(id); | > \"literal\"",
            "argv is passed literally: no expansion, no pipe, no redirection"
        );
        assert_eq!(output.exit_code, Some(0));
        assert!(!output.timed_out);
    }

    #[test]
    fn clears_the_inherited_environment() {
        let root = scratch("env");
        std::env::set_var("INNERVATE_INHERITED_PROBE", "leaked");
        let output = blocking(supervisor().run(
            request(
                &root,
                &[
                    "sh",
                    "-c",
                    "printf '%s' \"${INNERVATE_INHERITED_PROBE:-absent}\"",
                ],
            ),
            CancellationToken::new(),
        ))
        .expect("run");
        assert_eq!(output.stdout, "absent");
    }

    #[test]
    fn caps_both_streams_while_draining_the_excess() {
        let root = scratch("cap");
        let mut request = request(
            &root,
            &["sh", "-c", "head -c 100000 /dev/zero | tr '\\0' x"],
        );
        request.max_output_bytes = 32;
        let output = blocking(supervisor().run(request, CancellationToken::new())).expect("run");

        assert_eq!(output.stdout.len(), 32, "the cap decides what is kept");
        assert!(output.stdout_truncated);
        assert!(!output.stderr_truncated);
        assert_eq!(output.exit_code, Some(0), "draining lets the child finish");
    }

    #[test]
    fn a_non_zero_exit_is_a_result_not_a_failure() {
        let root = scratch("exit");
        let output = blocking(supervisor().run(
            request(&root, &["sh", "-c", "echo boom >&2; exit 3"]),
            CancellationToken::new(),
        ))
        .expect("run");
        assert_eq!(output.exit_code, Some(3));
        assert_eq!(output.stderr.trim_end_matches('\n'), "boom");
    }

    #[test]
    fn stdin_is_written_and_then_closed() {
        let root = scratch("stdin");
        let mut request = request(&root, &["cat"]);
        request.stdin = Some(b"hello".to_vec());
        let output = blocking(supervisor().run(request, CancellationToken::new())).expect("run");
        assert_eq!(output.stdout, "hello");
    }

    #[test]
    fn a_missing_executable_is_a_typed_failure() {
        let root = scratch("missing");
        let error = blocking(supervisor().run(
            request(&root, &["innervate-definitely-not-a-binary"]),
            CancellationToken::new(),
        ))
        .unwrap_err();
        assert_eq!(error.code(), ErrorCode::ToolFailed);
        assert_eq!(error.detail().unwrap()["kind"], "spawn_failed");
    }

    #[test]
    fn the_deadline_is_reported_and_the_process_is_terminated() {
        let root = scratch("timeout");
        let mut request = request(&root, &["sleep", "30"]);
        request.timeout = Duration::from_millis(100);
        let output = blocking(supervisor().run(request, CancellationToken::new())).expect("run");

        assert!(output.timed_out);
        assert_eq!(output.exit_code, None, "terminated by a signal");
    }

    #[test]
    fn a_cancel_terminates_the_whole_group_including_a_grandchild() {
        let root = scratch("grandchild");
        let pid_fifo = root.join("grandchild.fifo");
        fifo(&pid_fifo);
        let fixture = format!("sleep 100 & echo $! > {}; wait", pid_fifo.display());
        let process = supervisor();

        let cancel = CancellationToken::new();
        let mut request = request(&root, &["sh", "-c", &fixture]);
        request.timeout = Duration::from_secs(30);

        let token = cancel.clone();
        let run = std::thread::spawn(move || blocking(process.run(request, token)));

        let grandchild = published_pid(&pid_fifo);
        assert!(
            pid_running(grandchild),
            "the grandchild is alive before cancel"
        );

        cancel.cancel();
        let error = run.join().expect("run thread").unwrap_err();
        assert_eq!(error.code(), ErrorCode::Cancelled);
        assert_reaped(grandchild, "after cancel");
    }

    #[test]
    fn dropping_the_call_kills_the_group() {
        let root = scratch("drop");
        let pid_fifo = root.join("dropped.fifo");
        fifo(&pid_fifo);
        let fixture = format!("sleep 100 & echo $! > {}; wait", pid_fifo.display());
        let runtime = runtime();

        let task = {
            let _context = runtime.enter();
            let process = std::sync::Arc::new(supervisor());
            let mut request = request(&root, &["sh", "-c", &fixture]);
            request.timeout = Duration::from_secs(30);
            tokio::spawn(async move { process.run(request, CancellationToken::new()).await })
        };

        let grandchild = published_pid(&pid_fifo);
        assert!(pid_running(grandchild));
        task.abort();
        // Awaiting the cancelled handle is the synchronisation point: the task's future has
        // been dropped, so the drop guard has already signalled the group.
        let _ = runtime.block_on(task);
        assert_reaped(grandchild, "after the call is dropped");
    }
}
