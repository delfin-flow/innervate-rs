//! Shared black-box fixture helpers: a kernel rendezvous for process publication and a pidfd
//! wait for process exit, so no test depends on a polling window.
//!
//! Neither helper sleeps or samples. The FIFO reader and the fixture's writer meet in the
//! kernel (nothing can be missed); a pidfd becomes readable at the process's real exit, which
//! is the event itself, not an approximation of it. The constants below are hang bounds for a
//! broken fixture, never race windows.

#![allow(dead_code)]

use std::path::Path;

use rustix::event::{poll, PollFd, PollFlags, Timespec};
use rustix::io::Errno;
use rustix::process::{pidfd_open, Pid, PidfdFlags};

/// How long a state-based wait may hang before the fixture is declared broken.
pub const HANG_BOUND_SECS: i64 = 30;

/// Create a named pipe at `path` — the rendezvous the fixture publishes its pid on.
pub fn make_fifo(path: &Path) {
    let status = std::process::Command::new("mkfifo")
        .arg(path)
        .status()
        .expect("run mkfifo for the fixture");
    assert!(status.success(), "mkfifo {} failed", path.display());
}

/// Block until the fixture publishes a pid on the FIFO. The writer blocks on open until the
/// reader arrives, so there is no window to miss and nothing to sleep on.
pub fn read_published_pid(fifo: &Path) -> i32 {
    let text = std::fs::read_to_string(fifo).expect("the fixture publishes the grandchild pid");
    text.trim()
        .parse::<i32>()
        .expect("the fixture publishes a numeric pid")
}

/// Whether `pid` has exited, blocking until it does (or the hang bound elapses). A pid that is
/// already gone (ESRCH) counts as exited; a zombie has exited, so its pidfd reports readiness.
pub fn wait_exited(pid: i32) -> bool {
    let Some(pid) = Pid::from_raw(pid) else {
        return false;
    };
    let fd = match pidfd_open(pid, PidfdFlags::empty()) {
        Ok(fd) => fd,
        Err(Errno::SRCH) => return true,
        Err(_) => return false,
    };
    let mut fds = [PollFd::new(&fd, PollFlags::IN)];
    let timeout = Timespec {
        tv_sec: HANG_BOUND_SECS,
        tv_nsec: 0,
    };
    match poll(&mut fds, Some(&timeout)) {
        Ok(0) => false,
        Ok(_) => fds[0].revents().contains(PollFlags::IN),
        Err(_) => false,
    }
}

/// Assert `pid` exits within the hang bound. The caller must already have reached the point
/// where the contract says the process is gone (cancel returned, run finished, task dropped).
pub fn assert_exited(pid: i32, what: &str) {
    assert!(
        wait_exited(pid),
        "{what}: pid {pid} is still running after {HANG_BOUND_SECS} s"
    );
}
