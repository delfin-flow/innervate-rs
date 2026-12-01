//! The R30 security fixture family for the `fs.*` tools (note 04).
//!
//! Every case drives the real run loop over the real facade with the host-owned snapshot rules in
//! place: symlink escape, `..` traversal, a write outside the allowed roots, the read/list caps and
//! the immutability of the policy snapshot. The point is that the *decision* stages are the ones
//! under test — a denial is `policy_denied`, a cap is `tool_failed`, and neither ever falls through
//! to execution (R20).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use futures_util::StreamExt;
use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;

use innervate_rs::components::run_loop::RunLoop;
use innervate_rs::components::session::MemorySession;
use innervate_rs::components::tools::fs::fs_catalog;
use innervate_rs::contracts::fs::Fs;
use innervate_rs::contracts::run_service::RunService;
use innervate_rs::domain::approval::ApprovalOutcome;
use innervate_rs::domain::budget::Budget;
use innervate_rs::domain::config::Limits;
use innervate_rs::domain::event::{RunEvent, RunEventKind, StopReason};
use innervate_rs::domain::policy::PolicySnapshot;
use innervate_rs::domain::request::RunRequest;
use innervate_rs::domain::tool::ToolCatalog;
use innervate_rs::facades::demo::SnapshotPolicy;
use innervate_rs::facades::fs::RealFs;
use innervate_rs::testsupport::{
    catalog, FakeApprovalSource, FakeClock, FakeProvider, FakeTool, FakeTransform,
};

/// A per-test fixture root, recreated empty on every run.
fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("innervate-sec-{}-{}", std::process::id(), name));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create fixture root");
    std::fs::canonicalize(dir).expect("canonical fixture root")
}

fn real_fs(root: &Path) -> (Arc<dyn Fs>, PathBuf) {
    let temp_root = root.join("run-tmp");
    let fs = Arc::new(RealFs::new(temp_root.clone()).expect("fs facade")) as Arc<dyn Fs>;
    (fs, temp_root)
}

fn policy(roots: &[&Path]) -> PolicySnapshot {
    PolicySnapshot {
        allowed_roots: Some(
            roots
                .iter()
                .map(|root| root.to_string_lossy().into_owned())
                .collect(),
        ),
        ..PolicySnapshot::default()
    }
}

/// Drive one `fs.*` call through the loop and collect its events.
async fn run_call(
    policy: PolicySnapshot,
    cwd: Option<String>,
    fs: Arc<dyn Fs>,
    temp_root: PathBuf,
    name: &str,
    arguments: Value,
) -> Vec<RunEvent> {
    let tools: ToolCatalog = fs_catalog(fs.clone(), temp_root);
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
        fs,
    );
    let request = RunRequest {
        messages: vec![],
        tools,
        policy,
        budget: Budget::default(),
        limits: Limits::default(),
        provider_details: json!({}),
        cwd,
    };
    loop_
        .run(request, CancellationToken::new())
        .collect::<Vec<_>>()
        .await
}

fn failure(events: &[RunEvent]) -> (String, Value) {
    events
        .iter()
        .find_map(|event| match &event.kind {
            RunEventKind::RunFailed { error } => Some((
                error.code_str().to_string(),
                error.detail().cloned().unwrap_or(Value::Null),
            )),
            _ => None,
        })
        .unwrap_or_else(|| panic!("expected a terminal failure, got {events:?}"))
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

#[tokio::test]
async fn a_permitted_read_returns_the_canonical_contents() {
    let root = scratch("allowed");
    let allowed = root.join("allowed");
    std::fs::create_dir_all(&allowed).unwrap();
    std::fs::write(allowed.join("a.txt"), b"inside").unwrap();
    let (fs, temp_root) = real_fs(&root);

    let events = run_call(
        policy(&[&allowed]),
        Some(allowed.to_string_lossy().into_owned()),
        fs,
        temp_root,
        "fs.read",
        json!({ "path": "a.txt" }),
    )
    .await;

    let output = tool_output(&events);
    assert_eq!(output["contents"], "inside");
    assert_eq!(
        output["path"],
        json!(allowed.join("a.txt").to_string_lossy()),
        "the tool sees the canonical resource, not the relative spelling"
    );
    assert!(matches!(
        events.last().map(|e| &e.kind),
        Some(RunEventKind::RunFinished { .. })
    ));
}

#[tokio::test]
async fn a_read_outside_the_allowed_roots_is_policy_denied() {
    let root = scratch("outside");
    let allowed = root.join("allowed");
    std::fs::create_dir_all(&allowed).unwrap();
    std::fs::write(root.join("secret.txt"), b"secret").unwrap();
    let (fs, temp_root) = real_fs(&root);

    let events = run_call(
        policy(&[&allowed]),
        Some(root.to_string_lossy().into_owned()),
        fs,
        temp_root,
        "fs.read",
        json!({ "path": root.join("secret.txt").to_string_lossy() }),
    )
    .await;

    let (code, _detail) = failure(&events);
    assert_eq!(code, "policy_denied");
    assert!(
        !events
            .iter()
            .any(|e| matches!(e.kind, RunEventKind::ToolStarted { .. })),
        "a denied call must never reach execution (R20)"
    );
}

#[tokio::test]
async fn a_dotdot_traversal_out_of_the_base_is_refused() {
    let root = scratch("dotdot");
    let allowed = root.join("allowed");
    std::fs::create_dir_all(&allowed).unwrap();
    std::fs::write(root.join("secret.txt"), b"secret").unwrap();
    let (fs, temp_root) = real_fs(&root);

    let events = run_call(
        policy(&[&root]),
        Some(allowed.to_string_lossy().into_owned()),
        fs,
        temp_root,
        "fs.read",
        json!({ "path": "../secret.txt" }),
    )
    .await;

    let (code, detail) = failure(&events);
    assert_eq!(code, "policy_denied");
    assert_eq!(detail["kind"], "path_escape");
}

#[tokio::test]
async fn a_symlink_escape_is_refused_by_default() {
    let root = scratch("symlink");
    let allowed = root.join("allowed");
    let outside = root.join("outside");
    std::fs::create_dir_all(&allowed).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("secret.txt"), b"secret").unwrap();
    std::os::unix::fs::symlink(outside.join("secret.txt"), allowed.join("link.txt")).unwrap();
    let (fs, temp_root) = real_fs(&root);

    let events = run_call(
        policy(&[&allowed]),
        Some(allowed.to_string_lossy().into_owned()),
        fs.clone(),
        temp_root.clone(),
        "fs.read",
        json!({ "path": "link.txt" }),
    )
    .await;

    let (code, detail) = failure(&events);
    assert_eq!(code, "policy_denied");
    assert_eq!(detail["kind"], "symlink_refused");

    // With symlink following enabled the target is resolved first, so the roots rule decides.
    let mut following = policy(&[&allowed]);
    following.follow_symlinks = true;
    let events = run_call(
        following,
        Some(allowed.to_string_lossy().into_owned()),
        fs,
        temp_root,
        "fs.read",
        json!({ "path": "link.txt" }),
    )
    .await;
    assert_eq!(failure(&events).0, "policy_denied");
}

#[tokio::test]
async fn a_write_outside_the_allowed_roots_is_policy_denied() {
    let root = scratch("write-outside");
    let allowed = root.join("allowed");
    let outside = root.join("outside");
    std::fs::create_dir_all(&allowed).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    let (fs, temp_root) = real_fs(&root);

    let target = outside.join("written.txt");
    let events = run_call(
        policy(&[&allowed]),
        Some(allowed.to_string_lossy().into_owned()),
        fs,
        temp_root,
        "fs.write",
        json!({ "path": target.to_string_lossy(), "contents": "x" }),
    )
    .await;

    assert_eq!(failure(&events).0, "policy_denied");
    assert!(!target.exists(), "a denied write touches nothing");
}

#[tokio::test]
async fn read_only_mode_denies_the_write_tool() {
    let root = scratch("read-only");
    let (fs, temp_root) = real_fs(&root);
    let mut read_only = policy(&[&root]);
    read_only.read_only = true;

    let events = run_call(
        read_only,
        Some(root.to_string_lossy().into_owned()),
        fs,
        temp_root,
        "fs.write",
        json!({ "path": root.join("x.txt").to_string_lossy(), "contents": "x" }),
    )
    .await;

    assert_eq!(failure(&events).0, "policy_denied");
    assert!(!root.join("x.txt").exists());
}

#[tokio::test]
async fn an_oversize_read_is_capped_and_never_published() {
    let root = scratch("read-cap");
    std::fs::write(root.join("big.txt"), vec![b'x'; 512]).unwrap();
    let (fs, temp_root) = real_fs(&root);
    let mut capped = policy(&[&root]);
    capped.max_read_bytes = Some(16);

    let events = run_call(
        capped,
        Some(root.to_string_lossy().into_owned()),
        fs,
        temp_root,
        "fs.read",
        json!({ "path": root.join("big.txt").to_string_lossy() }),
    )
    .await;

    let (code, detail) = failure(&events);
    assert_eq!(code, "tool_failed");
    assert_eq!(detail["kind"], "read_cap_exceeded");
    assert_eq!(detail["cap"], 16);
}

#[tokio::test]
async fn an_oversize_listing_is_capped() {
    let root = scratch("list-cap");
    for index in 0..5 {
        std::fs::write(root.join(format!("f{index}.txt")), b"").unwrap();
    }
    let (fs, temp_root) = real_fs(&root);
    let mut capped = policy(&[&root]);
    capped.max_list_entries = Some(3);

    let events = run_call(
        capped,
        Some(root.to_string_lossy().into_owned()),
        fs,
        temp_root,
        "fs.list",
        json!({ "path": root.to_string_lossy() }),
    )
    .await;

    let (code, detail) = failure(&events);
    assert_eq!(code, "tool_failed");
    assert_eq!(detail["kind"], "list_cap_exceeded");
}

#[tokio::test]
async fn the_snapshot_is_immutable_for_the_run() {
    let root = scratch("immutable");
    std::fs::write(root.join("a.txt"), b"x").unwrap();
    let (fs, temp_root) = real_fs(&root);

    let mut snapshot = policy(&[&root]);
    snapshot.allowed_tools = Some(vec!["fs.read".to_string()]);
    snapshot.max_read_bytes = Some(4);
    let before = snapshot.clone();

    let limits = snapshot.resource_limits();
    let _ = run_call(
        snapshot.clone(),
        Some(root.to_string_lossy().into_owned()),
        fs,
        temp_root,
        "fs.read",
        json!({ "path": root.join("a.txt").to_string_lossy() }),
    )
    .await;

    assert_eq!(snapshot, before, "a run never mutates the host snapshot");
    assert_eq!(limits.max_read_bytes, Some(4));
    assert_eq!(limits.max_write_bytes, None);
    // The catalogue itself is a snapshot: the demo tools are untouched by the fs family.
    let demo = catalog(vec![FakeTool::new("echo")]);
    assert_eq!(demo.len(), 1);
    assert!(demo.get("fs.read").is_none());
}
