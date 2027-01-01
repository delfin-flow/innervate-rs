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
use innervate_rs::contracts::tool::ToolCatalog;
use innervate_rs::domain::approval::ApprovalOutcome;
use innervate_rs::domain::budget::Budget;
use innervate_rs::domain::config::Limits;
use innervate_rs::domain::event::{RunEvent, RunEventKind, StopReason};
use innervate_rs::domain::policy::PolicySnapshot;
use innervate_rs::domain::request::RunRequest;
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
    let fs = Arc::new(RealFs::new(temp_root.clone())) as Arc<dyn Fs>;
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
        Arc::new(innervate_rs::components::conversation::MemoryConversation::default()),
        fs,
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
        cwd,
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

    let (code, _detail) = refusal(&events);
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

    let (code, detail) = refusal(&events);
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

    let (code, detail) = refusal(&events);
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
    assert_eq!(refusal(&events).0, "policy_denied");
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

    assert_eq!(refusal(&events).0, "policy_denied");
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

    assert_eq!(refusal(&events).0, "policy_denied");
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

    let (code, detail) = refusal(&events);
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

    let (code, detail) = refusal(&events);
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

// ---------------------------------------------------------------------------
// The R18 network fixture family (`http.get`): egress is decided at connect time.
//
// Every case drives the real run loop and the real network facade. The denial cases assert that a
// target whose *address* is special is refused before a socket exists; the redirect and body-cap
// cases drive a local listener through the same connect-time path (the facade admits local peers
// only for this test seam, and the fixture is the only user of it).
// ---------------------------------------------------------------------------

use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicUsize, Ordering};

use tokio::io::{AsyncReadExt, AsyncWriteExt};

use innervate_rs::components::tools::http::http_catalog;
use innervate_rs::contracts::network::Network;
use innervate_rs::facades::network::{RealNetwork, Resolver};

fn network_snapshot() -> PolicySnapshot {
    PolicySnapshot {
        network_allowed: true,
        ..PolicySnapshot::default()
    }
}

/// Drive one `http.get` call through the loop.
async fn run_network_call(
    policy: PolicySnapshot,
    network: Arc<dyn Network>,
    arguments: Value,
) -> Vec<RunEvent> {
    // Each call gets its own scratch root: the default `cargo test` harness runs these fixtures
    // concurrently, and a shared directory would be recreated under a sibling's feet.
    static SEQUENCE: AtomicUsize = AtomicUsize::new(0);
    let sequence = SEQUENCE.fetch_add(1, Ordering::SeqCst) + 1;
    let root = scratch(&format!("network-run-{sequence}"));
    let fs: Arc<dyn Fs> = Arc::new(RealFs::new(root.join("run-tmp")));
    let tools = http_catalog(network);
    let provider = FakeProvider::new().turn(vec![
        FakeProvider::ev_ready("c1", "http.get", arguments),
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
        fs,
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
        cwd: None,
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

/// A resolver that answers a fixed set of addresses (the DNS-rebinding seam, no `/etc/hosts`).
struct FixedResolver(Vec<SocketAddr>);

impl Resolver for FixedResolver {
    fn resolve<'a>(
        &'a self,
        _host: &'a str,
        _port: u16,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<
                    Output = Result<Vec<SocketAddr>, innervate_rs::domain::error::Error>,
                > + Send
                + 'a,
        >,
    > {
        let answers = self.0.clone();
        Box::pin(async move { Ok(answers) })
    }
}

fn resolver_answering(addresses: &[&str]) -> Arc<dyn Resolver> {
    Arc::new(FixedResolver(
        addresses
            .iter()
            .map(|address| {
                let ip: IpAddr = address.parse().expect("fixture address");
                SocketAddr::new(ip, 443)
            })
            .collect(),
    ))
}

/// A one-response local HTTP server: returns the port and a counter of accepted connections, so a
/// fixture can prove a redirect was never followed.
async fn local_server(response: String) -> (u16, Arc<AtomicUsize>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind listener");
    let port = listener.local_addr().expect("listener address").port();
    let hits = Arc::new(AtomicUsize::new(0));
    let counter = hits.clone();
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            counter.fetch_add(1, Ordering::SeqCst);
            let response = response.clone();
            tokio::spawn(async move {
                let mut head = [0u8; 2048];
                let _ = socket.read(&mut head).await;
                let _ = socket.write_all(response.as_bytes()).await;
                let _ = socket.shutdown().await;
            });
        }
    });
    (port, hits)
}

fn plaintext_response(status: &str, headers: &[(&str, &str)], body: &str) -> String {
    let mut response = format!("HTTP/1.1 {status}\r\n");
    for (name, value) in headers {
        response.push_str(&format!("{name}: {value}\r\n"));
    }
    response.push_str(&format!(
        "Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    ));
    response
}

#[tokio::test]
async fn a_loopback_target_is_denied_at_connect_time() {
    let events = run_network_call(
        network_snapshot(),
        Arc::new(RealNetwork::new()),
        json!({ "url": "https://127.0.0.1:8443/private" }),
    )
    .await;

    let (code, detail) = refusal(&events);
    assert_eq!(code, "policy_denied");
    assert_eq!(detail["kind"], "egress_denied");
    assert_eq!(detail["address"], "127.0.0.1");
    // The call reports the refusal as its result (R20/D22); it must carry no body.
    let output = tool_output(&events);
    assert!(
        output.get("error").is_some() && output.get("body").is_none(),
        "a denied egress never returns a body (R20): {output:?}"
    );
}

#[tokio::test]
async fn an_ipv6_local_range_is_denied() {
    for url in [
        "https://[::1]/x",
        "https://[fe80::1]/x",
        "https://[fc00::1]/x",
        "https://[fd12:3456::1]/x",
    ] {
        let events = run_network_call(
            network_snapshot(),
            Arc::new(RealNetwork::new()),
            json!({ "url": url }),
        )
        .await;
        let (code, detail) = refusal(&events);
        assert_eq!(code, "policy_denied", "{url}");
        assert_eq!(detail["kind"], "egress_denied", "{url}");
    }
}

#[tokio::test]
async fn a_cloud_metadata_endpoint_is_denied() {
    let events = run_network_call(
        network_snapshot(),
        Arc::new(RealNetwork::new()),
        json!({ "url": "https://169.254.169.254/latest/meta-data/" }),
    )
    .await;

    let (code, detail) = refusal(&events);
    assert_eq!(code, "policy_denied");
    assert_eq!(detail["kind"], "egress_denied");
    assert_eq!(detail["address"], "169.254.169.254");
}

#[tokio::test]
async fn a_public_name_that_resolves_to_loopback_is_denied() {
    // The URL looks public; the DNS answer is what is refused, which is the rebinding fixture.
    let network = RealNetwork::with_resolver(false, resolver_answering(&["127.0.0.1"]));
    let events = run_network_call(
        network_snapshot(),
        Arc::new(network),
        json!({ "url": "https://docs.public-looking.example/page" }),
    )
    .await;

    let (code, detail) = refusal(&events);
    assert_eq!(code, "policy_denied");
    assert_eq!(detail["kind"], "egress_denied");
    assert_eq!(detail["host"], "docs.public-looking.example");
}

#[tokio::test]
async fn a_mixed_dns_answer_is_denied_as_a_whole() {
    let network =
        RealNetwork::with_resolver(false, resolver_answering(&["93.184.216.34", "10.0.0.9"]));
    let events = run_network_call(
        network_snapshot(),
        Arc::new(network),
        json!({ "url": "https://mixed.example/page" }),
    )
    .await;

    let (code, detail) = refusal(&events);
    assert_eq!(code, "policy_denied");
    assert_eq!(detail["address"], "10.0.0.9");
}

#[tokio::test]
async fn a_private_ip_redirect_is_refused_and_never_followed() {
    let (port, hits) = local_server(plaintext_response(
        "302 Found",
        &[("Location", "http://10.0.0.1/secret")],
        "",
    ))
    .await;
    let network = RealNetwork::new()
        .permit_plaintext()
        .admit_local_peers_for_tests();
    let mut policy = network_snapshot();
    policy.allow_plaintext_http = true;

    let events = run_network_call(
        policy,
        Arc::new(network),
        json!({ "url": format!("http://127.0.0.1:{port}/start") }),
    )
    .await;

    let (code, detail) = refusal(&events);
    assert_eq!(code, "tool_failed");
    assert_eq!(detail["kind"], "redirect_refused");
    assert_eq!(detail["status"], 302);
    assert_eq!(
        hits.load(Ordering::SeqCst),
        1,
        "the redirect target is never dialled (R18)"
    );
}

#[tokio::test]
async fn an_oversized_body_is_cut_at_the_cap_and_reported() {
    let payload = "x".repeat(8 * 1024);
    let (port, _hits) = local_server(plaintext_response(
        "200 OK",
        &[("Content-Type", "text/plain")],
        &payload,
    ))
    .await;
    let network = RealNetwork::new()
        .permit_plaintext()
        .admit_local_peers_for_tests();
    let mut policy = network_snapshot();
    policy.allow_plaintext_http = true;
    policy.max_response_bytes = Some(64);

    let events = run_network_call(
        policy,
        Arc::new(network),
        json!({ "url": format!("http://127.0.0.1:{port}/big") }),
    )
    .await;

    let output = tool_output(&events);
    assert_eq!(output["truncated"], true);
    assert_eq!(output["body"].as_str().expect("body").len(), 64);
    assert_eq!(output["status"], 200);
    let headers = output["headers"].as_array().expect("headers");
    assert!(
        headers
            .iter()
            .any(|h| h["name"] == "content-type" && h["value"] == "text/plain"),
        "the canonical header allow-list is what the model sees: {headers:?}"
    );
}

#[tokio::test]
async fn the_host_allow_list_and_the_cleartext_rule_are_policy_denials() {
    let network = Arc::new(RealNetwork::new());

    let mut limited = network_snapshot();
    limited.allowed_hosts = Some(vec!["docs.example".to_string()]);
    let events = run_network_call(
        limited,
        network.clone(),
        json!({ "url": "https://example.com/x" }),
    )
    .await;
    let (code, detail) = refusal(&events);
    assert_eq!(code, "policy_denied");
    assert_eq!(detail["kind"], "host_not_allowed");

    let events = run_network_call(
        network_snapshot(),
        network,
        json!({ "url": "http://example.com/x" }),
    )
    .await;
    let (code, detail) = refusal(&events);
    assert_eq!(code, "policy_denied");
    assert_eq!(detail["kind"], "scheme_not_allowed");
}
