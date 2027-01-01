//! The D17/R32 conformance suite: a singleton that fails is logged, retired and the daemon
//! keeps serving.
//!
//! Every case here is a *composition* test — the guard over a double, driven through the real
//! run loop — because the claim is not "catch_unwind works" but "a panicking module cannot take
//! the application with it, and nothing else has to check".

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use futures_util::stream;
use futures_util::StreamExt;
use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;

use innervate_rs::boot::containment::{Guarded, ModuleStatus};
use innervate_rs::boot::guarded::{
    GuardedProcess, GuardedProvider, GuardedRunService, GuardedSessionStore,
};
use innervate_rs::boot::null::{NullProcess, NullProvider, NullSessionStore};

mod common;
use innervate_rs::boot::null::NullDiagnostics;
use innervate_rs::components::run_loop::RunLoop;
use innervate_rs::components::runtime::{Runtime, RuntimeWiring};
use innervate_rs::components::session::MemorySession;
use innervate_rs::components::tool_registry::CatalogueRegistry;
use innervate_rs::components::tools::process_catalog;
use innervate_rs::contracts::approval::ApprovalRegistry;
use innervate_rs::contracts::config::Config;
use innervate_rs::contracts::control::{Control, ServerSocket};
use innervate_rs::contracts::diagnostics::Diagnostics;
use innervate_rs::contracts::fs::Fs;
use innervate_rs::contracts::process::{Process, ProcessOutput, ProcessRequest};
use innervate_rs::contracts::provider::{
    Provider, ProviderEvent, ProviderIdentity, ProviderStream,
};
use innervate_rs::contracts::run_service::RunService;
use innervate_rs::contracts::session::SessionStore;
use innervate_rs::contracts::tool::ToolRegistry;
use innervate_rs::contracts::transport::Transport;
use innervate_rs::domain::approval::ApprovalOutcome;
use innervate_rs::domain::budget::Budget;
use innervate_rs::domain::config::Limits;
use innervate_rs::domain::error::Error;
use innervate_rs::domain::event::{RunEvent, RunEventKind, StopReason};
use innervate_rs::domain::policy::PolicySnapshot;
use innervate_rs::domain::protocol::{
    Envelope, EnvelopePayload, Hello, DEFAULT_MAX_FRAME, PROTOCOL_VERSION,
};
use innervate_rs::domain::request::{ModelRequest, RunRequest};
use innervate_rs::facades::config::ResolvedConfig;
use innervate_rs::facades::demo::SnapshotPolicy;
use innervate_rs::facades::fs::RealFs;
use innervate_rs::facades::process::RealProcess;
use innervate_rs::facades::socket::{UnixControl, UnixServerSocket, UnixSocketTransport};
use innervate_rs::testsupport::{
    catalog, FakeApprovalSource, FakeClock, FakeFs, FakePolicy, FakeProvider, FakeTool,
    FakeTransform,
};

// ---------------------------------------------------------------------------
// Doubles: third-party code that panics where our own code may not.
// ---------------------------------------------------------------------------

/// Panics when the turn is polled. `calls` proves the retired module is never touched again.
struct PanickingProvider {
    calls: AtomicUsize,
}

impl PanickingProvider {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            calls: AtomicUsize::new(0),
        })
    }

    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

impl Provider for PanickingProvider {
    fn stream<'a>(
        &'a self,
        _request: &'a ModelRequest,
        _cancel: CancellationToken,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<ProviderStream, Error>> + Send + 'a>,
    > {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Box::pin(async move { panic!("fixture: the provider panicked") })
    }

    fn provider_identity(&self) -> ProviderIdentity {
        ProviderIdentity {
            provider: "panicking".into(),
            model: "panicking".into(),
        }
    }
}

/// Emits one delta and then panics on the next poll: the mid-stream case.
struct MidStreamProvider;

impl Provider for MidStreamProvider {
    fn stream<'a>(
        &'a self,
        _request: &'a ModelRequest,
        _cancel: CancellationToken,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<ProviderStream, Error>> + Send + 'a>,
    > {
        Box::pin(async move {
            let events = stream::unfold(0u8, |state| async move {
                match state {
                    0 => Some((
                        ProviderEvent::TextDelta {
                            text: "partial".to_string(),
                        },
                        1,
                    )),
                    1 => panic!("fixture: the provider panicked mid-stream"),
                    _ => None,
                }
            });
            Ok(Box::pin(events) as ProviderStream)
        })
    }

    fn provider_identity(&self) -> ProviderIdentity {
        ProviderIdentity {
            provider: "mid-stream".into(),
            model: "mid-stream".into(),
        }
    }
}

/// The real supervisor, driven until the fixture published its grandchild, then panicking
/// **mid-call** — the D9 drop guard has to reap the group while the panic unwinds.
struct PanickingProcess {
    inner: RealProcess,
    pid_file: PathBuf,
}

impl Process for PanickingProcess {
    fn run(
        &self,
        request: ProcessRequest,
        cancel: CancellationToken,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<ProcessOutput, Error>> + Send + '_>,
    > {
        Box::pin(async move {
            let mut inner = Box::pin(self.inner.run(request, cancel));
            loop {
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_millis(10)) => {}
                    outcome = &mut inner => {
                        panic!("fixture: the process finished before the panic: {outcome:?}");
                    }
                }
                if let Some(pid) = read_pid(&self.pid_file) {
                    panic!("fixture: the process supervisor panicked while pid {pid} was live");
                }
            }
        })
    }
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("innervate-cont-{}-{}", std::process::id(), name));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create fixture root");
    std::fs::canonicalize(dir).expect("canonical fixture root")
}

fn read_pid(path: &Path) -> Option<i32> {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| text.trim().parse::<i32>().ok())
}

/// A run loop wired over the fakes, with the provider under test as its only variable.
fn run_loop(provider: Arc<dyn Provider>) -> RunLoop {
    RunLoop::new(
        provider,
        Arc::new(FakePolicy::allow()),
        Arc::new(FakeTransform::identity()),
        Arc::new(FakeApprovalSource::answer(ApprovalOutcome::Approved)),
        Arc::new(FakeClock::at_unix_ms(0)),
        Arc::new(MemorySession::default()),
        Arc::new(innervate_rs::components::conversation::MemoryConversation::default()),
        Arc::new(FakeFs),
    )
}

fn request(tools: innervate_rs::contracts::tool::ToolCatalog) -> RunRequest {
    RunRequest {
        run_id: "run".to_string(),
        messages: vec![],
        tools,
        policy: PolicySnapshot::default(),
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
    }
}

fn terminal(events: &[RunEvent]) -> &RunEventKind {
    events
        .last()
        .map(|event| &event.kind)
        .unwrap_or_else(|| panic!("a run always ends with a terminal event"))
}

fn failure(events: &[RunEvent]) -> (&'static str, Value) {
    match terminal(events) {
        RunEventKind::RunFailed { error } => (
            error.code_str(),
            error.detail().cloned().unwrap_or(Value::Null),
        ),
        other => panic!("expected RunFailed, got {other:?}"),
    }
}

fn guarded_provider<D>(double: D) -> (Arc<dyn Provider>, Arc<ModuleStatus>)
where
    D: Provider + 'static,
{
    let status = Arc::new(ModuleStatus::new());
    let diagnostics: Arc<dyn Diagnostics> = Arc::new(NullDiagnostics);
    let guard = Arc::new(Guarded::new(
        "provider",
        Arc::new(double) as Arc<dyn Provider>,
        Arc::new(NullProvider::default()) as Arc<dyn Provider>,
        Arc::clone(&diagnostics),
        Arc::clone(&status),
    ));
    (
        Arc::new(GuardedProvider::from_guard(guard)) as Arc<dyn Provider>,
        status,
    )
}

// ---------------------------------------------------------------------------
// 1. A panicking provider is retired; a second run fails closed, untouched.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_panicking_provider_is_retired_and_the_next_run_fails_closed() {
    let double = PanickingProvider::new();
    let (provider, status) = guarded_provider(PanickingProviderProxy(Arc::clone(&double)));
    let loop_ = run_loop(provider);

    let first: Vec<RunEvent> = loop_
        .run(
            request(innervate_rs::contracts::tool::ToolCatalog::new()),
            CancellationToken::new(),
        )
        .collect()
        .await;
    let (code, detail) = failure(&first);
    assert_eq!(
        code, "internal",
        "the panicking call fails closed: {first:?}"
    );
    assert_eq!(detail["module"], "provider");
    assert!(!status.is_healthy("provider"), "the module is retired");

    // Identical request, second time: the loop never reaches the double again.
    let second: Vec<RunEvent> = loop_
        .run(
            request(innervate_rs::contracts::tool::ToolCatalog::new()),
            CancellationToken::new(),
        )
        .collect()
        .await;
    let (code, detail) = failure(&second);
    assert_eq!(code, "capability_missing");
    assert_eq!(detail["module"], "provider");
    assert_eq!(
        double.calls(),
        1,
        "the retired instance is never re-invoked"
    );
}

/// A thin `Provider` face over the shared counter (the double itself must live in the test so
/// the counter outlives the guard's `Arc`).
struct PanickingProviderProxy(Arc<PanickingProvider>);

impl Provider for PanickingProviderProxy {
    fn stream<'a>(
        &'a self,
        request: &'a ModelRequest,
        cancel: CancellationToken,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<ProviderStream, Error>> + Send + 'a>,
    > {
        self.0.stream(request, cancel)
    }

    fn provider_identity(&self) -> ProviderIdentity {
        self.0.provider_identity()
    }
}

// ---------------------------------------------------------------------------
// 2. A mid-stream panic is contained: the stream still ends with an `internal` event.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_mid_stream_panic_ends_the_stream_with_an_internal_event() {
    let (provider, status) = guarded_provider(MidStreamProvider);
    let loop_ = run_loop(provider);

    let events: Vec<RunEvent> = loop_
        .run(
            request(innervate_rs::contracts::tool::ToolCatalog::new()),
            CancellationToken::new(),
        )
        .collect()
        .await;

    assert!(
        events.iter().any(
            |event| matches!(&event.kind, RunEventKind::TextDelta { text } if text == "partial")
        ),
        "the events before the panic reached the client: {events:?}"
    );
    let (code, detail) = failure(&events);
    assert_eq!(code, "internal");
    assert_eq!(detail["module"], "provider");
    assert!(!status.is_healthy("provider"));
}

// ---------------------------------------------------------------------------
// 3. A healthy sibling run completes while another module panics.
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread")]
async fn a_healthy_run_completes_while_a_sibling_module_panics() {
    let llm = FakeProvider::new()
        .turn(vec![
            FakeProvider::ev_text("answer"),
            FakeProvider::ev_ended(StopReason::Completed),
        ])
        .turn(vec![
            FakeProvider::ev_text("answer"),
            FakeProvider::ev_ended(StopReason::Completed),
        ]);

    let healthy = run_loop(Arc::new(llm));
    let (provider, _status) = guarded_provider(PanickingProviderProxy(PanickingProvider::new()));
    let panicking = run_loop(provider);

    let healthy_run = tokio::spawn(async move {
        healthy
            .run(
                request(innervate_rs::contracts::tool::ToolCatalog::new()),
                CancellationToken::new(),
            )
            .collect::<Vec<_>>()
            .await
    });
    let panicking_run = tokio::spawn(async move {
        panicking
            .run(
                request(innervate_rs::contracts::tool::ToolCatalog::new()),
                CancellationToken::new(),
            )
            .collect::<Vec<_>>()
            .await
    });

    let healthy_events = healthy_run.await.expect("the healthy run finished");
    let panicking_events = panicking_run.await.expect("the panicking run finished");

    assert!(
        matches!(terminal(&healthy_events), RunEventKind::RunFinished { .. }),
        "the healthy run is unaffected: {healthy_events:?}"
    );
    assert_eq!(failure(&panicking_events).0, "internal");
}

// ---------------------------------------------------------------------------
// 4. A panic inside `process.run` fails the run closed and still reaps the group (D9).
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread")]
async fn a_process_panic_still_reaps_the_process_group() {
    let root = scratch("process-panic");
    let pid_file = root.join("grandchild.pid");
    let script = root.join("fixture.sh");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\nsleep 100 &\necho $! > \"{}\"\nwait\n",
            pid_file.display()
        ),
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let executable = script.to_string_lossy().into_owned();

    let status = Arc::new(ModuleStatus::new());
    let guard = Arc::new(Guarded::new(
        "process",
        Arc::new(PanickingProcess {
            inner: RealProcess::new(),
            pid_file: pid_file.clone(),
        }) as Arc<dyn Process>,
        Arc::new(NullProcess::default()) as Arc<dyn Process>,
        Arc::new(NullDiagnostics) as Arc<dyn Diagnostics>,
        Arc::clone(&status),
    ));
    let process = Arc::new(GuardedProcess::from_guard(guard)) as Arc<dyn Process>;

    let fs: Arc<dyn Fs> = Arc::new(RealFs::new(root.join("run-tmp")));
    let loop_ = RunLoop::new(
        Arc::new(FakeProvider::new().turn(vec![
            FakeProvider::ev_ready(
                "c1",
                "process.run",
                json!({ "argv": [executable], "cwd": root.to_string_lossy() }),
            ),
            FakeProvider::ev_ended(StopReason::ToolCall),
        ])),
        Arc::new(SnapshotPolicy),
        Arc::new(FakeTransform::identity()),
        Arc::new(FakeApprovalSource::answer(ApprovalOutcome::Approved)),
        Arc::new(FakeClock::at_unix_ms(0)),
        Arc::new(MemorySession::default()),
        Arc::new(innervate_rs::components::conversation::MemoryConversation::default()),
        fs,
    );

    let events: Vec<RunEvent> = loop_
        .run(
            RunRequest {
                run_id: "process-panic".to_string(),
                messages: vec![],
                tools: process_catalog(Arc::clone(&process)),
                policy: PolicySnapshot {
                    allowed_roots: Some(vec![root.to_string_lossy().into_owned()]),
                    allowed_executables: Some(vec![executable.clone()]),
                    ..PolicySnapshot::default()
                },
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
            },
            CancellationToken::new(),
        )
        .collect()
        .await;

    // R20 amended (D22): a contained tool panic is that call's result, and the run continues.
    let refusal = events
        .iter()
        .find_map(|event| match &event.kind {
            RunEventKind::ToolFinished { result, .. } => result.output.get("error"),
            _ => None,
        })
        .unwrap_or_else(|| panic!("the panicking call produced no result: {events:?}"));
    assert_eq!(
        refusal["code"], "internal",
        "the tool fails closed: {events:?}"
    );
    assert_eq!(refusal["detail"]["module"], "process");
    assert!(
        matches!(terminal(&events), RunEventKind::RunFinished { .. }),
        "the run survives a contained tool panic: {events:?}"
    );

    let grandchild = read_pid(&pid_file).expect("the fixture published its grandchild");
    // D9's drop guard runs during unwinding: the group is killed as the panicking future is
    // dropped, so the grandchild is gone without anyone asking for a second cancel. A pidfd
    // waits for that exit as an event, not through a polling window.
    let watched = grandchild;
    let exited = tokio::task::spawn_blocking(move || common::wait_exited(watched))
        .await
        .expect("the exit watcher joins");
    assert!(
        exited,
        "the grandchild {grandchild} outlived the contained panic"
    );
}

// ---------------------------------------------------------------------------
// 5. A session store that cannot even resolve its directory leaves the null store serving.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_session_store_that_cannot_resolve_its_directory_does_not_stop_boot() {
    use std::sync::Mutex;

    static ENV: Mutex<()> = Mutex::new(());

    let root = scratch("session-store");
    let config = root.join("config.toml");
    std::fs::write(&config, b"session_store = \"file\"\n").expect("config");

    // Construction resolves the store's directory from the environment, so with neither
    // `XDG_STATE_HOME` nor `HOME` there is nothing to resolve and the module cannot be built.
    // (A directory that resolves but cannot be made `0700` is a *lazy* failure: it is reported
    // on the first append, in the store's own tests — boot does no file-system work.)
    let _guard = ENV.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let previous_state = std::env::var_os("XDG_STATE_HOME");
    let previous_home = std::env::var_os("HOME");
    let previous_log = std::env::var_os("INNERVATE_LOG");
    std::env::remove_var("XDG_STATE_HOME");
    std::env::remove_var("HOME");
    // Boot logs one line per module; the gate's output stays readable.
    std::env::set_var("INNERVATE_LOG", "off");
    let started = innervate_rs::boot::bootstrap_with_config_path(Some(config));
    match previous_log {
        Some(value) => std::env::set_var("INNERVATE_LOG", value),
        None => std::env::remove_var("INNERVATE_LOG"),
    }
    match previous_state {
        Some(value) => std::env::set_var("XDG_STATE_HOME", value),
        None => std::env::remove_var("XDG_STATE_HOME"),
    }
    match previous_home {
        Some(value) => std::env::set_var("HOME", value),
        None => std::env::remove_var("HOME"),
    }

    started.expect("boot serves even when a module cannot be constructed");

    // The capability is still there — it is the null store, and every call fails closed with the
    // module named rather than the daemon refusing to start.
    let store = innervate_rs::registry::app::get::<Arc<dyn SessionStore>>()
        .expect("the session store type is always registered");
    assert!(
        store
            .replay("run")
            .expect_err("the null store replays nothing")
            .code_str()
            == "capability_missing"
    );

    let report = innervate_rs::registry::app::get::<innervate_rs::boot::BootReport>()
        .expect("the boot report is registered");
    let unavailable: Vec<&str> = report.unavailable().map(|module| module.name).collect();
    assert!(
        unavailable.contains(&"session_store"),
        "the report names the module: {unavailable:?}"
    );
}

// ---------------------------------------------------------------------------
// 6. `runtime.status` carries the module roster beside the existing keys.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn runtime_status_reports_the_module_roster() {
    let dir = scratch("status");
    let socket_path = dir.join("control.sock");

    // One module already retired: the report must say so without a failing call.
    let status = Arc::new(ModuleStatus::new());
    let guard: Arc<Guarded<dyn SessionStore>> = Arc::new(Guarded::new(
        "session_store",
        Arc::new(NullSessionStore::default()) as Arc<dyn SessionStore>,
        Arc::new(NullSessionStore::default()) as Arc<dyn SessionStore>,
        Arc::new(NullDiagnostics) as Arc<dyn Diagnostics>,
        Arc::clone(&status),
    ));
    status.retire("session_store");
    let store = Arc::new(GuardedSessionStore::from_guard(guard)) as Arc<dyn SessionStore>;

    let run_loop = run_loop(Arc::new(
        FakeProvider::new().turn(vec![FakeProvider::ev_ended(StopReason::Completed)]),
    ));
    let run_service = Arc::new(GuardedRunService::new(
        "run_service",
        Arc::new(run_loop) as Arc<dyn RunService>,
        Arc::new(innervate_rs::boot::null::NullRunService::default()) as Arc<dyn RunService>,
        Arc::new(NullDiagnostics) as Arc<dyn Diagnostics>,
        Arc::clone(&status),
    )) as Arc<dyn RunService>;

    let approvals = Arc::new(innervate_rs::components::approval_bridge::ApprovalBridge::new());
    let runtime = Arc::new(Runtime::new(RuntimeWiring {
        run_service,
        approvals: approvals as Arc<dyn ApprovalRegistry>,
        tools: Arc::new(CatalogueRegistry::new(catalog(vec![FakeTool::new("echo")])))
            as Arc<dyn ToolRegistry>,
        instance_id: "test-instance".to_string(),
        confinement: Arc::new(innervate_rs::testsupport::FakeConfinement::new(
            Default::default(),
        )),
        sessions: store,
        modules: status,
        diagnostics: Arc::new(NullDiagnostics) as Arc<dyn Diagnostics>,
        config: Arc::new(ResolvedConfig::new(
            innervate_rs::domain::config::AppConfig::default(),
        )) as Arc<dyn Config>,
        control: Arc::new(UnixControl) as Arc<dyn Control>,
        provider_effort: None,
        provider_fallback_models: Vec::new(),
        context_policy: Default::default(),
        context_windows: Default::default(),
    }));

    let listener = Arc::new(UnixServerSocket::new(
        tokio::net::UnixListener::bind(&socket_path).expect("bind"),
    )) as Arc<dyn ServerSocket>;
    let serving = runtime.clone();
    let path = socket_path.clone();
    let handle = tokio::spawn(async move {
        serving
            .serve(
                listener,
                PolicySnapshot::default(),
                Limits::default(),
                Default::default(),
                path,
            )
            .await
    });

    let result = status_over_socket(&socket_path).await;

    assert_eq!(result["instance_id"], "test-instance");
    assert_eq!(result["protocol_version"], PROTOCOL_VERSION);
    assert!(result["confinement"].is_object(), "existing keys are kept");
    let modules = result["modules"]
        .as_array()
        .expect("the roster is part of the status");
    assert!(
        modules
            .iter()
            .any(|module| module["name"] == "session_store" && module["healthy"] == false),
        "the retired module is named: {modules:?}"
    );

    handle.abort();
}

/// Connect, handshake, ask for `runtime.status`, and return its result object.
async fn status_over_socket(socket_path: &Path) -> Value {
    let stream = tokio::net::UnixStream::connect(socket_path)
        .await
        .expect("connect");
    let transport = Arc::new(UnixSocketTransport::new(stream, DEFAULT_MAX_FRAME));
    transport
        .send(
            &serde_json::to_vec(&Envelope::hello(Hello {
                protocol_version: PROTOCOL_VERSION,
                instance_id: None,
                features: vec![],
                max_frame: DEFAULT_MAX_FRAME as u32,
            }))
            .expect("encode hello"),
        )
        .await
        .expect("send hello");
    transport.receive().await.expect("server hello");
    transport
        .send(
            &serde_json::to_vec(&Envelope::request(1, "runtime.status", Some(json!({}))))
                .expect("encode request"),
        )
        .await
        .expect("send status");
    let frame = transport.receive().await.expect("status reply");
    let envelope: Envelope = serde_json::from_slice(&frame).expect("parse status");
    match envelope.payload {
        EnvelopePayload::Result { result, .. } => result,
        other => panic!("runtime.status returned {other:?}"),
    }
}
