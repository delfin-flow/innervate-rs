//! Test doubles for the conformance suite.
//!
//! These are **not** shipped capabilities: nothing here is registered in `boot`, and the
//! module is visible (not hidden) precisely so note 03's socket suite can reuse the same
//! seam. Every tool/policy/provider here is a double, never a shipped implementation.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use futures_util::stream;
use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;

use crate::contracts::approval::ApprovalSource;
use crate::contracts::clock::Clock;
use crate::contracts::confinement::Confinement;
use crate::contracts::policy::Policy;
use crate::contracts::provider::{Provider, ProviderEvent, ProviderIdentity, ProviderStream};
use crate::contracts::tool::Tool;
use crate::contracts::transform::Transform;
use crate::domain::approval::{ApprovalOutcome, ApprovalRequest};
use crate::domain::confinement::{ConfinementRules, ConfinementStatus};
use crate::domain::effect::Effect;
use crate::domain::error::{Error, ErrorCode};
use crate::domain::event::StopReason;
use crate::domain::policy::{PolicyDecision, PolicySnapshot, ResourceLimits};
use crate::domain::request::ModelRequest;
use crate::domain::tool::{ToolArguments, ToolCall, ToolId};

/// A shared, thread-safe list of executed tool names (for order/denial assertions).
pub type Recorder = Arc<Mutex<Vec<String>>>;

// ---------------------------------------------------------------------------
// FakeProvider — scripted turns of neutral provider events.
// ---------------------------------------------------------------------------

/// A scripted provider: each call to `stream` pops the next turn script.
pub struct FakeProvider {
    turns: Mutex<VecDeque<Vec<ProviderEvent>>>,
    identity: ProviderIdentity,
}

impl FakeProvider {
    pub fn new() -> Self {
        Self {
            turns: Mutex::new(VecDeque::new()),
            identity: ProviderIdentity {
                provider: "fake".to_string(),
                model: "fake-model".to_string(),
            },
        }
    }

    /// Queue one turn (a full provider event sequence ending in `RunEnded`).
    pub fn turn(self, events: Vec<ProviderEvent>) -> Self {
        self.turns
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push_back(events);
        self
    }

    // Event builders.
    pub fn ev_text(text: &str) -> ProviderEvent {
        ProviderEvent::TextDelta {
            text: text.to_string(),
        }
    }

    pub fn ev_started(id: &str, name: &str) -> ProviderEvent {
        ProviderEvent::ToolCallStarted {
            call_id: ToolId::new(id),
            tool_name: name.to_string(),
        }
    }

    pub fn ev_ready(id: &str, name: &str, arguments: Value) -> ProviderEvent {
        ProviderEvent::ToolCallReady {
            call_id: ToolId::new(id),
            tool_name: name.to_string(),
            arguments,
        }
    }

    pub fn ev_ended(reason: StopReason) -> ProviderEvent {
        ProviderEvent::RunEnded {
            stop_reason: reason,
            provider_details: json!({}),
        }
    }
}

impl Default for FakeProvider {
    fn default() -> Self {
        Self::new()
    }
}

impl Provider for FakeProvider {
    fn stream<'a>(
        &'a self,
        _request: &'a ModelRequest,
        _cancel: CancellationToken,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<ProviderStream, Error>> + Send + 'a>,
    > {
        Box::pin(async move {
            let turn = self
                .turns
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .pop_front()
                .unwrap_or_else(|| vec![FakeProvider::ev_ended(StopReason::Completed)]);
            Ok(Box::pin(stream::iter(turn)) as ProviderStream)
        })
    }

    fn provider_identity(&self) -> ProviderIdentity {
        self.identity.clone()
    }
}

// ---------------------------------------------------------------------------
// FakeTool — return / fail / slow, with an optional execution recorder.
// ---------------------------------------------------------------------------

pub enum FakeToolBehavior {
    Return { output: Value },
    Fail { error: Error },
    Slow { output: Value, delay: Duration },
}

pub struct FakeTool {
    id: ToolId,
    name: String,
    description: String,
    effect: Effect,
    input_schema: Value,
    behavior: FakeToolBehavior,
    recorder: Option<Recorder>,
}

impl FakeTool {
    pub fn new(name: &str) -> Self {
        Self {
            id: ToolId::new(format!("fake.{name}")),
            name: name.to_string(),
            description: format!("fake tool {name} (test double)"),
            effect: Effect::read_only(),
            input_schema: json!({ "type": "object" }),
            behavior: FakeToolBehavior::Return {
                output: json!({ "ok": true }),
            },
            recorder: None,
        }
    }

    pub fn returning(mut self, output: Value) -> Self {
        self.behavior = FakeToolBehavior::Return { output };
        self
    }

    pub fn failing(mut self, error: Error) -> Self {
        self.behavior = FakeToolBehavior::Fail { error };
        self
    }

    pub fn slow(mut self, output: Value, delay: Duration) -> Self {
        self.behavior = FakeToolBehavior::Slow { output, delay };
        self
    }

    pub fn recording(mut self, recorder: Recorder) -> Self {
        self.recorder = Some(recorder);
        self
    }

    /// Override the declared effect (R11), so a suite can pair a read with the barrier call the
    /// planner must serialise.
    pub fn with_effect(mut self, effect: Effect) -> Self {
        self.effect = effect;
        self
    }
}

impl Tool for FakeTool {
    fn id(&self) -> &ToolId {
        &self.id
    }

    fn name(&self) -> &str {
        &self.name
    }

    fn description(&self) -> &str {
        &self.description
    }

    fn effect(&self) -> Effect {
        self.effect
    }

    fn input_schema(&self) -> Value {
        self.input_schema.clone()
    }

    fn execute<'a>(
        &'a self,
        _arguments: &'a ToolArguments,
        _limits: &'a ResourceLimits,
        cancel: CancellationToken,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Value, Error>> + Send + 'a>>
    {
        Box::pin(async move {
            if let Some(recorder) = &self.recorder {
                recorder
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .push(self.name.clone());
            }
            match &self.behavior {
                FakeToolBehavior::Return { output } => Ok(output.clone()),
                FakeToolBehavior::Fail { error } => Err(error.clone()),
                FakeToolBehavior::Slow { output, delay } => {
                    tokio::select! {
                        _ = tokio::time::sleep(*delay) => Ok(output.clone()),
                        _ = cancel.cancelled() => Err(Error::new(ErrorCode::Cancelled)),
                    }
                }
            }
        })
    }
}

// ---------------------------------------------------------------------------
// BarrierTool — a concurrency witness with no timing assertions.
// ---------------------------------------------------------------------------

/// One witnessed entry: which call entered, and how many calls were inside at that instant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WitnessEntry {
    pub call_id: String,
    pub in_flight: usize,
}

/// A test-only tool that proves overlap by *observation*: it records how many calls are inside
/// it when it enters, then waits on a shared barrier. Two calls release each other; a call that
/// never gets a partner times out (bounded, so a serial run fails instead of hanging). It never
/// asserts on elapsed time.
pub struct BarrierTool {
    id: ToolId,
    name: String,
    barrier: Arc<tokio::sync::Barrier>,
    wait: Duration,
    witness: Arc<Mutex<Vec<WitnessEntry>>>,
    in_flight: Arc<std::sync::atomic::AtomicUsize>,
    max_in_flight: Arc<std::sync::atomic::AtomicUsize>,
}

impl BarrierTool {
    pub fn new(name: &str, barrier: Arc<tokio::sync::Barrier>) -> Self {
        Self {
            id: ToolId::new(format!("fake.{name}")),
            name: name.to_string(),
            barrier,
            wait: Duration::from_secs(5),
            witness: Arc::new(Mutex::new(Vec::new())),
            in_flight: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            max_in_flight: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        }
    }

    /// Bound the barrier wait, so a serial run fails closed instead of hanging the suite.
    pub fn with_wait(mut self, wait: Duration) -> Self {
        self.wait = wait;
        self
    }

    pub fn witness(&self) -> Arc<Mutex<Vec<WitnessEntry>>> {
        Arc::clone(&self.witness)
    }

    pub fn max_in_flight(&self) -> usize {
        self.max_in_flight.load(std::sync::atomic::Ordering::SeqCst)
    }
}

impl Tool for BarrierTool {
    fn id(&self) -> &ToolId {
        &self.id
    }

    fn name(&self) -> &str {
        &self.name
    }

    fn description(&self) -> &str {
        "fake tool: records concurrency, then meets a barrier (test double)"
    }

    fn effect(&self) -> Effect {
        Effect::read_only()
    }

    fn input_schema(&self) -> Value {
        json!({ "type": "object", "properties": { "id": { "type": "string" } } })
    }

    fn execute<'a>(
        &'a self,
        arguments: &'a ToolArguments,
        _limits: &'a ResourceLimits,
        cancel: CancellationToken,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Value, Error>> + Send + 'a>>
    {
        Box::pin(async move {
            let call_id = arguments
                .as_value()
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or("unknown")
                .to_string();
            let inside = self
                .in_flight
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
                + 1;
            self.max_in_flight
                .fetch_max(inside, std::sync::atomic::Ordering::SeqCst);
            self.witness
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .push(WitnessEntry {
                    call_id: call_id.clone(),
                    in_flight: inside,
                });

            let outcome = tokio::select! {
                result = tokio::time::timeout(self.wait, self.barrier.wait()) => result,
                _ = cancel.cancelled() => {
                    self.in_flight
                        .fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
                    return Err(Error::new(ErrorCode::Cancelled));
                }
            };
            self.in_flight
                .fetch_sub(1, std::sync::atomic::Ordering::SeqCst);

            match outcome {
                Ok(_) => Ok(json!({ "call_id": call_id, "in_flight": inside })),
                Err(_elapsed) => Err(Error::with_detail(
                    ErrorCode::ToolFailed,
                    json!({ "kind": "barrier_timeout", "call_id": call_id }),
                )),
            }
        })
    }
}

// ---------------------------------------------------------------------------
// FakePolicy — a fixed decision for every call.
// ---------------------------------------------------------------------------

pub struct FakePolicy {
    decision: PolicyDecision,
    deny_name: Option<String>,
}

impl FakePolicy {
    pub fn allow() -> Self {
        Self {
            decision: PolicyDecision::Allow,
            deny_name: None,
        }
    }

    pub fn deny(reason: &str) -> Self {
        Self {
            decision: PolicyDecision::Deny {
                reason: reason.to_string(),
            },
            deny_name: None,
        }
    }

    pub fn require_approval(reason: &str) -> Self {
        Self {
            decision: PolicyDecision::RequireApproval {
                reason: reason.to_string(),
            },
            deny_name: None,
        }
    }

    /// Refuse exactly the named tool and allow everything else. This is how a batch-admission
    /// test can deny a later call while an earlier one would otherwise have run.
    pub fn denying_tool(mut self, name: &str, reason: &str) -> Self {
        self.decision = PolicyDecision::Deny {
            reason: reason.to_string(),
        };
        self.deny_name = Some(name.to_string());
        self
    }
}

impl Policy for FakePolicy {
    fn authorize(
        &self,
        call: &ToolCall,
        _effect: Effect,
        _resource: Option<&str>,
        _snapshot: &PolicySnapshot,
    ) -> PolicyDecision {
        match &self.deny_name {
            Some(name) if call.name == *name => self.decision.clone(),
            Some(_) => PolicyDecision::Allow,
            None => self.decision.clone(),
        }
    }
}

// ---------------------------------------------------------------------------
// FakeFs — a lexical-only `Fs` for suites that never touch the OS.
// ---------------------------------------------------------------------------

/// A deterministic `Fs` double: `canonicalize` is lexical (joins `base`, normalises, refuses an
/// escaping `..`), and every data operation fails closed. The conformance suites use it so the
/// loop's canonicalise-then-authorise stage is exercised with no filesystem dependency; the real
/// facade is covered by its own tests and the R30 fixture family.
pub struct FakeFs;

impl crate::contracts::fs::Fs for FakeFs {
    fn canonicalize<'a>(
        &'a self,
        path: &'a str,
        base: Option<&'a str>,
        _follow_symlinks: bool,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<String, Error>> + Send + 'a>>
    {
        Box::pin(async move {
            let joined = match base {
                Some(base) if !path.starts_with('/') => {
                    let base = crate::domain::policy::normalise(std::path::Path::new(base))
                        .ok_or_else(|| {
                            Error::with_detail(
                                ErrorCode::Internal,
                                json!({ "kind": "invalid_base" }),
                            )
                        })?;
                    let joined = std::path::Path::new(&base).join(path);
                    let normal = crate::domain::policy::normalise(&joined).ok_or_else(|| {
                        Error::with_detail(
                            ErrorCode::PolicyDenied,
                            json!({ "kind": "path_escape" }),
                        )
                    })?;
                    if !normal.starts_with(&base) {
                        return Err(Error::with_detail(
                            ErrorCode::PolicyDenied,
                            json!({ "kind": "path_escape" }),
                        ));
                    }
                    normal
                }
                _ => std::path::PathBuf::from(path),
            };
            crate::domain::policy::normalise(&joined)
                .map(|p| p.to_string_lossy().into_owned())
                .ok_or_else(|| {
                    Error::with_detail(ErrorCode::PolicyDenied, json!({ "kind": "path_escape" }))
                })
        })
    }

    fn read<'a>(
        &'a self,
        _path: &'a str,
        _max_bytes: Option<u64>,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Vec<u8>, Error>> + Send + 'a>>
    {
        Box::pin(async move {
            Err(Error::with_detail(
                ErrorCode::ToolFailed,
                json!({ "kind": "fake_fs_read" }),
            ))
        })
    }

    fn write<'a>(
        &'a self,
        _path: &'a str,
        _data: &'a [u8],
        _max_bytes: Option<u64>,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), Error>> + Send + 'a>> {
        Box::pin(async move {
            Err(Error::with_detail(
                ErrorCode::ToolFailed,
                json!({ "kind": "fake_fs_write" }),
            ))
        })
    }

    fn list<'a>(
        &'a self,
        _path: &'a str,
        _max_entries: Option<u64>,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Vec<String>, Error>> + Send + 'a>>
    {
        Box::pin(async move {
            Err(Error::with_detail(
                ErrorCode::ToolFailed,
                json!({ "kind": "fake_fs_list" }),
            ))
        })
    }

    fn stat<'a>(
        &'a self,
        _path: &'a str,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<Output = Result<crate::contracts::fs::FsStat, Error>>
                + Send
                + 'a,
        >,
    > {
        Box::pin(async move {
            Err(Error::with_detail(
                ErrorCode::ToolFailed,
                json!({ "kind": "fake_fs_stat" }),
            ))
        })
    }

    fn prepare_temp_root(&self) -> Result<std::path::PathBuf, Error> {
        Err(Error::with_detail(
            ErrorCode::ToolFailed,
            json!({ "kind": "fake_fs_temp_root" }),
        ))
    }

    fn create_dir_all(&self, _path: &str) -> Result<(), Error> {
        Ok(())
    }

    fn write_file(&self, _path: &str, _data: &[u8]) -> Result<(), Error> {
        Ok(())
    }

    fn remove_file(&self, _path: &str) -> Result<(), Error> {
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// FakeTransform — identity / redact / refuse.
// ---------------------------------------------------------------------------

pub enum TransformBehavior {
    Identity,
    Redact { replacement: Value },
    Refuse,
}

pub struct FakeTransform {
    behavior: TransformBehavior,
}

impl FakeTransform {
    pub fn identity() -> Self {
        Self {
            behavior: TransformBehavior::Identity,
        }
    }

    pub fn redact(replacement: Value) -> Self {
        Self {
            behavior: TransformBehavior::Redact { replacement },
        }
    }

    pub fn refuse() -> Self {
        Self {
            behavior: TransformBehavior::Refuse,
        }
    }
}

impl Transform for FakeTransform {
    fn transform(&self, raw: &Value, _call: &ToolCall) -> Result<Value, Error> {
        match &self.behavior {
            TransformBehavior::Identity => Ok(raw.clone()),
            TransformBehavior::Redact { replacement } => Ok(replacement.clone()),
            TransformBehavior::Refuse => Err(Error::with_detail(
                ErrorCode::ToolFailed,
                json!({ "kind": "transform_refused" }),
            )),
        }
    }
}

// ---------------------------------------------------------------------------
// FakeApprovalSource — answer immediately, or never answer (pending).
// ---------------------------------------------------------------------------

pub enum ApprovalBehavior {
    Answer(ApprovalOutcome),
    Pending,
}

pub struct FakeApprovalSource {
    behavior: ApprovalBehavior,
}

impl FakeApprovalSource {
    pub fn answer(outcome: ApprovalOutcome) -> Self {
        Self {
            behavior: ApprovalBehavior::Answer(outcome),
        }
    }

    pub fn pending() -> Self {
        Self {
            behavior: ApprovalBehavior::Pending,
        }
    }
}

impl ApprovalSource for FakeApprovalSource {
    fn next_token(&self) -> String {
        "fake-token".to_string()
    }

    fn request<'a>(
        &'a self,
        _request: &'a ApprovalRequest,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ApprovalOutcome> + Send + 'a>> {
        Box::pin(async move {
            match &self.behavior {
                ApprovalBehavior::Answer(outcome) => *outcome,
                ApprovalBehavior::Pending => std::future::pending::<ApprovalOutcome>().await,
            }
        })
    }
}

// ---------------------------------------------------------------------------
// FakeClock — a fixed wall clock.
// ---------------------------------------------------------------------------

pub struct FakeClock {
    now: Mutex<SystemTime>,
}

impl FakeClock {
    pub fn at(now: SystemTime) -> Self {
        Self {
            now: Mutex::new(now),
        }
    }

    pub fn at_unix_ms(ms: u64) -> Self {
        Self::at(std::time::UNIX_EPOCH + Duration::from_millis(ms))
    }
}

impl Clock for FakeClock {
    fn now(&self) -> SystemTime {
        *self
            .now
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

/// A confinement backend that never touches the kernel: it records the rules it was handed and
/// reports a fixed status, so the runtime's reporting can be tested without confining the test
/// process.
pub struct FakeConfinement {
    status: Mutex<ConfinementStatus>,
    applied: Mutex<Option<ConfinementRules>>,
}

impl FakeConfinement {
    pub fn new(status: ConfinementStatus) -> Self {
        Self {
            status: Mutex::new(status),
            applied: Mutex::new(None),
        }
    }

    /// The rules the last `apply` call received, if any.
    pub fn applied(&self) -> Option<ConfinementRules> {
        self.applied
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }
}

impl Confinement for FakeConfinement {
    fn apply(&self, rules: &ConfinementRules) -> Result<ConfinementStatus, Error> {
        *self
            .applied
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(rules.clone());
        Ok(self.status())
    }

    fn status(&self) -> ConfinementStatus {
        self.status
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }
}

/// Convenience: build a run-catalogue out of any test tool doubles (`FakeTool`, `BarrierTool`).
pub fn catalog(tools: Vec<impl Tool + 'static>) -> crate::contracts::tool::ToolCatalog {
    tools.into_iter().fold(
        crate::contracts::tool::ToolCatalog::new(),
        |catalog, tool| catalog.with(Arc::new(tool) as Arc<dyn Tool>),
    )
}
