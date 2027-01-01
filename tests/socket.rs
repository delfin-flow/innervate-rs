//! Conformance suite re-run over the socket (R2/R28): the same `RunLoop` + fakes as
//! `tests/run_service.rs`, with the transport swapped for a real Unix socket served by the
//! runtime component. A divergence here is a defect in the adapter, not a licence for two
//! implementations.

use std::sync::Arc;

use serde_json::json;
use tokio::net::UnixListener;

use innervate_rs::boot::null::NullDiagnostics;
use innervate_rs::components::approval_bridge::ApprovalBridge;
use innervate_rs::components::run_loop::RunLoop;
use innervate_rs::components::runtime::{Runtime, RuntimeWiring};
use innervate_rs::components::session::MemorySession;
use innervate_rs::components::tool_registry::CatalogueRegistry;
use innervate_rs::contracts::approval::ApprovalRegistry;
use innervate_rs::contracts::config::Config;
use innervate_rs::contracts::control::{Control, ServerSocket};
use innervate_rs::contracts::diagnostics::Diagnostics;
use innervate_rs::contracts::run_service::RunService;
use innervate_rs::contracts::tool::ToolRegistry;
use innervate_rs::contracts::transport::Transport;
use innervate_rs::domain::approval::ApprovalOutcome;
use innervate_rs::domain::config::Limits;
use innervate_rs::domain::event::{RunEventKind, StopReason};
use innervate_rs::domain::policy::PolicySnapshot;
use innervate_rs::domain::protocol::{
    is_terminal, Envelope, EnvelopePayload, Hello, DEFAULT_MAX_FRAME, PROTOCOL_VERSION,
};
use innervate_rs::facades::config::ResolvedConfig;
use innervate_rs::facades::socket::{UnixControl, UnixServerSocket, UnixSocketTransport};
use innervate_rs::testsupport::*;

/// Connect, handshake, start a run, and collect the event stream until the terminal event.
async fn run_over_socket(socket_path: &str, prompt: &str) -> Vec<RunEventKind> {
    let stream = tokio::net::UnixStream::connect(socket_path)
        .await
        .expect("connect");
    let transport = Arc::new(UnixSocketTransport::new(stream, DEFAULT_MAX_FRAME));

    let hello = Envelope::hello(Hello {
        protocol_version: PROTOCOL_VERSION,
        instance_id: None,
        features: vec![],
        max_frame: DEFAULT_MAX_FRAME as u32,
    });
    transport
        .send(&serde_json::to_vec(&hello).expect("encode hello"))
        .await
        .expect("send hello");

    let server_hello = transport.receive().await.expect("receive server hello");
    let server_hello: Envelope = serde_json::from_slice(&server_hello).expect("parse hello");
    assert!(matches!(server_hello.payload, EnvelopePayload::Hello(_)));

    transport
        .send(
            &serde_json::to_vec(&Envelope::request(
                0,
                "runs.start",
                Some(json!({ "prompt": prompt })),
            ))
            .expect("encode request"),
        )
        .await
        .expect("send request");

    let mut kinds = Vec::new();
    loop {
        let frame = transport.receive().await.expect("receive event");
        let envelope: Envelope = serde_json::from_slice(&frame).expect("parse envelope");
        match envelope.payload {
            EnvelopePayload::Event(event) => {
                kinds.push(event.event.clone());
                if is_terminal(&event.event) {
                    return kinds;
                }
            }
            EnvelopePayload::Error { error, .. } => panic!("server error: {}", error.message),
            _ => {}
        }
    }
}

#[tokio::test]
async fn socket_path_replays_the_in_process_suite() {
    let dir = std::env::temp_dir().join(format!("innervate-sock-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let socket_path = dir.join("control.sock");
    let _ = std::fs::remove_file(&socket_path);

    // The same fakes as tests/run_service.rs.
    let provider = FakeProvider::new()
        .turn(vec![
            FakeProvider::ev_ready("c1", "echo", json!({ "msg": "hi" })),
            FakeProvider::ev_ended(StopReason::ToolCall),
        ])
        .turn(vec![
            FakeProvider::ev_text("done"),
            FakeProvider::ev_ended(StopReason::Completed),
        ]);

    let run_loop = RunLoop::new(
        Arc::new(provider),
        Arc::new(FakePolicy::allow()),
        Arc::new(FakeTransform::identity()),
        Arc::new(FakeApprovalSource::answer(ApprovalOutcome::Approved)),
        Arc::new(FakeClock::at_unix_ms(0)),
        Arc::new(MemorySession::default()),
        Arc::new(innervate_rs::components::conversation::MemoryConversation::default()),
        Arc::new(FakeFs),
    );

    let approvals = Arc::new(ApprovalBridge::new());
    let runtime = Arc::new(Runtime::new(RuntimeWiring {
        run_service: Arc::new(run_loop) as Arc<dyn RunService>,
        approvals: approvals as Arc<dyn ApprovalRegistry>,
        tools: Arc::new(CatalogueRegistry::new(catalog(vec![FakeTool::new("echo")])))
            as Arc<dyn ToolRegistry>,
        instance_id: "test-instance".to_string(),
        confinement: Arc::new(FakeConfinement::new(Default::default())),
        sessions: Arc::new(MemorySession::default()),
        modules: Arc::new(innervate_rs::boot::containment::ModuleStatus::new()),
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
        UnixListener::bind(&socket_path).expect("bind"),
    )) as Arc<dyn ServerSocket>;
    let runtime_for_serve = runtime.clone();
    let socket_path_for_serve = socket_path.clone();
    let serve_handle = tokio::spawn(async move {
        runtime_for_serve
            .serve(
                listener,
                PolicySnapshot::default(),
                Limits::default(),
                Default::default(),
                socket_path_for_serve,
            )
            .await
    });

    let events = run_over_socket(socket_path.to_str().unwrap(), "ignored").await;

    assert!(events
        .iter()
        .any(|e| matches!(e, RunEventKind::ToolStarted { .. })));
    assert!(events
        .iter()
        .any(|e| matches!(e, RunEventKind::ToolFinished { .. })));
    assert!(matches!(
        events.last(),
        Some(RunEventKind::RunFinished { .. })
    ));

    // Shut the runtime down cleanly.
    let stream = tokio::net::UnixStream::connect(&socket_path)
        .await
        .expect("connect");
    let transport = Arc::new(UnixSocketTransport::new(stream, DEFAULT_MAX_FRAME));
    let hello = Envelope::hello(Hello {
        protocol_version: PROTOCOL_VERSION,
        instance_id: None,
        features: vec![],
        max_frame: DEFAULT_MAX_FRAME as u32,
    });
    transport
        .send(&serde_json::to_vec(&hello).expect("encode"))
        .await
        .expect("send hello");
    let _ = transport.receive().await.expect("server hello");
    transport
        .send(&serde_json::to_vec(&Envelope::request(1, "runtime.stop", None)).expect("encode"))
        .await
        .expect("send stop");

    serve_handle.await.expect("serve joins").expect("serve ok");
    assert!(!socket_path.exists(), "clean exit unlinks the socket");
}
