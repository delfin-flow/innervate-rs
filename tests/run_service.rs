//! Conformance suite (in-process): `RunService` is callable from `tests/` with no TTY and
//! no global registry — the same suite note 03 re-runs over the socket.

use std::sync::Arc;

use futures_util::StreamExt;
use serde_json::json;
use tokio_util::sync::CancellationToken;

use innervate_rs::components::run_loop::RunLoop;
use innervate_rs::components::session::MemorySession;
use innervate_rs::contracts::run_service::RunService;
use innervate_rs::contracts::session::Session;
use innervate_rs::contracts::tool::ToolCatalog;
use innervate_rs::domain::approval::ApprovalOutcome;
use innervate_rs::domain::budget::Budget;
use innervate_rs::domain::config::Limits;
use innervate_rs::domain::event::{RunEventKind, StopReason};
use innervate_rs::domain::policy::PolicySnapshot;
use innervate_rs::domain::request::RunRequest;
use innervate_rs::testsupport::*;

fn request(tools: ToolCatalog) -> RunRequest {
    RunRequest {
        run_id: "test-run".to_string(),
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

#[tokio::test]
async fn library_path_runs_end_to_end() {
    let provider = FakeProvider::new()
        .turn(vec![
            FakeProvider::ev_ready("c1", "echo", json!({ "msg": "hi" })),
            FakeProvider::ev_ended(StopReason::ToolCall),
        ])
        .turn(vec![
            FakeProvider::ev_text("done"),
            FakeProvider::ev_ended(StopReason::Completed),
        ]);

    let loop_ = RunLoop::new(
        Arc::new(provider),
        Arc::new(FakePolicy::allow()),
        Arc::new(FakeTransform::identity()),
        Arc::new(FakeApprovalSource::answer(ApprovalOutcome::Approved)),
        Arc::new(FakeClock::at_unix_ms(0)),
        Arc::new(MemorySession::default()),
        Arc::new(innervate_rs::components::conversation::MemoryConversation::default()),
        Arc::new(FakeFs),
    );

    let events = loop_
        .run(
            request(catalog(vec![FakeTool::new("echo")])),
            CancellationToken::new(),
        )
        .collect::<Vec<_>>()
        .await;

    assert!(events
        .iter()
        .any(|e| matches!(e.kind, RunEventKind::ToolStarted { .. })));
    assert!(events
        .iter()
        .any(|e| matches!(e.kind, RunEventKind::ToolFinished { .. })));
    assert!(matches!(
        events.last().map(|e| &e.kind),
        Some(RunEventKind::RunFinished { .. })
    ));
    for window in events.windows(2) {
        assert!(window[0].seq < window[1].seq);
    }
}

#[tokio::test]
async fn session_records_transformed_results_only() {
    let session = Arc::new(MemorySession::default());
    let provider = FakeProvider::new().turn(vec![
        FakeProvider::ev_ready("c1", "echo", json!({ "msg": "hi" })),
        FakeProvider::ev_ended(StopReason::ToolCall),
    ]);
    let loop_ = RunLoop::new(
        Arc::new(provider),
        Arc::new(FakePolicy::allow()),
        Arc::new(FakeTransform::redact(json!("<redacted>"))),
        Arc::new(FakeApprovalSource::answer(ApprovalOutcome::Approved)),
        Arc::new(FakeClock::at_unix_ms(0)),
        session.clone(),
        Arc::new(innervate_rs::components::conversation::MemoryConversation::default()),
        Arc::new(FakeFs),
    );
    let _ = loop_
        .run(
            request(catalog(vec![FakeTool::new("echo")])),
            CancellationToken::new(),
        )
        .collect::<Vec<_>>()
        .await;

    let entries = session.entries();
    assert!(entries.iter().any(|e| matches!(
        &e.kind,
        innervate_rs::domain::session::SessionEntryKind::ToolResult(_)
    )));
    assert!(entries.iter().any(|e| matches!(
        &e.kind,
        innervate_rs::domain::session::SessionEntryKind::Outcome { .. }
    )));
}
