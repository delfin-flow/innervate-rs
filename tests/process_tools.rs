//! The R16/R23 process-backed fixtures: `process.run` and `git.read` driven through the real run
//! loop over the real supervisor and the host-owned snapshot.
//!
//! Every case proves a decision or a supervision guarantee, not a happy path: the executable
//! allow-list, the shell refusal, the authorised `cwd`, the byte cap, the deadline, the
//! read-only rule, and — the point of R16 — that cancelling a run reaps the whole process group,
//! grandchild included.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use futures_util::StreamExt;
use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;

use innervate_rs::components::run_loop::RunLoop;
use innervate_rs::components::session::MemorySession;
use innervate_rs::components::tools::{process_catalog, process_tools};
use innervate_rs::contracts::fs::Fs;
use innervate_rs::contracts::run_service::RunService;
use innervate_rs::contracts::tool::ToolCatalog;
use innervate_rs::domain::approval::ApprovalOutcome;
use innervate_rs::domain::budget::Budget;
use innervate_rs::domain::config::Limits;
use innervate_rs::domain::event::{RunEvent, RunEventKind, StopReason};
use innervate_rs::domain::policy::PolicySnapshot;
use innervate_rs::domain::request::RunRequest;
use innervate_rs::facades::demo::SnapshotPolicy;
use innervate_rs::facades::fs::RealFs;
use innervate_rs::facades::process::RealProcess;
use innervate_rs::testsupport::{FakeApprovalSource, FakeClock, FakeProvider, FakeTransform};

mod common;

/// A per-test fixture root, recreated empty on every run.
fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("innervate-proc-{}-{}", std::process::id(), name));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create fixture root");
    std::fs::canonicalize(dir).expect("canonical fixture root")
}

fn real_fs(root: &Path) -> Arc<dyn Fs> {
    Arc::new(RealFs::new(root.join("run-tmp"))) as Arc<dyn Fs>
}

fn policy(root: &Path, executables: &[&str]) -> PolicySnapshot {
    PolicySnapshot {
        allowed_roots: Some(vec![root.to_string_lossy().into_owned()]),
        allowed_executables: Some(executables.iter().map(|name| name.to_string()).collect()),
        ..PolicySnapshot::default()
    }
}

/// Drive one process-backed call through the loop and collect its events.
async fn run_call(
    policy: PolicySnapshot,
    root: &Path,
    name: &str,
    arguments: Value,
) -> Vec<RunEvent> {
    let tools: ToolCatalog = process_catalog(Arc::new(RealProcess::new()));
    let provider = FakeProvider::new().turn(vec![
        FakeProvider::ev_ready("c1", name, arguments),
        FakeProvider::ev_ended(StopReason::ToolCall),
    ]);
    let loop_ = RunLoop::new(
        Arc::new(provider),
        Arc::new(SnapshotPolicy),
        Arc::new(FakeTransform::identity()),
        Arc::new(FakeApprovalSource::answer(ApprovalOutcome::Approved)),
        Arc::new(FakeClock::at_unix_ms(0)),
        Arc::new(MemorySession::default()),
        Arc::new(innervate_rs::components::conversation::MemoryConversation::default()),
        real_fs(root),
    );
    let request = RunRequest {
        run_id: "test-run".to_string(),
        messages: vec![],
        tools,
        policy,
        budget: Budget::default(),
        limits: Limits::default(),
        pricing: Default::default(),
        provider_details: json!({}),
        cwd: Some(root.to_string_lossy().into_owned()),
        model: None,
        provider: None,
        effort: None,
        session_id: None,
        fallback_models: Vec::new(),
        system_prompt: None,
        context_policy: Default::default(),
        context_windows: Default::default(),
        context_policy_hook: None,
    };
    loop_
        .run(request, CancellationToken::new())
        .collect::<Vec<_>>()
        .await
}

/// The code and detail of a refused call: the model-visible `tool_finished` result (R20 amended,
/// D22), or a run-level failure when the refusal was terminal (budget, cancellation).
fn refusal(events: &[RunEvent]) -> (String, Value) {
    let from_result = events.iter().find_map(|event| match &event.kind {
        RunEventKind::ToolFinished { result, .. } => {
            let error = result.output.get("error")?;
            Some((
                error.get("code")?.as_str()?.to_string(),
                error.get("detail").cloned().unwrap_or(Value::Null),
            ))
        }
        _ => None,
    });
    from_result
        .or_else(|| {
            events.iter().find_map(|event| match &event.kind {
                RunEventKind::RunFailed { error } => Some((
                    error.code_str().to_string(),
                    error.detail().cloned().unwrap_or(Value::Null),
                )),
                _ => None,
            })
        })
        .unwrap_or_else(|| panic!("expected a refusal or a terminal failure, got {events:?}"))
}

fn tool_output(events: &[RunEvent]) -> Value {
    events
        .iter()
        .find_map(|event| match &event.kind {
            RunEventKind::ToolFinished { result, .. } => Some(result.output.clone()),
            _ => None,
        })
        .unwrap_or_else(|| panic!("expected a tool result, got {events:?}"))
}

fn started(events: &[RunEvent]) -> bool {
    events
        .iter()
        .any(|event| matches!(event.kind, RunEventKind::ToolStarted { .. }))
}

/// Whether `pid` is still a running process (a zombie no longer runs).
fn pid_running(pid: i32) -> bool {
    match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
        Ok(stat) => stat
            .rsplit_once(')')
            .and_then(|(_, rest)| rest.trim().chars().next())
            .is_some_and(|state| state != 'Z'),
        Err(_) => nix::sys::signal::kill(
            nix::unistd::Pid::from_raw(pid),
            None::<nix::sys::signal::Signal>,
        )
        .is_ok(),
    }
}

// ---------------------------------------------------------------------------
// process.run
// ---------------------------------------------------------------------------

#[tokio::test]
async fn an_allow_listed_executable_runs_in_the_canonical_cwd() {
    let root = scratch("runs");
    let events = run_call(
        policy(&root, &["echo"]),
        &root,
        "process.run",
        json!({ "argv": ["echo", "hello"], "cwd": "." }),
    )
    .await;

    let output = tool_output(&events);
    assert_eq!(output["stdout"], "hello\n");
    assert_eq!(output["exit_code"], 0);
    assert_eq!(output["cwd"], json!(root.to_string_lossy()));
    assert!(matches!(
        events.last().map(|event| &event.kind),
        Some(RunEventKind::RunFinished { .. })
    ));
}

#[tokio::test]
async fn shell_metacharacters_reach_the_program_literally() {
    let root = scratch("literal");
    let events = run_call(
        policy(&root, &["echo"]),
        &root,
        "process.run",
        json!({
            "argv": ["echo", "$(id)", "|", "cat", ">/tmp/innervate-never"],
            "cwd": root.to_string_lossy(),
        }),
    )
    .await;

    assert_eq!(
        tool_output(&events)["stdout"],
        "$(id) | cat >/tmp/innervate-never\n",
        "there is no shell to expand, pipe or redirect"
    );
}

#[tokio::test]
async fn a_non_allow_listed_executable_is_policy_denied_before_execution() {
    let root = scratch("not-allowed");
    let events = run_call(
        policy(&root, &["true"]),
        &root,
        "process.run",
        json!({ "argv": ["echo", "hello"], "cwd": root.to_string_lossy() }),
    )
    .await;

    let (code, detail) = refusal(&events);
    assert_eq!(code, "policy_denied");
    assert_eq!(detail["kind"], "executable_not_allowed");
}

#[tokio::test]
async fn a_shell_is_refused_even_when_allow_listed() {
    let root = scratch("shell");
    let events = run_call(
        policy(&root, &["sh"]),
        &root,
        "process.run",
        json!({ "argv": ["sh", "-c", "true"], "cwd": root.to_string_lossy() }),
    )
    .await;

    let (code, detail) = refusal(&events);
    assert_eq!(code, "tool_invalid_input");
    assert_eq!(detail["reason"], "shell_refused");
}

#[tokio::test]
async fn a_cwd_outside_the_allowed_roots_is_policy_denied() {
    let root = scratch("cwd-escape");
    let allowed = root.join("allowed");
    let outside = root.join("outside");
    std::fs::create_dir_all(&allowed).unwrap();
    std::fs::create_dir_all(&outside).unwrap();

    let events = run_call(
        policy(&allowed, &["echo"]),
        &allowed,
        "process.run",
        json!({ "argv": ["echo", "hello"], "cwd": outside.to_string_lossy() }),
    )
    .await;

    let (code, _detail) = refusal(&events);
    assert_eq!(code, "policy_denied");
    assert!(!started(&events), "the cwd rule decides before execution");
}

#[tokio::test]
async fn read_only_mode_denies_process_execution() {
    let root = scratch("read-only");
    let mut snapshot = policy(&root, &["echo"]);
    snapshot.read_only = true;

    let events = run_call(
        snapshot,
        &root,
        "process.run",
        json!({ "argv": ["echo", "hello"], "cwd": root.to_string_lossy() }),
    )
    .await;

    assert_eq!(refusal(&events).0, "policy_denied");
    assert!(!started(&events));
}

#[tokio::test]
async fn the_output_cap_comes_from_the_snapshot() {
    let root = scratch("cap");
    let mut snapshot = policy(&root, &["echo"]);
    snapshot.max_output_bytes = Some(8);

    let events = run_call(
        snapshot,
        &root,
        "process.run",
        json!({ "argv": ["echo", "0123456789"], "cwd": root.to_string_lossy() }),
    )
    .await;

    let output = tool_output(&events);
    assert_eq!(output["stdout"], "01234567");
    assert_eq!(output["stdout_truncated"], true);
}

#[tokio::test]
async fn a_deadline_is_a_typed_tool_failure() {
    let root = scratch("deadline");
    let mut snapshot = policy(&root, &["sleep"]);
    snapshot.process_timeout_ms = Some(100);

    let events = run_call(
        snapshot,
        &root,
        "process.run",
        json!({ "argv": ["sleep", "30"], "cwd": root.to_string_lossy() }),
    )
    .await;

    let (code, detail) = refusal(&events);
    assert_eq!(code, "tool_failed");
    assert_eq!(detail["kind"], "process_timeout");
}

/// The R16 acceptance case: a fixture script (not the tool) starts a grandchild, the run is
/// cancelled, and the grandchild is gone afterwards.
#[tokio::test(flavor = "multi_thread")]
async fn cancelling_a_run_reaps_the_grandchild() {
    let root = scratch("grandchild");
    // A FIFO is the publication rendezvous: the fixture's `echo > fifo` and this test's read
    // meet in the kernel, so no polling window can expire on a loaded machine.
    let pid_fifo = root.join("grandchild.fifo");
    common::make_fifo(&pid_fifo);
    let script = root.join("fixture.sh");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\nsleep 100 &\necho $! > \"{}\"\nwait\n",
            pid_fifo.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    let executable = script.to_string_lossy().into_owned();

    let tools = process_catalog(Arc::new(RealProcess::new()));
    let provider = FakeProvider::new().turn(vec![
        FakeProvider::ev_ready(
            "c1",
            "process.run",
            json!({ "argv": [executable], "cwd": root.to_string_lossy() }),
        ),
        FakeProvider::ev_ended(StopReason::ToolCall),
    ]);
    let loop_ = RunLoop::new(
        Arc::new(provider),
        Arc::new(SnapshotPolicy),
        Arc::new(FakeTransform::identity()),
        Arc::new(FakeApprovalSource::answer(ApprovalOutcome::Approved)),
        Arc::new(FakeClock::at_unix_ms(0)),
        Arc::new(MemorySession::default()),
        Arc::new(innervate_rs::components::conversation::MemoryConversation::default()),
        real_fs(&root),
    );
    let request = RunRequest {
        run_id: "test-run".to_string(),
        messages: vec![],
        tools,
        policy: policy(&root, &[&executable]),
        budget: Budget::default(),
        limits: Limits::default(),
        pricing: Default::default(),
        provider_details: json!({}),
        cwd: Some(root.to_string_lossy().into_owned()),
        model: None,
        provider: None,
        effort: None,
        session_id: None,
        fallback_models: Vec::new(),
        system_prompt: None,
        context_policy: Default::default(),
        context_windows: Default::default(),
        context_policy_hook: None,
    };

    let cancel = CancellationToken::new();
    let events = tokio::spawn(loop_.run(request, cancel.clone()).collect::<Vec<_>>());

    let grandchild = tokio::task::spawn_blocking(move || common::read_published_pid(&pid_fifo))
        .await
        .expect("the fixture reader joins");
    assert!(
        pid_running(grandchild),
        "the grandchild is alive before cancel"
    );

    cancel.cancel();
    let events = events.await.expect("the run task finishes");
    assert!(
        matches!(
            events.last().map(|event| &event.kind),
            Some(RunEventKind::RunCancelled)
        ),
        "a cancelled run ends as run_cancelled, got {:?}",
        events.last()
    );

    // The run's terminal event is the synchronisation point: the supervisor has signalled the
    // group and reaped the child by the time the run reports `run_cancelled`. A pidfd turns the
    // remaining kernel-side exit into an event to wait on, not a window to poll.
    let gone = tokio::task::spawn_blocking(move || common::wait_exited(grandchild))
        .await
        .expect("the exit watcher joins");
    assert!(
        gone,
        "the grandchild is reaped with its group, not orphaned"
    );
}

// ---------------------------------------------------------------------------
// git.read
// ---------------------------------------------------------------------------

/// A one-commit repository, created directly (a fixture, not the tool).
fn repository(name: &str) -> PathBuf {
    let root = scratch(name);
    let git = |args: &[&str]| {
        let status = std::process::Command::new("git")
            .args([
                "-c",
                "user.name=fixture",
                "-c",
                "user.email=fixture@example.test",
                "-C",
            ])
            .arg(&root)
            .args(args)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("HOME", &root)
            .status()
            .expect("run git for the fixture");
        assert!(status.success(), "fixture git {args:?} failed");
    };
    git(&["init", "-q"]);
    std::fs::write(root.join("a.txt"), b"hello from the fixture\n").unwrap();
    git(&["add", "a.txt"]);
    git(&["commit", "-q", "-m", "first commit"]);
    root
}

#[tokio::test]
async fn git_read_serves_status_log_and_show() {
    let root = repository("git-reads");
    let path = root.to_string_lossy().into_owned();

    let status = run_call(
        policy(&root, &["git"]),
        &root,
        "git.read",
        json!({ "path": path, "verb": "status" }),
    )
    .await;
    assert_eq!(tool_output(&status)["exit_code"], 0);

    let log = run_call(
        policy(&root, &["git"]),
        &root,
        "git.read",
        json!({ "path": path, "verb": "log", "limit": 1 }),
    )
    .await;
    let log = tool_output(&log);
    assert!(log["stdout"].as_str().unwrap().contains("first commit"));

    let show = run_call(
        policy(&root, &["git"]),
        &root,
        "git.read",
        json!({ "path": path, "verb": "show", "rev": "HEAD", "file": "a.txt" }),
    )
    .await;
    assert_eq!(tool_output(&show)["stdout"], "hello from the fixture\n");
}

#[tokio::test]
async fn git_read_requires_the_executable_allow_list() {
    let root = repository("git-not-allowed");
    let events = run_call(
        policy(&root, &["echo"]),
        &root,
        "git.read",
        json!({ "path": root.to_string_lossy(), "verb": "status" }),
    )
    .await;

    let (code, detail) = refusal(&events);
    assert_eq!(code, "policy_denied");
    assert_eq!(detail["kind"], "executable_not_allowed");
}

#[test]
fn the_family_publishes_both_tools() {
    let catalog = process_catalog(Arc::new(RealProcess::new()));
    let names: Vec<&str> = catalog.names().collect();
    assert_eq!(names, vec!["git.read", "process.run"]);
    assert_eq!(process_tools(Arc::new(RealProcess::new())).len(), 2);
}
