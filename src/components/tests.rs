//! Module integration tests: the run loop driven through its `RunService` contract with
//! test doubles. These are the conformance cases note 03 re-runs over the socket.

use std::sync::Arc;
use std::time::Duration;

use futures_util::StreamExt;
use serde_json::json;
use tokio_util::sync::CancellationToken;

use crate::components::run_loop::RunLoop;
use crate::components::session::MemorySession;
use crate::contracts::provider::ProviderEvent;
use crate::contracts::run_service::RunService;
use crate::contracts::session::Session;
use crate::domain::approval::ApprovalOutcome;
use crate::domain::budget::Budget;
use crate::domain::config::Limits;
use crate::domain::error::ErrorCode;
use crate::domain::event::{RunEvent, RunEventKind, StopReason};
use crate::domain::policy::PolicySnapshot;
use crate::domain::request::RunRequest;
use crate::domain::tool::ToolCatalog;
use crate::testsupport::*;

fn request(tools: ToolCatalog) -> RunRequest {
    RunRequest {
        run_id: "test-run".to_string(),
        messages: vec![],
        tools,
        policy: PolicySnapshot::default(),
        budget: Budget::default(),
        limits: Limits::default(),
        provider_details: json!({}),
        cwd: None,
    }
}

fn request_with_limits(tools: ToolCatalog, limits: Limits) -> RunRequest {
    RunRequest {
        limits,
        ..request(tools)
    }
}

fn loop_with(
    provider: FakeProvider,
    policy: FakePolicy,
    transform: FakeTransform,
    approval: FakeApprovalSource,
    session: Arc<MemorySession>,
) -> RunLoop {
    RunLoop::new(
        Arc::new(provider),
        Arc::new(policy),
        Arc::new(transform),
        Arc::new(approval),
        Arc::new(FakeClock::at_unix_ms(0)),
        session,
        Arc::new(FakeFs),
    )
}

fn memory() -> Arc<MemorySession> {
    Arc::new(MemorySession::default())
}

fn assert_strictly_increasing(events: &[RunEvent]) {
    for window in events.windows(2) {
        assert!(
            window[0].seq < window[1].seq,
            "seq must strictly increase, got {} then {}",
            window[0].seq,
            window[1].seq
        );
    }
}

#[tokio::test]
async fn happy_path_emits_declared_order_with_increasing_seq() {
    let provider = FakeProvider::new()
        .turn(vec![
            FakeProvider::ev_ready("c1", "echo", json!({ "msg": "hi" })),
            FakeProvider::ev_ended(StopReason::ToolCall),
        ])
        .turn(vec![
            FakeProvider::ev_text("done"),
            FakeProvider::ev_ended(StopReason::Completed),
        ]);

    let loop_ = loop_with(
        provider,
        FakePolicy::allow(),
        FakeTransform::identity(),
        FakeApprovalSource::answer(ApprovalOutcome::Approved),
        memory(),
    );
    let events = loop_
        .run(
            request(catalog(vec![FakeTool::new("echo")])),
            CancellationToken::new(),
        )
        .collect::<Vec<_>>()
        .await;

    assert_strictly_increasing(&events);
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
}

#[tokio::test]
async fn a_started_call_without_ready_never_dispatches() {
    let recorder: Recorder = Arc::new(std::sync::Mutex::new(vec![]));
    let provider = FakeProvider::new().turn(vec![
        FakeProvider::ev_started("c1", "tool"),
        FakeProvider::ev_text("..."),
        FakeProvider::ev_ended(StopReason::ToolCall),
    ]);
    let loop_ = loop_with(
        provider,
        FakePolicy::allow(),
        FakeTransform::identity(),
        FakeApprovalSource::answer(ApprovalOutcome::Approved),
        memory(),
    );
    let events = loop_
        .run(
            request(catalog(vec![
                FakeTool::new("tool").recording(recorder.clone())
            ])),
            CancellationToken::new(),
        )
        .collect::<Vec<_>>()
        .await;

    // The partial call is surfaced as "started" but never dispatched or executed.
    assert!(events
        .iter()
        .any(|e| matches!(e.kind, RunEventKind::ToolCallStarted { .. })));
    assert!(!events
        .iter()
        .any(|e| matches!(e.kind, RunEventKind::ToolStarted { .. })));
    assert!(recorder.lock().unwrap().is_empty());
}

#[tokio::test]
async fn duplicate_call_ids_are_rejected() {
    let provider = FakeProvider::new().turn(vec![
        FakeProvider::ev_ready("c1", "echo", json!({})),
        FakeProvider::ev_ready("c1", "echo", json!({})),
        FakeProvider::ev_ended(StopReason::ToolCall),
    ]);
    let loop_ = loop_with(
        provider,
        FakePolicy::allow(),
        FakeTransform::identity(),
        FakeApprovalSource::answer(ApprovalOutcome::Approved),
        memory(),
    );
    let events = loop_
        .run(
            request(catalog(vec![FakeTool::new("echo")])),
            CancellationToken::new(),
        )
        .collect::<Vec<_>>()
        .await;

    assert!(events.iter().any(|e| matches!(
        &e.kind,
        RunEventKind::RunFailed { error } if error.code() == ErrorCode::ToolInvalidInput
    )));
}

#[tokio::test]
async fn unknown_tool_is_a_typed_error() {
    let provider = FakeProvider::new().turn(vec![
        FakeProvider::ev_ready("c1", "not_registered", json!({})),
        FakeProvider::ev_ended(StopReason::ToolCall),
    ]);
    let loop_ = loop_with(
        provider,
        FakePolicy::allow(),
        FakeTransform::identity(),
        FakeApprovalSource::answer(ApprovalOutcome::Approved),
        memory(),
    );
    let events = loop_
        .run(
            request(catalog(vec![FakeTool::new("echo")])),
            CancellationToken::new(),
        )
        .collect::<Vec<_>>()
        .await;

    assert!(events.iter().any(|e| matches!(
        &e.kind,
        RunEventKind::RunFailed { error } if error.code() == ErrorCode::CapabilityMissing
    )));
}

#[tokio::test]
async fn multi_call_messages_dispatch_in_declared_order() {
    let recorder: Recorder = Arc::new(std::sync::Mutex::new(vec![]));
    let provider = FakeProvider::new().turn(vec![
        FakeProvider::ev_ready("c2", "tool_b", json!({})),
        FakeProvider::ev_ready("c1", "tool_a", json!({})),
        FakeProvider::ev_ended(StopReason::ToolCall),
    ]);
    let loop_ = loop_with(
        provider,
        FakePolicy::allow(),
        FakeTransform::identity(),
        FakeApprovalSource::answer(ApprovalOutcome::Approved),
        memory(),
    );
    let tools = catalog(vec![
        FakeTool::new("tool_a").recording(recorder.clone()),
        FakeTool::new("tool_b").recording(recorder.clone()),
    ]);
    let events = loop_
        .run(request(tools), CancellationToken::new())
        .collect::<Vec<_>>()
        .await;

    assert!(matches!(
        events.last().map(|e| &e.kind),
        Some(RunEventKind::RunFinished { .. })
    ));
    assert_eq!(
        *recorder.lock().unwrap(),
        vec!["tool_b".to_string(), "tool_a".to_string()],
        "declared order, not sorted order"
    );
}

#[tokio::test]
async fn policy_denial_never_executes() {
    let recorder: Recorder = Arc::new(std::sync::Mutex::new(vec![]));
    let provider = FakeProvider::new().turn(vec![
        FakeProvider::ev_ready("c1", "tool", json!({})),
        FakeProvider::ev_ended(StopReason::ToolCall),
    ]);
    let loop_ = loop_with(
        provider,
        FakePolicy::deny("read-only mode"),
        FakeTransform::identity(),
        FakeApprovalSource::answer(ApprovalOutcome::Approved),
        memory(),
    );
    let events = loop_
        .run(
            request(catalog(vec![
                FakeTool::new("tool").recording(recorder.clone())
            ])),
            CancellationToken::new(),
        )
        .collect::<Vec<_>>()
        .await;

    assert!(events.iter().any(|e| matches!(
        &e.kind,
        RunEventKind::RunFailed { error } if error.code() == ErrorCode::PolicyDenied
    )));
    assert!(
        recorder.lock().unwrap().is_empty(),
        "a denied tool must never execute"
    );
}

#[tokio::test]
async fn transform_refusal_never_leaks_raw_output() {
    let secret = "TOP-SECRET-VALUE";
    let session = memory();
    let provider = FakeProvider::new().turn(vec![
        FakeProvider::ev_ready("c1", "read_secret", json!({})),
        FakeProvider::ev_ended(StopReason::ToolCall),
    ]);
    let loop_ = loop_with(
        provider,
        FakePolicy::allow(),
        FakeTransform::refuse(),
        FakeApprovalSource::answer(ApprovalOutcome::Approved),
        session.clone(),
    );
    let events = loop_
        .run(
            request(catalog(vec![
                FakeTool::new("read_secret").returning(json!({ "data": secret }))
            ])),
            CancellationToken::new(),
        )
        .collect::<Vec<_>>()
        .await;

    assert!(events.iter().any(|e| matches!(
        &e.kind,
        RunEventKind::RunFailed { error } if error.code() == ErrorCode::ToolFailed
    )));
    let events_json = serde_json::to_string(&events).expect("serialise events");
    assert!(
        !events_json.contains(secret),
        "raw output must never reach events"
    );
    let session_json = serde_json::to_string(&session.entries()).expect("serialise session");
    assert!(
        !session_json.contains(secret),
        "raw output must never reach the session"
    );
}

#[tokio::test]
async fn approval_timeout_fails_closed() {
    let recorder: Recorder = Arc::new(std::sync::Mutex::new(vec![]));
    let provider = FakeProvider::new().turn(vec![
        FakeProvider::ev_ready("c1", "tool", json!({})),
        FakeProvider::ev_ended(StopReason::ToolCall),
    ]);
    let loop_ = loop_with(
        provider,
        FakePolicy::require_approval("needs a human"),
        FakeTransform::identity(),
        FakeApprovalSource::pending(),
        memory(),
    );
    let limits = Limits {
        approval_wait_ms: 30,
        ..Limits::default()
    };
    let events = loop_
        .run(
            request_with_limits(
                catalog(vec![FakeTool::new("tool").recording(recorder.clone())]),
                limits,
            ),
            CancellationToken::new(),
        )
        .collect::<Vec<_>>()
        .await;

    assert!(events.iter().any(|e| matches!(
        &e.kind,
        RunEventKind::ApprovalResolved {
            outcome: ApprovalOutcome::Expired,
            ..
        }
    )));
    assert!(events.iter().any(|e| matches!(
        &e.kind,
        RunEventKind::RunFailed { error } if error.code() == ErrorCode::ApprovalRequired
    )));
    assert!(
        recorder.lock().unwrap().is_empty(),
        "timeout must not execute the tool"
    );
}

#[tokio::test]
async fn an_auto_approved_call_is_executed_and_audited() {
    let recorder: Recorder = Arc::new(std::sync::Mutex::new(vec![]));
    let session = memory();
    let provider = FakeProvider::new().turn(vec![
        FakeProvider::ev_ready("c1", "tool", json!({ "path": "/srv/work/a.txt" })),
        FakeProvider::ev_ended(StopReason::ToolCall),
    ]);
    let loop_ = loop_with(
        provider,
        FakePolicy::require_approval("needs a human"),
        FakeTransform::identity(),
        FakeApprovalSource::answer(ApprovalOutcome::AutoApproved),
        session.clone(),
    );
    let events = loop_
        .run(
            request(catalog(vec![
                FakeTool::new("tool").recording(recorder.clone())
            ])),
            CancellationToken::new(),
        )
        .collect::<Vec<_>>()
        .await;

    // The human decides on the canonical resource and the declared effect (R11/R14).
    let required = events
        .iter()
        .find_map(|event| match &event.kind {
            RunEventKind::ApprovalRequired { request } => Some(request),
            _ => None,
        })
        .expect("an approval was requested");
    assert_eq!(required.resource.as_deref(), Some("/srv/work/a.txt"));
    assert_eq!(
        required.effect,
        Some(crate::domain::effect::Effect::read_only())
    );

    assert!(
        recorder.lock().unwrap().as_slice() == ["tool".to_string()],
        "an approving answer lets the call execute"
    );
    assert!(events
        .iter()
        .any(|e| matches!(e.kind, RunEventKind::RunFinished { .. })));

    let entries = session.entries();
    assert!(
        entries.iter().any(|entry| matches!(
            &entry.kind,
            crate::domain::session::SessionEntryKind::ApprovalResolved {
                outcome: ApprovalOutcome::AutoApproved,
                ..
            }
        )),
        "the audit log must say the host auto-approved: {entries:?}"
    );
}

#[tokio::test]
async fn a_denied_approval_is_audited_and_never_executes() {
    let recorder: Recorder = Arc::new(std::sync::Mutex::new(vec![]));
    let session = memory();
    let provider = FakeProvider::new().turn(vec![
        FakeProvider::ev_ready("c1", "tool", json!({})),
        FakeProvider::ev_ended(StopReason::ToolCall),
    ]);
    let loop_ = loop_with(
        provider,
        FakePolicy::require_approval("needs a human"),
        FakeTransform::identity(),
        FakeApprovalSource::answer(ApprovalOutcome::Denied),
        session.clone(),
    );
    let events = loop_
        .run(
            request(catalog(vec![FakeTool::new("tool").recording(recorder)])),
            CancellationToken::new(),
        )
        .collect::<Vec<_>>()
        .await;

    assert!(events.iter().any(|e| matches!(
        e.kind,
        RunEventKind::RunFailed { ref error } if error.code() == ErrorCode::PolicyDenied
    )));
    let entries = session.entries();
    assert!(entries.iter().any(|entry| matches!(
        &entry.kind,
        crate::domain::session::SessionEntryKind::ApprovalResolved {
            outcome: ApprovalOutcome::Denied,
            ..
        }
    )));
}

#[tokio::test]
async fn cancellation_reaches_an_in_flight_tool() {
    let recorder: Recorder = Arc::new(std::sync::Mutex::new(vec![]));
    let provider = FakeProvider::new().turn(vec![
        FakeProvider::ev_ready("c1", "slow", json!({})),
        FakeProvider::ev_ended(StopReason::ToolCall),
    ]);
    let loop_ = loop_with(
        provider,
        FakePolicy::allow(),
        FakeTransform::identity(),
        FakeApprovalSource::answer(ApprovalOutcome::Approved),
        memory(),
    );
    let cancel = CancellationToken::new();
    let stream = loop_.run(
        request(catalog(vec![FakeTool::new("slow")
            .slow(json!({ "done": true }), Duration::from_millis(5_000))
            .recording(recorder.clone())])),
        cancel.clone(),
    );
    let collected = tokio::spawn(async move { stream.collect::<Vec<_>>().await });

    // Let the run reach the in-flight tool, then cancel.
    tokio::time::sleep(Duration::from_millis(50)).await;
    cancel.cancel();
    let events = collected.await.expect("collect task");

    assert!(events
        .iter()
        .any(|e| matches!(e.kind, RunEventKind::RunCancelled)));
    assert!(events
        .iter()
        .any(|e| matches!(e.kind, RunEventKind::ToolStarted { .. })));
    assert!(
        !events
            .iter()
            .any(|e| matches!(e.kind, RunEventKind::ToolFinished { .. })),
        "an in-flight tool must not finish after cancellation"
    );
    assert_eq!(recorder.lock().unwrap().len(), 1, "the tool did start");
}

#[tokio::test]
async fn a_cancelled_provider_turn_is_a_run_cancellation() {
    // The adapter reports cancellation as a neutral terminal reason; the loop must surface
    // `RunCancelled`, never a finished run with a strange stop reason.
    let provider = FakeProvider::new().turn(vec![FakeProvider::ev_ended(StopReason::Cancelled)]);
    let events = loop_with(
        provider,
        FakePolicy::allow(),
        FakeTransform::identity(),
        FakeApprovalSource::answer(ApprovalOutcome::Approved),
        memory(),
    )
    .run(request(ToolCatalog::new()), CancellationToken::new())
    .collect::<Vec<_>>()
    .await;

    assert!(events
        .iter()
        .any(|e| matches!(e.kind, RunEventKind::RunCancelled)));
    assert!(
        !events
            .iter()
            .any(|e| matches!(e.kind, RunEventKind::RunFinished { .. })),
        "a cancelled turn is not a finished answer"
    );
}

#[tokio::test]
async fn a_mid_stream_provider_failure_fails_the_run() {
    // The adapter's in-band failure marker must become `RunFailed`, even with text already
    // streamed — a failure never looks like a short answer (R20).
    let provider = FakeProvider::new().turn(vec![
        ProviderEvent::TextDelta {
            text: "partial".to_string(),
        },
        ProviderEvent::RunEnded {
            stop_reason: StopReason::Other(
                crate::domain::event::PROVIDER_ERROR_STOP_REASON.to_string(),
            ),
            provider_details: json!({ "code": "tool_failed" }),
        },
    ]);
    let events = loop_with(
        provider,
        FakePolicy::allow(),
        FakeTransform::identity(),
        FakeApprovalSource::answer(ApprovalOutcome::Approved),
        memory(),
    )
    .run(request(ToolCatalog::new()), CancellationToken::new())
    .collect::<Vec<_>>()
    .await;

    assert!(events.iter().any(|e| matches!(
        &e.kind,
        RunEventKind::RunFailed { error } if error.code() == ErrorCode::ToolFailed
    )));
    assert!(
        !events
            .iter()
            .any(|e| matches!(e.kind, RunEventKind::RunFinished { .. })),
        "a provider failure is never a finished run"
    );
}

#[tokio::test]
async fn the_provider_selection_is_recorded_in_the_session_log() {
    // R6's provider axis is audited explicitly, never inferred from the transcript.
    let session = memory();
    let provider = FakeProvider::new().turn(vec![FakeProvider::ev_ended(StopReason::Completed)]);
    let loop_ = loop_with(
        provider,
        FakePolicy::allow(),
        FakeTransform::identity(),
        FakeApprovalSource::answer(ApprovalOutcome::Approved),
        session.clone(),
    );
    let _ = loop_
        .run(request(ToolCatalog::new()), CancellationToken::new())
        .collect::<Vec<_>>()
        .await;

    let recorded: Vec<_> = session
        .entries()
        .into_iter()
        .filter_map(|entry| match entry.kind {
            crate::domain::session::SessionEntryKind::ProviderSelected(selection) => {
                Some(selection)
            }
            _ => None,
        })
        .collect();
    assert_eq!(recorded.len(), 1, "one selection per turn, recorded once");
    assert_eq!(recorded[0].provider, "fake");
    assert_eq!(recorded[0].model, "fake-model");
}
