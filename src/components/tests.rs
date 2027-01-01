//! Module integration tests: the run loop driven through its `RunService` contract with
//! test doubles. These are the conformance cases note 03 re-runs over the socket.

use std::sync::Arc;
use std::time::Duration;

use futures_util::StreamExt;
use serde_json::json;
use tokio_util::sync::CancellationToken;

use crate::components::run_loop::RunLoop;
use crate::components::session::MemorySession;
use crate::components::tools::expert::ExpertTool;
use crate::contracts::provider::{Provider, ProviderEvent, ProviderStream};
use crate::contracts::run_service::RunService;
use crate::contracts::session::Session;
use crate::contracts::tool::Tool;
use crate::contracts::tool::ToolCatalog;
use crate::domain::approval::ApprovalOutcome;
use crate::domain::budget::Budget;
use crate::domain::config::Limits;
use crate::domain::error::{Error, ErrorCode};
use crate::domain::event::{RunEvent, RunEventKind, StopReason};
use crate::domain::expert::ExpertProfile;
use crate::domain::policy::PolicySnapshot;
use crate::domain::request::{ModelSelection, RunRequest};
use crate::domain::session::SessionEntryKind;
use crate::domain::usage::Usage;
use crate::testsupport::*;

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
        Arc::new(crate::components::conversation::MemoryConversation::default()),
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

/// The refusal a call produced, as the model sees it: `(call_id, code)` from its tool result.
fn refusals(events: &[crate::domain::event::RunEvent]) -> Vec<(String, String)> {
    events
        .iter()
        .filter_map(|event| match &event.kind {
            RunEventKind::ToolFinished { result, .. } => result
                .output
                .get("error")
                .and_then(|error| error.get("code"))
                .and_then(|code| code.as_str())
                .map(|code| (result.call_id.as_str().to_string(), code.to_string())),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn policy_denial_is_a_result_and_never_executes() {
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

    // R20 amended (D22): the refusal is the call's result, the run continues.
    assert_eq!(
        refusals(&events),
        vec![("c1".to_string(), "policy_denied".to_string())],
        "the model sees the denial: {events:?}"
    );
    assert!(matches!(
        events.last().map(|event| &event.kind),
        Some(RunEventKind::RunFinished { .. })
    ));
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

    // A refused transform is this call's result; the raw value is still never published.
    assert_eq!(
        refusals(&events),
        vec![("c1".to_string(), "tool_failed".to_string())],
        "the refusal is reported as a tool failure result: {events:?}"
    );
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
    assert_eq!(
        refusals(&events),
        vec![("c1".to_string(), "approval_required".to_string())],
        "a timeout is a refusal the model sees, never an implicit yes: {events:?}"
    );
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

    assert_eq!(
        refusals(&events),
        vec![("c1".to_string(), "policy_denied".to_string())],
        "a denied approval is a policy denial result: {events:?}"
    );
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

// ---------------------------------------------------------------------------
// R23 / D15 — bounded parallel fan-out
// ---------------------------------------------------------------------------

fn request_with(tools: ToolCatalog, limits: Limits, budget: Budget) -> RunRequest {
    RunRequest {
        limits,
        budget,
        ..request(tools)
    }
}

fn budget_with_cap(cap: u64) -> Budget {
    Budget {
        max_outstanding_calls: Some(cap),
        ..Budget::default()
    }
}

fn started_ids(events: &[RunEvent]) -> Vec<String> {
    events
        .iter()
        .filter_map(|event| match &event.kind {
            RunEventKind::ToolStarted { call_id, .. } => Some(call_id.as_str().to_string()),
            _ => None,
        })
        .collect()
}

fn finished_ids(events: &[RunEvent]) -> Vec<String> {
    events
        .iter()
        .filter_map(|event| match &event.kind {
            RunEventKind::ToolFinished { call_id, .. } => Some(call_id.as_str().to_string()),
            _ => None,
        })
        .collect()
}

fn policy_decision_count(entries: &[crate::domain::session::SessionEntry]) -> usize {
    entries
        .iter()
        .filter(|entry| {
            matches!(
                entry.kind,
                crate::domain::session::SessionEntryKind::PolicyDecision { .. }
            )
        })
        .count()
}

fn tool_result_count(entries: &[crate::domain::session::SessionEntry]) -> usize {
    entries
        .iter()
        .filter(|entry| {
            matches!(
                entry.kind,
                crate::domain::session::SessionEntryKind::ToolResult(_)
            )
        })
        .count()
}

#[tokio::test]
async fn independent_reads_overlap_and_commit_in_declared_order() {
    let barrier = Arc::new(tokio::sync::Barrier::new(2));
    let tool = BarrierTool::new("meet", Arc::clone(&barrier)).with_wait(Duration::from_secs(5));
    let witness = tool.witness();

    let provider = FakeProvider::new()
        .turn(vec![
            FakeProvider::ev_ready("c1", "meet", json!({ "id": "one" })),
            FakeProvider::ev_ready("c2", "meet", json!({ "id": "two" })),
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
        .run(request(catalog(vec![tool])), CancellationToken::new())
        .collect::<Vec<_>>()
        .await;

    // Two calls can only leave the shared barrier together: overlap is observed, never timed.
    let entries = witness
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone();
    assert_eq!(entries.len(), 2, "both calls entered: {events:?}");
    assert!(
        entries.iter().any(|entry| entry.in_flight == 2),
        "the witness must see both calls inside at once: {entries:?} / {events:?}"
    );

    assert_eq!(started_ids(&events), vec!["c1", "c2"], "{events:?}");
    assert_eq!(finished_ids(&events), vec!["c1", "c2"], "{events:?}");
    assert!(
        matches!(
            events.last().map(|event| &event.kind),
            Some(RunEventKind::RunFinished {
                outcome: innervate_run_outcome
            }) if innervate_run_outcome.tool_calls == 2
        ),
        "both calls are accounted for: {events:?}"
    );
}

#[tokio::test]
async fn one_outstanding_call_serialises_the_same_script() {
    let barrier = Arc::new(tokio::sync::Barrier::new(2));
    let tool = BarrierTool::new("meet", Arc::clone(&barrier)).with_wait(Duration::from_millis(200));
    let witness = tool.witness();

    let provider = FakeProvider::new().turn(vec![
        FakeProvider::ev_ready("c1", "meet", json!({ "id": "one" })),
        FakeProvider::ev_ready("c2", "meet", json!({ "id": "two" })),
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
            request_with(catalog(vec![tool]), Limits::default(), budget_with_cap(1)),
            CancellationToken::new(),
        )
        .collect::<Vec<_>>()
        .await;

    let entries = witness
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone();
    assert!(
        entries.iter().all(|entry| entry.in_flight == 1),
        "a serial cap never puts two calls in flight: {entries:?}"
    );
    assert_eq!(
        entries.len(),
        2,
        "both calls still run (a timeout is now a result, not the run's end): {events:?}"
    );
    // The first call times out waiting for its partner (a result, not the run's end); the
    // second then runs alone and succeeds.
    assert_eq!(
        refusals(&events),
        vec![("c1".to_string(), "tool_failed".to_string())],
        "the serial cap never lets the pair meet: {events:?}"
    );
}

#[tokio::test]
async fn admission_denies_a_later_call_before_any_execution() {
    let recorder: Recorder = Arc::new(std::sync::Mutex::new(vec![]));
    let provider = FakeProvider::new().turn(vec![
        FakeProvider::ev_ready("c1", "reader", json!({})),
        FakeProvider::ev_ready("c2", "writer", json!({})),
        FakeProvider::ev_ended(StopReason::ToolCall),
    ]);
    let session = memory();
    let loop_ = loop_with(
        provider,
        FakePolicy::allow().denying_tool("writer", "test denial"),
        FakeTransform::identity(),
        FakeApprovalSource::answer(ApprovalOutcome::Approved),
        session.clone(),
    );
    let events = loop_
        .run(
            request(catalog(vec![
                FakeTool::new("reader").recording(recorder.clone()),
                FakeTool::new("writer")
                    .with_effect(crate::domain::effect::Effect::write())
                    .recording(recorder.clone()),
            ])),
            CancellationToken::new(),
        )
        .collect::<Vec<_>>()
        .await;

    // Admission still decides the whole batch first; only the denied call is refused, and the
    // allowed read executes (R20 amended / D22).
    assert_eq!(
        recorder.lock().unwrap().as_slice(),
        ["reader".to_string()],
        "only the allowed call executes: {events:?}"
    );
    assert_eq!(
        refusals(&events),
        vec![("c2".to_string(), "policy_denied".to_string())],
        "the denied call is reported to the model: {events:?}"
    );

    let entries = session.entries();
    assert_eq!(
        policy_decision_count(&entries),
        2,
        "both decisions are recorded"
    );
    assert_eq!(
        tool_result_count(&entries),
        2,
        "one executed result and one refusal are committed"
    );
}

#[tokio::test]
async fn an_error_in_a_read_wave_never_reaches_a_later_write() {
    let recorder: Recorder = Arc::new(std::sync::Mutex::new(vec![]));
    let provider = FakeProvider::new().turn(vec![
        FakeProvider::ev_ready("c1", "boom", json!({})),
        FakeProvider::ev_ready("c2", "writer", json!({})),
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
                FakeTool::new("boom")
                    .failing(crate::domain::error::Error::new(ErrorCode::ToolFailed))
                    .with_effect(crate::domain::effect::Effect::read_only())
                    .recording(recorder.clone()),
                FakeTool::new("writer")
                    .with_effect(crate::domain::effect::Effect::write())
                    .recording(recorder.clone()),
            ])),
            CancellationToken::new(),
        )
        .collect::<Vec<_>>()
        .await;

    // The failed read is a result of its own; the later write still runs (R20 amended/D22).
    assert!(
        recorder.lock().unwrap().iter().any(|name| name == "writer"),
        "a failed read no longer cancels the batch: {events:?}"
    );
    assert_eq!(
        refusals(&events),
        vec![("c1".to_string(), "tool_failed".to_string())],
        "{events:?}"
    );
}

#[tokio::test]
async fn a_batch_over_the_tool_call_budget_fails_before_executing() {
    let recorder: Recorder = Arc::new(std::sync::Mutex::new(vec![]));
    let provider = FakeProvider::new().turn(vec![
        FakeProvider::ev_ready("c1", "echo", json!({ "msg": "a" })),
        FakeProvider::ev_ready("c2", "echo", json!({ "msg": "b" })),
        FakeProvider::ev_ended(StopReason::ToolCall),
    ]);
    let loop_ = loop_with(
        provider,
        FakePolicy::allow(),
        FakeTransform::identity(),
        FakeApprovalSource::answer(ApprovalOutcome::Approved),
        memory(),
    );
    let budget = Budget {
        max_tool_calls: Some(1),
        ..Budget::default()
    };
    let events = loop_
        .run(
            request_with(
                catalog(vec![FakeTool::new("echo").recording(recorder.clone())]),
                Limits::default(),
                budget,
            ),
            CancellationToken::new(),
        )
        .collect::<Vec<_>>()
        .await;

    assert!(recorder.lock().unwrap().is_empty(), "{events:?}");
    assert!(
        events.iter().any(|event| matches!(
            &event.kind,
            RunEventKind::RunFailed { error } if error.code() == ErrorCode::BudgetExceeded
        )),
        "{events:?}"
    );
    assert!(started_ids(&events).is_empty(), "{events:?}");
}

#[tokio::test]
async fn a_zero_outstanding_cap_is_a_config_error() {
    let recorder: Recorder = Arc::new(std::sync::Mutex::new(vec![]));
    let provider = FakeProvider::new().turn(vec![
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
            request_with(
                catalog(vec![FakeTool::new("echo").recording(recorder.clone())]),
                Limits::default(),
                budget_with_cap(0),
            ),
            CancellationToken::new(),
        )
        .collect::<Vec<_>>()
        .await;

    assert_eq!(events.len(), 1, "nothing is recorded before the refusal");
    match &events[0].kind {
        RunEventKind::RunFailed { error } => {
            assert_eq!(error.code(), ErrorCode::Internal);
            assert_eq!(
                error.detail().and_then(|detail| detail.get("kind")),
                Some(&json!("config"))
            );
        }
        other => panic!("expected a config refusal, got {other:?}"),
    }
    assert!(recorder.lock().unwrap().is_empty());
}

#[tokio::test]
async fn determinism_cap_one_and_cap_four_record_the_same_sequences() {
    async fn run(
        cap: u64,
        session: Arc<MemorySession>,
    ) -> (Vec<RunEvent>, Vec<crate::domain::session::SessionEntry>) {
        let provider = FakeProvider::new()
            .turn(vec![
                FakeProvider::ev_ready("c1", "echo", json!({ "msg": "a" })),
                FakeProvider::ev_ready("c2", "echo", json!({ "msg": "b" })),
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
            session.clone(),
        );
        let events = loop_
            .run(
                request_with(
                    catalog(vec![FakeTool::new("echo")]),
                    Limits::default(),
                    budget_with_cap(cap),
                ),
                CancellationToken::new(),
            )
            .collect::<Vec<_>>()
            .await;
        (events, session.entries())
    }

    let (serial_events, serial_entries) = run(1, memory()).await;
    let (parallel_events, parallel_entries) = run(4, memory()).await;

    assert_eq!(
        serial_events, parallel_events,
        "the cap changes timing, never the event sequence"
    );
    assert_eq!(
        serial_entries, parallel_entries,
        "the cap changes timing, never the session sequence"
    );
    assert_eq!(started_ids(&serial_events), vec!["c1", "c2"]);
}

#[tokio::test]
async fn a_pre_cancelled_run_emits_cancelled_once_and_executes_nothing() {
    let recorder: Recorder = Arc::new(std::sync::Mutex::new(vec![]));
    let provider = FakeProvider::new().turn(vec![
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
    let cancel = CancellationToken::new();
    cancel.cancel();
    let events = loop_
        .run(
            request(catalog(vec![
                FakeTool::new("echo").recording(recorder.clone())
            ])),
            cancel,
        )
        .collect::<Vec<_>>()
        .await;

    let cancelled = events
        .iter()
        .filter(|event| matches!(event.kind, RunEventKind::RunCancelled))
        .count();
    assert_eq!(
        cancelled, 1,
        "one cancellation event, never one per call: {events:?}"
    );
    assert!(recorder.lock().unwrap().is_empty());
}

// ---------------------------------------------------------------------------
// S5 — reasoning-only experts (D10/R31)
// ---------------------------------------------------------------------------

fn expert_profile() -> ExpertProfile {
    ExpertProfile {
        name: "review".to_string(),
        charter: "Review a patch for correctness".to_string(),
        not_for: "fetching files; use fs.read".to_string(),
        system_prompt: "You review code.".to_string(),
        selection: ModelSelection::new("demo", "demo-model"),
        max_material_bytes: 1024,
        max_output_bytes: 512,
        timeout_ms: 5_000,
    }
}

/// A catalogue holding just the configured expert, over its own provider double.
fn expert_catalog(provider: Arc<dyn Provider>) -> ToolCatalog {
    ToolCatalog::new()
        .with(Arc::new(ExpertTool::new(Arc::new(expert_profile()), provider)) as Arc<dyn Tool>)
}

fn usage(input: u64, output: u64, reasoning: u64) -> Usage {
    Usage {
        input_tokens: Some(input),
        output_tokens: Some(output),
        reasoning_tokens: Some(reasoning),
        cache_read_tokens: None,
        cache_write_tokens: None,
        details: json!({}),
    }
}

#[tokio::test]
async fn an_expert_outside_the_allow_list_is_policy_denied() {
    let parent = FakeProvider::new().turn(vec![
        FakeProvider::ev_ready("c1", "expert.review", json!({ "task": "review" })),
        FakeProvider::ev_ended(StopReason::ToolCall),
    ]);
    // If the call were executed, this turn would answer; the denial must happen first.
    let expert_provider = FakeProvider::new().turn(vec![
        FakeProvider::ev_text("should never be reached"),
        FakeProvider::ev_ended(StopReason::Completed),
    ]);
    let session = memory();
    // The real snapshot policy, not a double: `allowed_tools` gates `expert.review` by name, so
    // "registered but not allowed" stays a distinguishable `policy_denied` state (R5).
    let snapshot = PolicySnapshot {
        allowed_tools: Some(vec!["fs.read".to_string()]),
        ..PolicySnapshot::default()
    };
    let loop_ = RunLoop::new(
        Arc::new(parent),
        Arc::new(crate::facades::demo::SnapshotPolicy),
        Arc::new(FakeTransform::identity()),
        Arc::new(FakeApprovalSource::answer(ApprovalOutcome::Approved)),
        Arc::new(FakeClock::at_unix_ms(0)),
        session.clone(),
        Arc::new(crate::components::conversation::MemoryConversation::default()),
        Arc::new(FakeFs),
    );
    let events = loop_
        .run(
            RunRequest {
                policy: snapshot,
                ..request(expert_catalog(Arc::new(expert_provider)))
            },
            CancellationToken::new(),
        )
        .collect::<Vec<_>>()
        .await;

    assert_eq!(
        refusals(&events),
        vec![("c1".to_string(), "policy_denied".to_string())],
        "registered but not allowed stays a distinguishable state (R5)"
    );
    assert!(
        matches!(
            events.last().map(|event| &event.kind),
            Some(RunEventKind::RunFinished { .. })
        ),
        "the run continues after the refusal: {events:?}"
    );
    assert!(session
        .entries()
        .iter()
        .any(|entry| matches!(entry.kind, SessionEntryKind::ToolResult(_))));
}

#[tokio::test]
async fn expert_usage_rolls_up_and_meta_never_reaches_the_model() {
    let parent = FakeProvider::new()
        .turn(vec![
            FakeProvider::ev_ready(
                "c1",
                "expert.review",
                json!({ "task": "review", "material": "diff" }),
            ),
            FakeProvider::ev_ended(StopReason::ToolCall),
        ])
        .turn(vec![
            FakeProvider::ev_text("done"),
            FakeProvider::ev_ended(StopReason::Completed),
        ]);
    let expert_provider = FakeProvider::new().turn(vec![
        FakeProvider::ev_text("the expert answer"),
        ProviderEvent::UsageUpdated {
            usage: usage(5, 3, 2),
        },
        FakeProvider::ev_ended(StopReason::Completed),
    ]);
    let session = memory();
    let loop_ = RunLoop::new(
        Arc::new(parent),
        Arc::new(FakePolicy::allow()),
        Arc::new(FakeTransform::identity()),
        Arc::new(FakeApprovalSource::answer(ApprovalOutcome::Approved)),
        Arc::new(FakeClock::at_unix_ms(0)),
        session.clone(),
        Arc::new(crate::components::conversation::MemoryConversation::default()),
        Arc::new(FakeFs),
    );
    let events = loop_
        .run(
            request(expert_catalog(Arc::new(expert_provider))),
            CancellationToken::new(),
        )
        .collect::<Vec<_>>()
        .await;

    let result = events
        .iter()
        .find_map(|event| match &event.kind {
            RunEventKind::ToolFinished { result, .. } => Some(result.clone()),
            _ => None,
        })
        .expect("the expert result is committed");
    assert_eq!(result.output["answer"], "the expert answer");
    assert!(
        result.output.get("$meta").is_none(),
        "the reserved envelope is stripped before the model sees the output"
    );
    let meta = result.meta.expect("usage is lifted into meta");
    assert_eq!(meta["usage"]["input_tokens"], 5);

    let outcome = match events.last().map(|event| &event.kind) {
        Some(RunEventKind::RunFinished { outcome }) => outcome,
        other => panic!("expected a finished run, got {other:?}"),
    };
    assert_eq!(
        outcome.usage.input_tokens,
        Some(5),
        "the parent's report includes delegated spend (R25)"
    );
    assert_eq!(outcome.usage.output_tokens, Some(3));
    assert_eq!(outcome.usage.reasoning_tokens, Some(2));

    let recorded = session
        .entries()
        .into_iter()
        .find_map(|entry| match entry.kind {
            SessionEntryKind::ToolResult(result) => Some(result),
            _ => None,
        })
        .expect("the result is in the audit log");
    assert!(
        recorded.meta.is_some(),
        "the envelope is logged beside the output"
    );
}

#[tokio::test]
async fn an_expert_cancelled_mid_answer_cancels_the_run() {
    let parent = FakeProvider::new().turn(vec![
        FakeProvider::ev_ready("c1", "expert.review", json!({ "task": "review" })),
        FakeProvider::ev_ended(StopReason::ToolCall),
    ]);
    let expert_provider = FakeProvider::new().turn(vec![
        FakeProvider::ev_text("partial"),
        FakeProvider::ev_ended(StopReason::Cancelled),
    ]);
    let loop_ = RunLoop::new(
        Arc::new(parent),
        Arc::new(FakePolicy::allow()),
        Arc::new(FakeTransform::identity()),
        Arc::new(FakeApprovalSource::answer(ApprovalOutcome::Approved)),
        Arc::new(FakeClock::at_unix_ms(0)),
        memory(),
        Arc::new(crate::components::conversation::MemoryConversation::default()),
        Arc::new(FakeFs),
    );
    let events = loop_
        .run(
            request(expert_catalog(Arc::new(expert_provider))),
            CancellationToken::new(),
        )
        .collect::<Vec<_>>()
        .await;

    assert!(
        matches!(
            events.last().map(|event| &event.kind),
            Some(RunEventKind::RunCancelled)
        ),
        "a cancelled expert call cancels the run, never `tool_failed`: {events:?}"
    );
    assert!(
        !events
            .iter()
            .any(|event| matches!(event.kind, RunEventKind::ToolFinished { .. })),
        "a cancelled answer is never a committed result"
    );
}

// ---------------------------------------------------------------------------
// S14/D29 — per-run model/provider/effort selection in the run loop
// ---------------------------------------------------------------------------

/// A provider that records the `ModelRequest.selection` of every turn it is handed.
struct RecordingProvider {
    seen: std::sync::Mutex<Vec<Option<ModelSelection>>>,
    identity: crate::contracts::provider::ProviderIdentity,
}

impl RecordingProvider {
    fn new(provider: &str, model: &str) -> Self {
        Self {
            seen: std::sync::Mutex::new(Vec::new()),
            identity: crate::contracts::provider::ProviderIdentity {
                provider: provider.to_string(),
                model: model.to_string(),
            },
        }
    }
}

impl Provider for RecordingProvider {
    fn stream<'a>(
        &'a self,
        request: &'a crate::domain::request::ModelRequest,
        _cancel: CancellationToken,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<ProviderStream, Error>> + Send + 'a>,
    > {
        Box::pin(async move {
            self.seen
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .push(request.selection.clone());
            let events = vec![FakeProvider::ev_ended(StopReason::Completed)];
            Ok(Box::pin(futures_util::stream::iter(events)) as ProviderStream)
        })
    }

    fn provider_identity(&self) -> crate::contracts::provider::ProviderIdentity {
        self.identity.clone()
    }
}

#[tokio::test]
async fn a_per_run_override_is_recorded_and_sent_while_absent_keeps_selection_none() {
    use crate::domain::effort::Effort;

    // No override: ProviderSelected records the boot identity, no effort, and the turn gets
    // `selection: None` exactly as before D29.
    let session = memory();
    let provider = RecordingProvider::new("fake", "fake-model");
    let loop_ = RunLoop::new(
        Arc::new(provider),
        Arc::new(FakePolicy::allow()),
        Arc::new(FakeTransform::identity()),
        Arc::new(FakeApprovalSource::answer(ApprovalOutcome::Approved)),
        Arc::new(FakeClock::at_unix_ms(0)),
        session.clone(),
        Arc::new(crate::components::conversation::MemoryConversation::default()),
        Arc::new(FakeFs),
    );
    let _ = loop_
        .run(request(ToolCatalog::new()), CancellationToken::new())
        .collect::<Vec<_>>()
        .await;
    let recorded = session
        .entries()
        .into_iter()
        .find_map(|entry| match entry.kind {
            SessionEntryKind::ProviderSelected(selection) => Some(selection),
            _ => None,
        })
        .expect("provider_selected recorded");
    assert_eq!(recorded.provider, "fake");
    assert_eq!(recorded.model, "fake-model");
    assert_eq!(recorded.effort, None);

    // Override present: the effective selection is recorded and passed on each turn.
    let session = memory();
    let provider = Arc::new(RecordingProvider::new("fake", "fake-model"));
    let loop_ = RunLoop::new(
        Arc::clone(&provider) as Arc<dyn Provider>,
        Arc::new(FakePolicy::allow()),
        Arc::new(FakeTransform::identity()),
        Arc::new(FakeApprovalSource::answer(ApprovalOutcome::Approved)),
        Arc::new(FakeClock::at_unix_ms(0)),
        session.clone(),
        Arc::new(crate::components::conversation::MemoryConversation::default()),
        Arc::new(FakeFs),
    );
    let mut overridden = request(ToolCatalog::new());
    overridden.provider = Some("fake".to_string());
    overridden.model = Some("effective-model".to_string());
    overridden.effort = Some(Effort::High);
    let _ = loop_
        .run(overridden, CancellationToken::new())
        .collect::<Vec<_>>()
        .await;

    let recorded = session
        .entries()
        .into_iter()
        .find_map(|entry| match entry.kind {
            SessionEntryKind::ProviderSelected(selection) => Some(selection),
            _ => None,
        })
        .expect("provider_selected recorded");
    assert_eq!(recorded.provider, "fake");
    assert_eq!(recorded.model, "effective-model");
    assert_eq!(recorded.effort, Some(Effort::High));

    let seen = provider.seen.lock().unwrap().clone();
    assert_eq!(seen.len(), 1);
    let selection = seen[0].as_ref().expect("override sent on the turn");
    assert_eq!(selection.provider, "fake");
    assert_eq!(selection.model, "effective-model");
    assert_eq!(selection.effort, Some(Effort::High));
}

#[tokio::test]
async fn usage_is_priced_against_the_effective_overridden_model() {
    use crate::domain::pricing::{PriceRates, PricingTable};

    // The boot model is free; the overridden model costs 30 x 1 + 5 x 2 = 40 micros, the cap.
    // Pricing the boot model would cost 0 and let the run finish.
    let mut pricing = PricingTable::default();
    pricing.insert(
        "fake",
        "fake-model",
        PriceRates {
            input: 0,
            output: 0,
            ..PriceRates::default()
        },
    );
    pricing.insert(
        "fake",
        "alt-model",
        PriceRates {
            input: 1_000_000,
            output: 2_000_000,
            ..PriceRates::default()
        },
    );
    let provider = FakeProvider::new()
        .turn(vec![
            ProviderEvent::UsageUpdated {
                usage: usage(30, 5, 0),
            },
            FakeProvider::ev_ready("c1", "echo", json!({})),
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
    let mut overridden = request(catalog(vec![FakeTool::new("echo")]));
    overridden.model = Some("alt-model".to_string());
    overridden.limits = Limits {
        max_cost_micros: Some(40),
        ..Limits::default()
    };
    overridden.pricing = pricing;
    let events = loop_
        .run(overridden, CancellationToken::new())
        .collect::<Vec<_>>()
        .await;

    let error = events
        .iter()
        .find_map(|event| match &event.kind {
            RunEventKind::RunFailed { error } => Some(error),
            _ => None,
        })
        .expect("the effective model's cost crosses the cap");
    assert_eq!(error.code(), ErrorCode::BudgetExceeded);
    assert_eq!(error.detail().unwrap()["cap"], "max_cost_micros");
    assert_eq!(error.detail().unwrap()["limit"], 40);
    assert_eq!(
        error.detail().unwrap()["used"],
        40,
        "cost computed at the effective model's rates"
    );
}

// ---------------------------------------------------------------------------
// S15/D30 — long conversations: engine-owned session transcript
// ---------------------------------------------------------------------------

use crate::components::conversation::MemoryConversation;
use crate::contracts::conversation::ConversationStore;
use crate::domain::message::Message;
use crate::domain::session_id::SESSION_ID_RULES;

/// A provider that records the full `ModelRequest.messages` and selection of every turn it is
/// handed, and plays back scripted provider event sequences.
struct TranscriptProvider {
    turns: std::sync::Mutex<std::collections::VecDeque<Vec<ProviderEvent>>>,
    seen: std::sync::Mutex<Vec<(Vec<Message>, Option<crate::domain::request::ModelSelection>)>>,
    identity: crate::contracts::provider::ProviderIdentity,
}

impl TranscriptProvider {
    fn new(turns: Vec<Vec<ProviderEvent>>) -> Self {
        Self {
            turns: std::sync::Mutex::new(turns.into()),
            seen: std::sync::Mutex::new(Vec::new()),
            identity: crate::contracts::provider::ProviderIdentity {
                provider: "fake".to_string(),
                model: "fake-model".to_string(),
            },
        }
    }
}

impl Provider for TranscriptProvider {
    fn stream<'a>(
        &'a self,
        request: &'a crate::domain::request::ModelRequest,
        _cancel: CancellationToken,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<ProviderStream, Error>> + Send + 'a>,
    > {
        Box::pin(async move {
            self.seen
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .push((request.messages.clone(), request.selection.clone()));
            let events = self
                .turns
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .pop_front()
                .unwrap_or_else(|| vec![FakeProvider::ev_ended(StopReason::Completed)]);
            Ok(Box::pin(futures_util::stream::iter(events)) as ProviderStream)
        })
    }

    fn provider_identity(&self) -> crate::contracts::provider::ProviderIdentity {
        self.identity.clone()
    }
}

fn loop_with_conversations(
    provider: Arc<dyn Provider>,
    conversations: Arc<dyn ConversationStore>,
) -> RunLoop {
    RunLoop::new(
        provider,
        Arc::new(FakePolicy::allow()),
        Arc::new(FakeTransform::identity()),
        Arc::new(FakeApprovalSource::answer(ApprovalOutcome::Approved)),
        Arc::new(FakeClock::at_unix_ms(0)),
        memory(),
        conversations,
        Arc::new(FakeFs),
    )
}

fn session_request(messages: Vec<Message>, session_id: &str) -> RunRequest {
    let mut req = request(ToolCatalog::new());
    req.messages = messages;
    req.session_id = Some(session_id.to_string());
    req
}

#[tokio::test]
async fn a_second_run_on_a_session_receives_the_stored_history() {
    let conversations = Arc::new(MemoryConversation::default());
    let provider = Arc::new(TranscriptProvider::new(vec![
        vec![
            FakeProvider::ev_text("first"),
            FakeProvider::ev_ended(StopReason::Completed),
        ],
        vec![
            FakeProvider::ev_text("second"),
            FakeProvider::ev_ended(StopReason::Completed),
        ],
    ]));
    let loop_ = loop_with_conversations(
        Arc::clone(&provider) as Arc<dyn Provider>,
        Arc::clone(&conversations) as Arc<dyn ConversationStore>,
    );

    let events1 = loop_
        .run(
            session_request(vec![Message::user("TEXT first")], "alpha"),
            CancellationToken::new(),
        )
        .collect::<Vec<_>>()
        .await;
    assert!(matches!(
        events1.last().map(|event| &event.kind),
        Some(RunEventKind::RunFinished { .. })
    ));
    assert_eq!(
        conversations.load("alpha").expect("stored transcript"),
        vec![
            Message::user("TEXT first"),
            Message::assistant_text("first"),
        ]
    );

    let events2 = loop_
        .run(
            session_request(vec![Message::user("TEXT second")], "alpha"),
            CancellationToken::new(),
        )
        .collect::<Vec<_>>()
        .await;
    assert!(matches!(
        events2.last().map(|event| &event.kind),
        Some(RunEventKind::RunFinished { .. })
    ));

    let seen = provider.seen.lock().unwrap().clone();
    assert_eq!(seen.len(), 2, "one provider turn per run");
    assert_eq!(
        seen[1].0,
        vec![
            Message::user("TEXT first"),
            Message::assistant_text("first"),
            Message::user("TEXT second"),
        ],
        "the second run's first ModelRequest carries the stored history plus its new input"
    );
    assert_eq!(
        conversations.load("alpha").expect("updated transcript"),
        vec![
            Message::user("TEXT first"),
            Message::assistant_text("first"),
            Message::user("TEXT second"),
            Message::assistant_text("second"),
        ]
    );
}

#[tokio::test]
async fn failed_and_cancelled_runs_never_save_the_session_transcript() {
    let seed = vec![Message::user("seed"), Message::assistant_text("kept")];
    let conversations = Arc::new(MemoryConversation::default());
    conversations.save("beta", &seed).expect("seed transcript");

    // A mid-stream provider failure: text was streamed, but the run failed, so nothing is saved.
    let failing = FakeProvider::new().turn(vec![
        FakeProvider::ev_text("partial"),
        ProviderEvent::RunEnded {
            stop_reason: StopReason::Other(
                crate::domain::event::PROVIDER_ERROR_STOP_REASON.to_string(),
            ),
            provider_details: json!({ "code": "tool_failed" }),
        },
    ]);
    let loop_ = loop_with_conversations(
        Arc::new(failing),
        Arc::clone(&conversations) as Arc<dyn ConversationStore>,
    );
    let events = loop_
        .run(
            session_request(vec![Message::user("failed")], "beta"),
            CancellationToken::new(),
        )
        .collect::<Vec<_>>()
        .await;
    assert!(matches!(
        events.last().map(|event| &event.kind),
        Some(RunEventKind::RunFailed { .. })
    ));
    assert_eq!(
        conversations.load("beta").expect("unchanged transcript"),
        seed
    );

    // A cancelled turn: same rule.
    let cancelled = FakeProvider::new().turn(vec![
        FakeProvider::ev_text("partial"),
        FakeProvider::ev_ended(StopReason::Cancelled),
    ]);
    let loop_ = loop_with_conversations(
        Arc::new(cancelled),
        Arc::clone(&conversations) as Arc<dyn ConversationStore>,
    );
    let events = loop_
        .run(
            session_request(vec![Message::user("cancelled")], "beta"),
            CancellationToken::new(),
        )
        .collect::<Vec<_>>()
        .await;
    assert!(matches!(
        events.last().map(|event| &event.kind),
        Some(RunEventKind::RunCancelled)
    ));
    assert_eq!(
        conversations.load("beta").expect("unchanged transcript"),
        seed
    );
}

#[tokio::test]
async fn switching_selection_between_runs_keeps_the_transcript_model_neutral() {
    use crate::domain::effort::Effort;

    let conversations = Arc::new(MemoryConversation::default());
    let provider = Arc::new(TranscriptProvider::new(vec![
        vec![FakeProvider::ev_ended(StopReason::Completed)],
        vec![FakeProvider::ev_ended(StopReason::Completed)],
    ]));
    let loop_ = loop_with_conversations(
        Arc::clone(&provider) as Arc<dyn Provider>,
        Arc::clone(&conversations) as Arc<dyn ConversationStore>,
    );

    let mut first = session_request(vec![Message::user("one")], "gamma");
    first.provider = Some("fake".to_string());
    first.model = Some("demo-alt".to_string());
    first.effort = Some(Effort::High);
    let _ = loop_
        .run(first, CancellationToken::new())
        .collect::<Vec<_>>()
        .await;

    let second = session_request(vec![Message::user("two")], "gamma");
    let _ = loop_
        .run(second, CancellationToken::new())
        .collect::<Vec<_>>()
        .await;

    let seen = provider.seen.lock().unwrap().clone();
    assert_eq!(seen.len(), 2);
    let first_selection = seen[0].1.as_ref().expect("override on the first run");
    assert_eq!(first_selection.model, "demo-alt");
    assert_eq!(first_selection.effort, Some(Effort::High));
    assert!(
        seen[1].1.is_none(),
        "the next run carries no override: selection is per run, not part of the transcript"
    );
    assert_eq!(
        seen[1].0,
        vec![Message::user("one"), Message::user("two")],
        "the transcript is only messages; switching models preserves continuity"
    );
    let stored = conversations.load("gamma").expect("stored transcript");
    assert_eq!(stored, vec![Message::user("one"), Message::user("two")]);
}

#[tokio::test]
async fn invalid_session_ids_and_unreadable_transcripts_fail_closed() {
    let provider = Arc::new(TranscriptProvider::new(vec![]));
    let loop_ = loop_with_conversations(
        Arc::clone(&provider) as Arc<dyn Provider>,
        Arc::new(MemoryConversation::default()) as Arc<dyn ConversationStore>,
    );

    let events = loop_
        .run(
            session_request(vec![Message::user("x")], "../escape"),
            CancellationToken::new(),
        )
        .collect::<Vec<_>>()
        .await;
    let error = events
        .iter()
        .find_map(|event| match &event.kind {
            RunEventKind::RunFailed { error } => Some(error),
            _ => None,
        })
        .expect("invalid id fails the run");
    assert_eq!(error.code(), ErrorCode::Internal);
    assert_eq!(error.detail().unwrap()["kind"], "session_invalid_id");
    assert!(provider.seen.lock().unwrap().is_empty());

    // An unreadable transcript fails the run before any provider call or audit input.
    struct UnreadableConversation;
    impl ConversationStore for UnreadableConversation {
        fn load(&self, _session_id: &str) -> Result<Vec<Message>, Error> {
            Err(Error::with_detail(
                ErrorCode::Internal,
                json!({ "kind": "conversation_corrupt" }),
            ))
        }
        fn save(&self, _session_id: &str, _messages: &[Message]) -> Result<(), Error> {
            Ok(())
        }
    }
    let loop_ = loop_with_conversations(
        Arc::clone(&provider) as Arc<dyn Provider>,
        Arc::new(UnreadableConversation) as Arc<dyn ConversationStore>,
    );
    let events = loop_
        .run(
            session_request(vec![Message::user("x")], "alpha"),
            CancellationToken::new(),
        )
        .collect::<Vec<_>>()
        .await;
    let error = events
        .iter()
        .find_map(|event| match &event.kind {
            RunEventKind::RunFailed { error } => Some(error),
            _ => None,
        })
        .expect("unreadable transcript fails the run");
    assert_eq!(error.code(), ErrorCode::Internal);
    assert_eq!(error.detail().unwrap()["kind"], "conversation_unreadable");
    assert!(provider.seen.lock().unwrap().is_empty());
    // Keep the rule text referenced so a change to the client-facing message is caught here too.
    assert!(SESSION_ID_RULES.contains("[A-Za-z0-9._-]"));
}

#[tokio::test]
async fn a_save_failure_fails_the_run_closed() {
    struct FailingSaveConversation;
    impl ConversationStore for FailingSaveConversation {
        fn load(&self, _session_id: &str) -> Result<Vec<Message>, Error> {
            Ok(Vec::new())
        }
        fn save(&self, _session_id: &str, _messages: &[Message]) -> Result<(), Error> {
            Err(Error::internal("disk full"))
        }
    }
    let provider = FakeProvider::new().turn(vec![
        FakeProvider::ev_text("answer"),
        FakeProvider::ev_ended(StopReason::Completed),
    ]);
    let loop_ = loop_with_conversations(
        Arc::new(provider),
        Arc::new(FailingSaveConversation) as Arc<dyn ConversationStore>,
    );
    let events = loop_
        .run(
            session_request(vec![Message::user("x")], "alpha"),
            CancellationToken::new(),
        )
        .collect::<Vec<_>>()
        .await;
    let last = events.last().map(|event| &event.kind);
    assert!(
        !events
            .iter()
            .any(|event| matches!(event.kind, RunEventKind::RunFinished { .. })),
        "a save failure never emits RunFinished: {events:?}"
    );
    match last {
        Some(RunEventKind::RunFailed { error }) => {
            assert_eq!(error.code(), ErrorCode::Internal);
            assert_eq!(error.detail().unwrap()["kind"], "conversation_save_failed");
        }
        other => panic!("expected conversation_save_failed, got {other:?}"),
    }
}

// ---------------------------------------------------------------------------
// S18a — context window guard, policy audit, per-turn usage, system prompt (D38/D39/D40)
// ---------------------------------------------------------------------------

fn context_loop(
    provider: Arc<dyn Provider>,
    session: Arc<MemorySession>,
    conversations: Arc<dyn ConversationStore>,
) -> RunLoop {
    RunLoop::new(
        provider,
        Arc::new(FakePolicy::allow()),
        Arc::new(FakeTransform::identity()),
        Arc::new(FakeApprovalSource::answer(ApprovalOutcome::Approved)),
        Arc::new(FakeClock::at_unix_ms(0)),
        session,
        conversations,
        Arc::new(FakeFs),
    )
}

fn failed_code(events: &[RunEvent]) -> Option<ErrorCode> {
    events.iter().find_map(|event| match &event.kind {
        RunEventKind::RunFailed { error } => Some(error.code()),
        _ => None,
    })
}

#[tokio::test]
async fn an_over_window_request_fails_typed_before_any_provider_request() {
    let provider = Arc::new(TranscriptProvider::new(vec![vec![
        FakeProvider::ev_text("never"),
        FakeProvider::ev_ended(StopReason::Completed),
    ]]));
    let session = memory();
    let loop_ = context_loop(
        Arc::clone(&provider) as Arc<dyn Provider>,
        Arc::clone(&session),
        Arc::new(crate::components::conversation::MemoryConversation::default()),
    );
    let mut req = request(ToolCatalog::new());
    req.messages = vec![Message::user(
        "a long prompt that cannot fit a one-token window",
    )];
    req.context_windows.insert("fake", "fake-model", 1);
    let events = loop_
        .run(req, CancellationToken::new())
        .collect::<Vec<_>>()
        .await;

    assert_eq!(
        failed_code(&events),
        Some(ErrorCode::ContextWindowExceeded),
        "over-window is a typed failure: {events:?}"
    );
    assert!(
        provider.seen.lock().unwrap().is_empty(),
        "the loop must fail before dispatching any provider request"
    );
    let entries = session.entries();
    let policy_entry = entries
        .iter()
        .find_map(|entry| match &entry.kind {
            SessionEntryKind::ContextPolicy {
                policy,
                window_tokens,
                estimated_tokens_in,
                estimated_tokens_out,
                ..
            } => Some((
                policy.clone(),
                *window_tokens,
                *estimated_tokens_in,
                *estimated_tokens_out,
            )),
            _ => None,
        })
        .expect("the policy application is audited");
    assert_eq!(policy_entry.0, "prune");
    assert_eq!(policy_entry.1, Some(1));
    assert!(policy_entry.2 > 1);
    assert!(policy_entry.3 > 1);
}

#[tokio::test]
async fn the_prune_policy_shrinks_an_over_window_request_and_audits_the_reduction() {
    let big = "x".repeat(4000);
    let provider = Arc::new(TranscriptProvider::new(vec![
        vec![
            FakeProvider::ev_ready("c1", "echo", json!({ "msg": "one" })),
            FakeProvider::ev_ended(StopReason::ToolCall),
        ],
        vec![
            FakeProvider::ev_ready("c2", "echo", json!({ "msg": "two" })),
            FakeProvider::ev_ended(StopReason::ToolCall),
        ],
        vec![
            FakeProvider::ev_text("done"),
            FakeProvider::ev_ended(StopReason::Completed),
        ],
    ]));
    let session = memory();
    let loop_ = context_loop(
        Arc::clone(&provider) as Arc<dyn Provider>,
        Arc::clone(&session),
        Arc::new(crate::components::conversation::MemoryConversation::default()),
    );
    let mut req = request(catalog(vec![
        FakeTool::new("echo").returning(json!({ "payload": big }))
    ]));
    req.messages = vec![Message::user("task")];
    // Enough for the prompt and one big tool result, not for two.
    req.context_windows.insert("fake", "fake-model", 1200);
    let events = loop_
        .run(req, CancellationToken::new())
        .collect::<Vec<_>>()
        .await;
    assert!(
        matches!(
            events.last().map(|event| &event.kind),
            Some(RunEventKind::RunFinished { .. })
        ),
        "the pruned request fits the window: {events:?}"
    );
    let entries = session.entries();
    assert!(
        entries.iter().any(|entry| matches!(
            &entry.kind,
            SessionEntryKind::ContextPolicy {
                policy,
                window_tokens: Some(1200),
                removed_tool_results,
                ..
            } if policy == "prune" && *removed_tool_results >= 1
        )),
        "the prune application is audited: {entries:?}"
    );
    let seen = provider.seen.lock().unwrap();
    let last = seen.last().expect("final turn").0.clone();
    assert!(
        last.iter().any(|message| matches!(
            &message.content,
            crate::domain::message::MessageContent::ToolResult(result)
                if result.output == json!({ "pruned": true })
        )),
        "the dispatched request carries a pruned placeholder"
    );
    drop(seen);
}

#[tokio::test]
async fn each_provider_turn_records_turn_usage_with_a_price_estimate() {
    let provider = Arc::new(TranscriptProvider::new(vec![vec![
        FakeProvider::ev_text("answer"),
        ProviderEvent::UsageUpdated {
            usage: Usage {
                input_tokens: Some(21),
                output_tokens: Some(8),
                reasoning_tokens: Some(2),
                cache_read_tokens: Some(7),
                cache_write_tokens: None,
                details: json!({}),
            },
        },
        FakeProvider::ev_ended(StopReason::Completed),
    ]]));
    let session = memory();
    let loop_ = context_loop(
        provider as Arc<dyn Provider>,
        Arc::clone(&session),
        Arc::new(crate::components::conversation::MemoryConversation::default()),
    );
    let mut req = request(ToolCatalog::new());
    req.messages = vec![Message::user("hi")];
    req.pricing.insert(
        "fake",
        "fake-model",
        crate::domain::pricing::PriceRates {
            input: 1_000_000,
            output: 2_000_000,
            cache_read: 1_000_000,
            cache_write: 0,
        },
    );
    let _events = loop_
        .run(req, CancellationToken::new())
        .collect::<Vec<_>>()
        .await;
    let entries = session.entries();
    let recorded = entries
        .iter()
        .find_map(|entry| match &entry.kind {
            SessionEntryKind::TurnUsage {
                turn,
                provider,
                model,
                usage,
                cost_micros,
            } => Some((
                *turn,
                provider.clone(),
                model.clone(),
                usage.clone(),
                *cost_micros,
            )),
            _ => None,
        })
        .expect("a turn usage entry");
    assert_eq!(recorded.0, 1);
    assert_eq!(recorded.1, "fake");
    assert_eq!(recorded.2, "fake-model");
    assert_eq!(recorded.3.input_tokens, Some(21));
    assert_eq!(recorded.3.output_tokens, Some(8));
    assert_eq!(recorded.3.reasoning_tokens, Some(2));
    assert_eq!(recorded.3.cache_read_tokens, Some(7));
    assert_eq!(recorded.3.cache_write_tokens, None);
    // 21*1 + 8*2 + 7*1 + 2 (reasoning counted as output? no — reasoning is not priced
    // separately) => 21 + 16 + 7 = 44 micro-units.
    assert_eq!(recorded.4, Some(44));
}

#[tokio::test]
async fn a_resent_system_message_is_single_and_never_stored_in_the_transcript() {
    let conversations = Arc::new(crate::components::conversation::MemoryConversation::default());
    // A legacy transcript already containing a System message is normalised on the next write.
    conversations
        .save(
            "alpha",
            &[
                Message::system("legacy prompt"),
                Message::user("old"),
                Message::assistant_text("old answer"),
            ],
        )
        .expect("seed legacy transcript");
    let provider = Arc::new(TranscriptProvider::new(vec![
        vec![
            FakeProvider::ev_text("first"),
            FakeProvider::ev_ended(StopReason::Completed),
        ],
        vec![
            FakeProvider::ev_text("second"),
            FakeProvider::ev_ended(StopReason::Completed),
        ],
    ]));
    let session = memory();
    let loop_ = context_loop(
        Arc::clone(&provider) as Arc<dyn Provider>,
        session,
        Arc::clone(&conversations) as Arc<dyn ConversationStore>,
    );

    let mut first = session_request(vec![Message::user("one")], "alpha");
    first.system_prompt = Some("be terse".to_string());
    let events1 = loop_
        .run(first, CancellationToken::new())
        .collect::<Vec<_>>()
        .await;
    assert!(matches!(
        events1.last().map(|event| &event.kind),
        Some(RunEventKind::RunFinished { .. })
    ));

    // A second run resends the system prompt in request.messages instead of the field.
    let second = session_request(
        vec![Message::system("be terse"), Message::user("two")],
        "alpha",
    );
    let events2 = loop_
        .run(second, CancellationToken::new())
        .collect::<Vec<_>>()
        .await;
    assert!(matches!(
        events2.last().map(|event| &event.kind),
        Some(RunEventKind::RunFinished { .. })
    ));

    let seen = provider.seen.lock().unwrap().clone();
    assert_eq!(seen.len(), 2);
    for (index, (messages, _)) in seen.iter().enumerate() {
        let systems: Vec<&Message> = messages
            .iter()
            .filter(|message| message.role == crate::domain::message::Role::System)
            .collect();
        assert_eq!(
            systems.len(),
            1,
            "run {} carries exactly one system message: {messages:?}",
            index + 1
        );
        assert_eq!(systems[0], &Message::system("be terse"));
        assert_eq!(
            messages[0],
            Message::system("be terse"),
            "system is at the front"
        );
    }
    // Stable prefix: run 2's messages begin with run 1's conversation messages.
    let first_msgs: Vec<Message> = seen[0]
        .0
        .iter()
        .filter(|message| message.role != crate::domain::message::Role::System)
        .cloned()
        .collect();
    let second_msgs: Vec<Message> = seen[1]
        .0
        .iter()
        .filter(|message| message.role != crate::domain::message::Role::System)
        .cloned()
        .collect();
    assert_eq!(&second_msgs[..first_msgs.len()], first_msgs.as_slice());

    let stored = conversations.load("alpha").expect("stored transcript");
    assert!(
        stored
            .iter()
            .all(|message| message.role != crate::domain::message::Role::System),
        "the stored transcript never contains system messages: {stored:?}"
    );
    let mut expected = second_msgs;
    expected.push(Message::assistant_text("second"));
    assert_eq!(stored, expected);
}
