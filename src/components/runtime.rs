//! The runtime (daemon) component: the socket-facing half of the single binary.
//!
//! It is a thin adapter over the [`RunService`] contract (R2): a `runs.start` request becomes
//! a [`RunService::run`] call whose events are buffered and streamed to the client over the
//! [`Transport`]. The *event* registry is in-memory (an attachable run needs its stream), but
//! `sessions.list` also asks the [`SessionStore`] what was recorded: with the file store a run
//! stays visible after a restart (R26), with the memory default it does not.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use futures_util::StreamExt;
use serde_json::json;
use tokio::signal::unix::SignalKind;
use tokio::sync::broadcast;
use tokio_util::sync::CancellationToken;

use crate::boot::containment::ModuleStatus;
use crate::contracts::approval::ApprovalRegistry;
use crate::contracts::config::Config;
use crate::contracts::confinement::Confinement;
use crate::contracts::control::{Control, ServerSocket};
use crate::contracts::daemon::Daemon;
use crate::contracts::diagnostics::{Diagnostic, Diagnostics};
use crate::contracts::run_service::RunService;
use crate::contracts::session::SessionStore;
use crate::contracts::tool::ToolRegistry;
use crate::contracts::transport::Transport;
use crate::domain::budget::Budget;
use crate::domain::config::Limits;
use crate::domain::context::{ContextPolicyMode, ContextWindowTable};
use crate::domain::effort::Effort;
use crate::domain::error::{Error, ErrorCode};
use crate::domain::event::{RunEvent, RunEventKind, StopReason};
use crate::domain::message::Message;
use crate::domain::policy::PolicySnapshot;
use crate::domain::pricing::PricingTable;
use crate::domain::protocol::{
    is_terminal, Envelope, EnvelopePayload, Event, Hello, ProtocolError, DEFAULT_MAX_FRAME,
    PROTOCOL_VERSION,
};
use crate::domain::request::RunRequest;
use crate::domain::session::{SessionEntry, SessionEntryKind};
use crate::domain::session_id::{is_valid_session_id, SESSION_ID_RULES};
use crate::domain::usage::Usage;

/// The runtime: resolved from the registry by the `start` command and run in the foreground.
pub struct Runtime {
    run_service: Arc<dyn RunService>,
    approvals: Arc<dyn ApprovalRegistry>,
    tools: Arc<dyn ToolRegistry>,
    instance_id: String,
    confinement: Arc<dyn Confinement>,
    sessions: Arc<dyn SessionStore>,
    modules: Arc<ModuleStatus>,
    diagnostics: Arc<dyn Diagnostics>,
    config: Arc<dyn Config>,
    control: Arc<dyn Control>,
    /// The boot default effort folded into every run without a per-run override (D29).
    provider_effort: Option<Effort>,
    /// The boot default model fallback chain (D33), overridden per run by
    /// `runs.start.fallback_models`.
    provider_fallback_models: Vec<String>,
    /// The configured context policy and declared per-model windows (D38).
    context_policy: ContextPolicyMode,
    context_windows: ContextWindowTable,
}

/// Everything the runtime is wired with, constructed once in `boot` (JigsawFlow §0): a
/// parameter object so the constructor stays readable as the daemon grows.
pub struct RuntimeWiring {
    pub run_service: Arc<dyn RunService>,
    pub approvals: Arc<dyn ApprovalRegistry>,
    pub tools: Arc<dyn ToolRegistry>,
    pub instance_id: String,
    pub confinement: Arc<dyn Confinement>,
    pub sessions: Arc<dyn SessionStore>,
    pub modules: Arc<ModuleStatus>,
    pub diagnostics: Arc<dyn Diagnostics>,
    pub config: Arc<dyn Config>,
    pub control: Arc<dyn Control>,
    pub provider_effort: Option<Effort>,
    pub provider_fallback_models: Vec<String>,
    pub context_policy: ContextPolicyMode,
    pub context_windows: ContextWindowTable,
}

impl Runtime {
    pub fn new(wiring: RuntimeWiring) -> Self {
        Self {
            run_service: wiring.run_service,
            approvals: wiring.approvals,
            tools: wiring.tools,
            instance_id: wiring.instance_id,
            confinement: wiring.confinement,
            sessions: wiring.sessions,
            modules: wiring.modules,
            diagnostics: wiring.diagnostics,
            config: wiring.config,
            control: wiring.control,
            provider_effort: wiring.provider_effort,
            provider_fallback_models: wiring.provider_fallback_models,
            context_policy: wiring.context_policy,
            context_windows: wiring.context_windows,
        }
    }

    /// The daemon's instance id (the handshake value and the `status` field, D19).
    pub fn instance_id(&self) -> &str {
        &self.instance_id
    }

    /// Serve the control socket until `stop`/signal. `socket_path` is unlinked on exit (R4).
    pub async fn serve(
        &self,
        listener: Arc<dyn ServerSocket>,
        policy: PolicySnapshot,
        limits: Limits,
        pricing: PricingTable,
        socket_path: PathBuf,
    ) -> Result<(), Error> {
        let state = Arc::new(RuntimeState {
            run_service: self.run_service.clone(),
            approvals: self.approvals.clone(),
            tools: self.tools.clone(),
            policy,
            limits,
            pricing,
            instance_id: self.instance_id.clone(),
            confinement: self.confinement.clone(),
            sessions: self.sessions.clone(),
            modules: self.modules.clone(),
            diagnostics: self.diagnostics.clone(),
            config: self.config.clone(),
            control: self.control.clone(),
            provider_effort: self.provider_effort,
            provider_fallback_models: self.provider_fallback_models.clone(),
            context_policy: self.context_policy,
            context_windows: self.context_windows.clone(),
            runs: Mutex::new(HashMap::new()),
            live_sessions: Arc::new(Mutex::new(HashSet::new())),
            next_id: AtomicU64::new(0),
            socket_path: socket_path.clone(),
            shutdown: CancellationToken::new(),
            started: Instant::now(),
        });

        // A clean exit on SIGINT/SIGTERM unlinks the socket (R4). A handler that cannot be
        // installed is reported and the daemon keeps serving: a panic inside this spawned task
        // would be swallowed silently and the socket would never be unlinked (D17).
        let sig_state = state.clone();
        tokio::spawn(async move {
            let term = tokio::signal::unix::signal(SignalKind::terminate());
            let mut term = match term {
                Ok(signal) => Some(signal),
                Err(error) => {
                    // S6b adds the diagnostics contract; until then the daemon's stderr is the
                    // honest report and serving continues.
                    eprintln!("innervate: cannot install SIGTERM handler: {error}");
                    None
                }
            };
            tokio::select! {
                _ = async {
                    match term.as_mut() {
                        Some(signal) => { signal.recv().await; }
                        None => std::future::pending::<()>().await,
                    }
                } => {}
                _ = async {
                    match tokio::signal::unix::signal(SignalKind::interrupt()) {
                        Ok(mut int) => { int.recv().await; }
                        Err(_) => std::future::pending::<()>().await,
                    }
                } => {}
            }
            sig_state.shutdown.cancel();
        });

        loop {
            tokio::select! {
                _ = state.shutdown.cancelled() => break,
                accepted = listener.accept() => {
                    match accepted {
                        Ok(transport) => {
                            let s = state.clone();
                            tokio::spawn(async move { s.handle_connection(transport).await; });
                        }
                        Err(e) => return Err(e),
                    }
                }
            }
        }

        // Cancel every in-flight run (R4: `stop` cancels runs), wait for their drivers to
        // finish so tools can reap their process groups, then unlink.
        state.cancel_all().await;
        state.control.unlink(&socket_path)?;
        Ok(())
    }
}

/// The per-daemon state shared by the accept loop and every connection.
struct RuntimeState {
    diagnostics: Arc<dyn Diagnostics>,
    run_service: Arc<dyn RunService>,
    approvals: Arc<dyn ApprovalRegistry>,
    tools: Arc<dyn ToolRegistry>,
    policy: PolicySnapshot,
    limits: Limits,
    pricing: PricingTable,
    instance_id: String,
    confinement: Arc<dyn Confinement>,
    sessions: Arc<dyn SessionStore>,
    modules: Arc<ModuleStatus>,
    config: Arc<dyn Config>,
    control: Arc<dyn Control>,
    provider_effort: Option<Effort>,
    provider_fallback_models: Vec<String>,
    context_policy: ContextPolicyMode,
    context_windows: ContextWindowTable,
    runs: Mutex<HashMap<String, Arc<RunRecord>>>,
    /// D30: session ids with an active run (one active run per session).
    live_sessions: Arc<Mutex<HashSet<String>>>,
    next_id: AtomicU64,
    socket_path: PathBuf,
    shutdown: CancellationToken,
    started: Instant,
}

struct RunRecord {
    id: String,
    events: Mutex<Vec<RunEvent>>,
    finished: Mutex<bool>,
    cancel: CancellationToken,
    notify: broadcast::Sender<()>,
    task: Mutex<Option<tokio::task::JoinHandle<()>>>,
}

impl RunRecord {
    fn new(id: String) -> Self {
        Self {
            id,
            events: Mutex::new(Vec::new()),
            finished: Mutex::new(false),
            cancel: CancellationToken::new(),
            notify: broadcast::channel(16).0,
            task: Mutex::new(None),
        }
    }

    fn push(&self, event: RunEvent) {
        let terminal = is_terminal(&event.kind);
        self.events
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push(event);
        if terminal {
            *self.finished.lock().unwrap_or_else(|p| p.into_inner()) = true;
        }
        let _ = self.notify.send(());
    }

    fn finish(&self) {
        *self.finished.lock().unwrap_or_else(|p| p.into_inner()) = true;
        let _ = self.notify.send(());
    }

    /// Clone all events with `seq >= from_seq` and whether the run is finished.
    fn snapshot(&self, from_seq: u64) -> (Vec<RunEvent>, bool) {
        let events = self.events.lock().unwrap_or_else(|p| p.into_inner());
        let pending = events
            .iter()
            .filter(|e| e.seq >= from_seq)
            .cloned()
            .collect();
        let finished = *self.finished.lock().unwrap_or_else(|p| p.into_inner());
        (pending, finished)
    }

    fn state(&self) -> &'static str {
        if !*self.finished.lock().unwrap_or_else(|p| p.into_inner()) {
            return "running";
        }
        match self
            .events
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .last()
            .map(|e| &e.kind)
        {
            Some(RunEventKind::RunFinished { .. }) => "finished",
            Some(RunEventKind::RunFailed { .. }) => "failed",
            Some(RunEventKind::RunCancelled) => "cancelled",
            _ => "running",
        }
    }
}

impl RuntimeState {
    fn next_run_id(&self) -> String {
        format!(
            "{}-{}",
            self.instance_id,
            self.next_id.fetch_add(1, Ordering::Relaxed)
        )
    }

    async fn cancel_all(&self) {
        let handles: Vec<tokio::task::JoinHandle<()>> = {
            let runs = self.runs.lock().unwrap_or_else(|p| p.into_inner());
            for record in runs.values() {
                record.cancel.cancel();
            }
            runs.values()
                .filter_map(|r| r.task.lock().unwrap_or_else(|p| p.into_inner()).take())
                .collect()
        };
        for handle in handles {
            let _ = tokio::time::timeout(std::time::Duration::from_secs(2), handle).await;
        }
    }

    async fn handle_connection(self: Arc<Self>, transport: Arc<dyn Transport>) {
        if self.handshake(&transport).await.is_err() {
            return;
        }
        let started: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        loop {
            let frame = match transport.receive().await {
                Ok(frame) => frame,
                Err(_) => {
                    self.on_disconnect(&started).await;
                    return;
                }
            };
            let envelope: Envelope = match serde_json::from_slice(&frame) {
                Ok(envelope) => envelope,
                Err(_) => {
                    let _ = self
                        .send(
                            &transport,
                            Envelope::error(
                                0,
                                ProtocolError::new("internal", "malformed envelope"),
                            ),
                        )
                        .await;
                    self.on_disconnect(&started).await;
                    return;
                }
            };
            if let EnvelopePayload::Request(request) = envelope.payload {
                if self.dispatch(&transport, request, &started).await.is_err() {
                    self.on_disconnect(&started).await;
                    return;
                }
            }
        }
    }

    async fn on_disconnect(&self, started: &Arc<Mutex<Vec<String>>>) {
        let runs = started.lock().unwrap_or_else(|p| p.into_inner()).clone();
        for run_id in runs {
            // Fail closed: a client that disconnects while its run awaits approval resolves
            // that approval to Expired (R20). A non-approval run simply continues.
            self.approvals.abort_run(&run_id);
        }
    }

    async fn send(&self, transport: &Arc<dyn Transport>, envelope: Envelope) -> Result<(), Error> {
        let bytes = serde_json::to_vec(&envelope).map_err(|e| {
            Error::with_detail(
                crate::domain::error::ErrorCode::Internal,
                json!({ "kind": "encode", "error": e.to_string() }),
            )
        })?;
        transport.send(&bytes).await
    }

    async fn handshake(&self, transport: &Arc<dyn Transport>) -> Result<(), Error> {
        let frame = transport.receive().await?;
        let client_hello: Hello = match serde_json::from_slice::<Envelope>(&frame) {
            Ok(Envelope {
                payload: EnvelopePayload::Hello(hello),
                ..
            }) => hello,
            Ok(_) => {
                let _ = self
                    .send(
                        transport,
                        Envelope::error(0, ProtocolError::new("internal", "expected hello")),
                    )
                    .await;
                return Err(Error::internal("expected hello"));
            }
            Err(_) => {
                let _ = self
                    .send(
                        transport,
                        Envelope::error(0, ProtocolError::new("internal", "malformed hello")),
                    )
                    .await;
                return Err(Error::internal("malformed hello"));
            }
        };
        if client_hello.protocol_version != PROTOCOL_VERSION {
            let _ = self
                .send(
                    transport,
                    Envelope::error(
                        0,
                        ProtocolError::unsupported_version(
                            PROTOCOL_VERSION,
                            client_hello.protocol_version,
                        ),
                    ),
                )
                .await;
            return Err(Error::internal("unsupported protocol version"));
        }
        let hello = Hello {
            protocol_version: PROTOCOL_VERSION,
            instance_id: Some(self.instance_id.clone()),
            features: vec!["runs.attach".to_string()],
            max_frame: DEFAULT_MAX_FRAME as u32,
        };
        self.send(transport, Envelope::hello(hello)).await
    }

    async fn dispatch(
        self: &Arc<Self>,
        transport: &Arc<dyn Transport>,
        request: crate::domain::protocol::Request,
        started: &Arc<Mutex<Vec<String>>>,
    ) -> Result<(), Error> {
        let id = request.id;
        let params = request.params.unwrap_or_else(|| json!({}));
        self.diagnostics.report(Diagnostic::info(
            "runtime",
            format!("request #{id} {}", request.method),
        ));
        match request.method.as_str() {
            "runs.start" => self.handle_start(transport, id, params, started).await,
            "runs.attach" => self.handle_attach(transport, id, params).await,
            "runs.cancel" => self.handle_cancel(transport, id, params).await,
            "runtime.stop" => self.handle_stop(transport, id).await,
            "runtime.status" => self.handle_status(transport, id).await,
            "tools.list" => self.handle_tools(transport, id, params).await,
            "sessions.list" => self.handle_sessions(transport, id).await,
            "approval.respond" => self.handle_approval(transport, id, params).await,
            other => {
                self.send(
                    transport,
                    Envelope::error(
                        id,
                        ProtocolError::new("internal", format!("unknown method: {other}")),
                    ),
                )
                .await
            }
        }
    }

    async fn handle_start(
        self: &Arc<Self>,
        transport: &Arc<dyn Transport>,
        id: u64,
        params: serde_json::Value,
        started: &Arc<Mutex<Vec<String>>>,
    ) -> Result<(), Error> {
        let Some(prompt) = params.get("prompt").and_then(|v| v.as_str()) else {
            return self
                .send(
                    transport,
                    Envelope::error(
                        id,
                        ProtocolError::new("internal", "runs.start requires a `prompt` string"),
                    ),
                )
                .await;
        };

        // D29: optional per-run overrides over the daemon's boot default effort. A malformed
        // effort fails as a protocol error naming the field, never silently ignored.
        let effort = match params.get("effort") {
            None | Some(serde_json::Value::Null) => None,
            Some(serde_json::Value::String(word)) => match word.parse::<Effort>() {
                Ok(effort) => Some(effort),
                Err(error) => {
                    return self
                        .send(
                            transport,
                            Envelope::error(
                                id,
                                ProtocolError::new(
                                    "internal",
                                    format!("runs.start `effort` is invalid: {error}"),
                                ),
                            ),
                        )
                        .await;
                }
            },
            Some(_) => {
                return self
                    .send(
                        transport,
                        Envelope::error(
                            id,
                            ProtocolError::new("internal", "runs.start `effort` must be a string"),
                        ),
                    )
                    .await;
            }
        };
        // D30: optional conversation session id. Malformed (non-string or invalid id) is a
        // protocol error naming the field, never silently ignored.
        let session_id = match params.get("session_id") {
            None | Some(serde_json::Value::Null) => None,
            Some(serde_json::Value::String(session)) => {
                if !is_valid_session_id(session) {
                    return self
                        .send(
                            transport,
                            Envelope::error(
                                id,
                                ProtocolError::new(
                                    "internal",
                                    format!(
                                        "runs.start `session_id` is invalid ({SESSION_ID_RULES})"
                                    ),
                                ),
                            ),
                        )
                        .await;
                }
                Some(session.clone())
            }
            Some(_) => {
                return self
                    .send(
                        transport,
                        Envelope::error(
                            id,
                            ProtocolError::new(
                                "internal",
                                "runs.start `session_id` must be a string",
                            ),
                        ),
                    )
                    .await;
            }
        };
        let model = params
            .get("model")
            .and_then(|value| value.as_str())
            .map(str::to_string);
        let provider = params
            .get("provider")
            .and_then(|value| value.as_str())
            .map(str::to_string);

        // D33: optional per-run fallback chain over the daemon's boot default chain. A
        // malformed value is a protocol error naming the field, never silently ignored.
        let fallback_models = match params.get("fallback_models") {
            None | Some(serde_json::Value::Null) => self.provider_fallback_models.clone(),
            Some(serde_json::Value::Array(items)) => {
                let mut models = Vec::with_capacity(items.len());
                for item in items {
                    match item.as_str() {
                        Some(model) => models.push(model.to_string()),
                        None => {
                            return self
                                .send(
                                    transport,
                                    Envelope::error(
                                        id,
                                        ProtocolError::new(
                                            "internal",
                                            "runs.start `fallback_models` must be an array of \
                                             strings",
                                        ),
                                    ),
                                )
                                .await;
                        }
                    }
                }
                models
            }
            Some(_) => {
                return self
                    .send(
                        transport,
                        Envelope::error(
                            id,
                            ProtocolError::new(
                                "internal",
                                "runs.start `fallback_models` must be an array of strings",
                            ),
                        ),
                    )
                    .await;
            }
        };

        // D40: optional per-run system prompt; malformed (non-string) is a protocol error naming
        // the field, never silently ignored.
        let system_prompt = match params.get("system_prompt") {
            None | Some(serde_json::Value::Null) => None,
            Some(serde_json::Value::String(text)) => {
                if text.is_empty() {
                    return self
                        .send(
                            transport,
                            Envelope::error(
                                id,
                                ProtocolError::new(
                                    "internal",
                                    "runs.start `system_prompt` must not be empty",
                                ),
                            ),
                        )
                        .await;
                }
                Some(text.clone())
            }
            Some(_) => {
                return self
                    .send(
                        transport,
                        Envelope::error(
                            id,
                            ProtocolError::new(
                                "internal",
                                "runs.start `system_prompt` must be a string",
                            ),
                        ),
                    )
                    .await;
            }
        };

        let run_id = self.next_run_id();
        let request = RunRequest {
            // R26: the run's identity is what its session log is filed under.
            run_id: run_id.clone(),
            messages: vec![Message::user(prompt)],
            tools: self.tools.catalogue(),
            policy: self.policy.clone(),
            budget: budget_from_limits(&self.limits),
            limits: self.limits.clone(),
            pricing: self.pricing.clone(),
            provider_details: json!({}),
            cwd: None,
            model,
            provider,
            effort: effort.or(self.provider_effort),
            session_id: session_id.clone(),
            fallback_models,
            system_prompt,
            context_policy: self.context_policy,
            context_windows: self.context_windows.clone(),
            context_policy_hook: None,
        };

        // D30: one active run per session. Check-and-insert under one lock, before any run
        // is registered or started; a second start fails closed with `session_busy`.
        let busy = match &session_id {
            Some(session) => {
                let mut live = self.live_sessions.lock().unwrap_or_else(|p| p.into_inner());
                !live.insert(session.clone())
            }
            None => false,
        };
        if busy {
            let session = session_id.as_deref().unwrap_or("");
            return self
                .send(
                    transport,
                    Envelope::error(
                        id,
                        ProtocolError::new(
                            "session_busy",
                            format!("session {session} already has an active run"),
                        ),
                    ),
                )
                .await;
        }

        let record = Arc::new(RunRecord::new(run_id.clone()));
        self.runs
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(run_id.clone(), record.clone());
        started
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push(run_id.clone());

        // Drive the run: bind approvals to this run, then buffer + notify on every event.
        let driver_record = record.clone();
        let run_service = self.run_service.clone();
        let approvals = self.approvals.clone();
        let run_id_clone = run_id.clone();
        let diagnostics = Arc::clone(&self.diagnostics);
        let sessions = Arc::clone(&self.sessions);
        self.diagnostics
            .report(Diagnostic::info("runtime", format!("run {run_id} started")));
        let terminal_id = run_id.clone();
        let live_sessions = Arc::clone(&self.live_sessions);
        let task = tokio::spawn(async move {
            let mut stream = run_service.run(request, driver_record.cancel.clone());
            while let Some(event) = stream.next().await {
                if let RunEventKind::ApprovalRequired { request } = &event.kind {
                    approvals.bind(&run_id_clone, &request.token);
                }
                // A failed run gets a terminal session entry too (R26/D21): without it the
                // audit log simply stops, and a budget/policy/provider failure looks like a
                // crash. The loop records the clean outcome; this covers every failure path.
                if let RunEventKind::RunFailed { error } = &event.kind {
                    record_failure(&sessions, &terminal_id, error.code());
                }
                let terminal = is_terminal(&event.kind);
                // One operator line per run terminal, never the prompt or the tool payload (R21).
                if terminal {
                    diagnostics.report(Diagnostic::info(
                        "runtime",
                        format!("run {terminal_id} {}", terminal_label(&event.kind)),
                    ));
                }
                // D30: a terminal event ends the session's exclusivity, so the next run on the
                // same session may start. Clear it before the terminal becomes observable.
                if let (true, Some(session)) = (terminal, &session_id) {
                    live_sessions
                        .lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .remove(session);
                }
                driver_record.push(event);
            }
            if let Some(session) = &session_id {
                live_sessions
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .remove(session);
            }
            driver_record.finish();
        });
        *record.task.lock().unwrap_or_else(|p| p.into_inner()) = Some(task);

        self.send(transport, Envelope::result(id, json!({ "run_id": run_id })))
            .await?;

        // Stream events concurrently with the request loop (the client may send approval
        // responses or a cancel while the run streams).
        let state = Arc::clone(self);
        let transport_clone = transport.clone();
        let record_clone = record.clone();
        tokio::spawn(async move {
            let _ = state.stream_run(&transport_clone, &record_clone, 0).await;
        });
        Ok(())
    }

    async fn handle_attach(
        self: &Arc<Self>,
        transport: &Arc<dyn Transport>,
        id: u64,
        params: serde_json::Value,
    ) -> Result<(), Error> {
        let Some(run_id) = params.get("run_id").and_then(|v| v.as_str()) else {
            return self
                .send(
                    transport,
                    Envelope::error(
                        id,
                        ProtocolError::new("internal", "runs.attach requires `run_id`"),
                    ),
                )
                .await;
        };
        let from_seq = params.get("from_seq").and_then(|v| v.as_u64()).unwrap_or(0);
        let Some(record) = self
            .runs
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(run_id)
            .cloned()
        else {
            return self
                .send(
                    transport,
                    Envelope::error(id, ProtocolError::run_not_found(run_id)),
                )
                .await;
        };

        self.send(
            transport,
            Envelope::result(
                id,
                json!({ "run_id": run_id, "state": record.state(), "from_seq": from_seq }),
            ),
        )
        .await?;

        let state = Arc::clone(self);
        let transport_clone = transport.clone();
        tokio::spawn(async move {
            let _ = state.stream_run(&transport_clone, &record, from_seq).await;
        });
        Ok(())
    }

    async fn handle_cancel(
        &self,
        transport: &Arc<dyn Transport>,
        id: u64,
        params: serde_json::Value,
    ) -> Result<(), Error> {
        let Some(run_id) = params.get("run_id").and_then(|v| v.as_str()) else {
            return self
                .send(
                    transport,
                    Envelope::error(
                        id,
                        ProtocolError::new("internal", "runs.cancel requires `run_id`"),
                    ),
                )
                .await;
        };
        let Some(record) = self
            .runs
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(run_id)
            .cloned()
        else {
            return self
                .send(
                    transport,
                    Envelope::error(id, ProtocolError::run_not_found(run_id)),
                )
                .await;
        };
        record.cancel.cancel();
        self.send(
            transport,
            Envelope::result(id, json!({ "cancelled": true, "run_id": run_id })),
        )
        .await
    }

    async fn handle_stop(&self, transport: &Arc<dyn Transport>, id: u64) -> Result<(), Error> {
        self.send(transport, Envelope::result(id, json!({ "stopping": true })))
            .await?;
        self.shutdown.cancel();
        Ok(())
    }

    async fn handle_status(&self, transport: &Arc<dyn Transport>, id: u64) -> Result<(), Error> {
        let runs = self.list_runs();
        self.send(
            transport,
            Envelope::result(
                id,
                json!({
                    "instance_id": self.instance_id,
                    "socket_path": self.socket_path,
                    "protocol_version": PROTOCOL_VERSION,
                    "uptime_ms": self.started.elapsed().as_millis() as u64,
                    // R15: the host must be able to see whether the kernel is confining this
                    // daemon — reporting the intent would be a lie whenever the kernel declined.
                    "confinement": self.confinement.status(),
                    // D17: which modules are still their real instance. A module that failed
                    // to construct or panicked is listed as unhealthy, not quietly omitted.
                    "modules": self.modules.modules(),
                    "runs": runs,
                }),
            ),
        )
        .await
    }

    async fn handle_tools(
        &self,
        transport: &Arc<dyn Transport>,
        id: u64,
        params: serde_json::Value,
    ) -> Result<(), Error> {
        // R12/R13: a policy profile narrows the published catalogue to what that profile would
        // let a run use. Absent (or `null`) means the full catalogue.
        let profile = params
            .get("policy_profile")
            .and_then(|value| value.as_str());
        let snapshot = match self.config.policy(profile) {
            Ok(snapshot) => snapshot,
            Err(error) => {
                let mut protocol = ProtocolError::new("internal", error.message());
                protocol.detail = Some(serde_json::json!({
                    "kind": "config",
                    "policy_profile": profile,
                    "error": error.detail(),
                }));
                return self.send(transport, Envelope::error(id, protocol)).await;
            }
        };
        let tools = self
            .tools
            .catalogue()
            .filtered(snapshot.allowed_tools.as_deref());
        self.send(
            transport,
            Envelope::result(
                id,
                json!({
                    "tools": tools.to_model_value(),
                    "confinement": self.confinement.status(),
                }),
            ),
        )
        .await
    }

    async fn handle_sessions(&self, transport: &Arc<dyn Transport>, id: u64) -> Result<(), Error> {
        self.send(
            transport,
            Envelope::result(id, json!({ "sessions": self.list_sessions() })),
        )
        .await
    }

    async fn handle_approval(
        &self,
        transport: &Arc<dyn Transport>,
        id: u64,
        params: serde_json::Value,
    ) -> Result<(), Error> {
        let run_id = params.get("run_id").and_then(|v| v.as_str()).unwrap_or("");
        let call_id = params.get("call_id").and_then(|v| v.as_str()).unwrap_or("");
        let token = params.get("token").and_then(|v| v.as_str()).unwrap_or("");
        let outcome = match params
            .get("outcome")
            .and_then(|v| v.as_str())
            .and_then(crate::domain::approval::ApprovalOutcome::from_wire_str)
        {
            Some(outcome) => outcome,
            None => {
                return self
                    .send(
                        transport,
                        Envelope::error(
                            id,
                            ProtocolError::new(
                                "internal",
                                "approval outcome must be one of `approved`, \
                                 `approved_for_run`, `auto_approved`, `denied`",
                            ),
                        ),
                    )
                    .await;
            }
        };
        let accepted = self.approvals.respond(run_id, call_id, token, outcome);
        self.send(
            transport,
            Envelope::result(id, json!({ "accepted": accepted })),
        )
        .await
    }

    async fn stream_run(
        &self,
        transport: &Arc<dyn Transport>,
        record: &Arc<RunRecord>,
        from_seq: u64,
    ) -> Result<(), Error> {
        let mut rx = record.notify.subscribe();
        let mut next_seq = from_seq;
        loop {
            let (pending, finished) = record.snapshot(next_seq);
            for event in pending {
                self.send(
                    transport,
                    Envelope::event(Event {
                        run_id: record.id.clone(),
                        seq: event.seq,
                        event: event.kind.clone(),
                    }),
                )
                .await?;
                next_seq = event.seq + 1;
            }
            if finished {
                return Ok(());
            }
            // Wake on a new event (or lag — we re-scan the buffer either way).
            let _ = rx.recv().await;
        }
    }

    /// The union of the live registry and the store's recorded runs (R26). A live run's state
    /// comes from the registry — it is the only thing that knows a run is still going — while a
    /// recorded run that the registry no longer holds (this daemon restarted, or another
    /// instance wrote it) is reported from its log alone, with additive fields the live shape
    /// does not have.
    fn list_sessions(&self) -> Vec<serde_json::Value> {
        let mut rows: std::collections::BTreeMap<String, serde_json::Value> = self
            .list_runs()
            .into_iter()
            .map(|run| {
                let run_id = run["run_id"].as_str().unwrap_or_default().to_string();
                (run_id, run)
            })
            .collect();

        // A store that cannot be read must not hide the runs this daemon does know: the
        // recorded half degrades to nothing rather than failing the request.
        for record in self.sessions.recorded().unwrap_or_default() {
            rows.entry(record.run_id.clone()).or_insert_with(|| {
                json!({
                    "run_id": record.run_id,
                    "state": record.state.as_str(),
                    "entries": record.entries,
                    "started_ms": record.started_ms,
                    "updated_ms": record.updated_ms,
                    "storage": "file",
                })
            });
        }

        rows.into_values().collect()
    }

    fn list_runs(&self) -> Vec<serde_json::Value> {
        let runs = self.runs.lock().unwrap_or_else(|p| p.into_inner());
        let mut out: Vec<serde_json::Value> = runs
            .values()
            .map(|r| json!({ "run_id": r.id, "state": r.state() }))
            .collect();
        out.sort_by(|a, b| a["run_id"].as_str().cmp(&b["run_id"].as_str()));
        out
    }
}

/// Record the failure as the run's terminal entry. Written by the driver because every failure
/// path funnels through the event stream, and a per-path write in the loop would be a site to
/// forget (R26).
fn record_failure(sessions: &Arc<dyn SessionStore>, run_id: &str, code: ErrorCode) {
    let timestamp_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or(0);
    sessions.open(run_id).append(SessionEntry {
        timestamp_ms,
        kind: SessionEntryKind::Outcome {
            stop_reason: StopReason::Other("failed".to_string()),
            usage: Usage::default(),
            error: Some(code),
        },
    });
}

/// The one-word outcome of a terminal event, for the operator log.
fn terminal_label(kind: &RunEventKind) -> &'static str {
    match kind {
        RunEventKind::RunFinished { .. } => "finished",
        RunEventKind::RunFailed { .. } => "failed",
        RunEventKind::RunCancelled => "cancelled",
        _ => "terminal",
    }
}

pub(crate) fn budget_from_limits(limits: &Limits) -> Budget {
    Budget {
        max_turns: limits.max_turns,
        max_tool_calls: limits.max_tool_calls,
        max_outstanding_calls: limits.max_outstanding_calls,
        max_wall_time_ms: limits.run_deadline_ms,
        max_tool_runtime_ms: limits.tool_deadline_ms,
        max_bytes_in: limits.max_bytes_in,
        max_bytes_out: limits.max_bytes_out,
        max_subprocess_cpu_ms: limits.max_subprocess_cpu_ms,
        max_subprocess_memory_bytes: limits.max_subprocess_memory_bytes,
    }
}

impl Daemon for Runtime {
    fn instance_id(&self) -> String {
        Runtime::instance_id(self).to_string()
    }

    fn serve<'a>(
        &'a self,
        listener: Arc<dyn ServerSocket>,
        policy: PolicySnapshot,
        limits: Limits,
        pricing: PricingTable,
        socket_path: PathBuf,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), Error>> + Send + 'a>> {
        Box::pin(Runtime::serve(
            self,
            listener,
            policy,
            limits,
            pricing,
            socket_path,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::boot::containment::ModuleStatus;
    use crate::boot::null::NullDiagnostics;
    use crate::components::approval_bridge::ApprovalBridge;
    use crate::components::session::MemorySession;
    use crate::components::tool_registry::CatalogueRegistry;
    use crate::contracts::approval::ApprovalRegistry;
    use crate::contracts::config::Config;
    use crate::contracts::control::{Control, ServerSocket};
    use crate::contracts::run_service::RunEventStream;
    use crate::contracts::tool::ToolCatalog;
    use crate::domain::event::RunOutcome;
    use crate::domain::protocol::{Hello, DEFAULT_MAX_FRAME, PROTOCOL_VERSION};
    use crate::facades::socket::{UnixControl, UnixServerSocket, UnixSocketTransport};
    use crate::testsupport::FakeConfinement;
    use tokio::net::UnixListener;

    /// A run service whose first run stays pending until the test releases `gate`; later runs
    /// finish immediately. It records how many runs were actually started.
    struct BlockingOnceRunService {
        gate: Arc<tokio::sync::Semaphore>,
        calls: Arc<std::sync::atomic::AtomicUsize>,
    }

    impl RunService for BlockingOnceRunService {
        fn run(&self, _request: RunRequest, _cancel: CancellationToken) -> RunEventStream {
            let call = self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let gate = Arc::clone(&self.gate);
            let event = RunEvent {
                seq: 0,
                kind: RunEventKind::RunFinished {
                    outcome: RunOutcome {
                        stop_reason: StopReason::Completed,
                        usage: Usage::default(),
                        turns: 1,
                        tool_calls: 0,
                    },
                },
            };
            if call == 0 {
                let pending = async move {
                    let _ = gate.acquire().await;
                    event
                };
                Box::pin(futures_util::stream::once(pending))
            } else {
                Box::pin(futures_util::stream::iter(vec![event]))
            }
        }
    }

    async fn connect(socket_path: &std::path::Path) -> Arc<dyn Transport> {
        let stream = tokio::net::UnixStream::connect(socket_path)
            .await
            .expect("connect");
        let transport: Arc<dyn Transport> =
            Arc::new(UnixSocketTransport::new(stream, DEFAULT_MAX_FRAME));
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
        let frame = transport.receive().await.expect("receive hello");
        let envelope: Envelope = serde_json::from_slice(&frame).expect("parse hello");
        assert!(matches!(envelope.payload, EnvelopePayload::Hello(_)));
        transport
    }

    async fn send_start(transport: &Arc<dyn Transport>, id: u64, session_id: &str) {
        let envelope = Envelope::request(
            id,
            "runs.start",
            Some(json!({ "prompt": "hi", "session_id": session_id })),
        );
        transport
            .send(&serde_json::to_vec(&envelope).expect("encode request"))
            .await
            .expect("send request");
    }

    async fn recv(transport: &Arc<dyn Transport>) -> Envelope {
        let frame = transport.receive().await.expect("receive envelope");
        serde_json::from_slice(&frame).expect("parse envelope")
    }

    #[tokio::test]
    async fn a_second_start_on_a_live_session_fails_with_session_busy() {
        let dir =
            std::env::temp_dir().join(format!("innervate-runtime-busy-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        let socket_path = dir.join("control.sock");

        let gate = Arc::new(tokio::sync::Semaphore::new(0));
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let run_service = Arc::new(BlockingOnceRunService {
            gate: Arc::clone(&gate),
            calls: Arc::clone(&calls),
        });
        let approvals = Arc::new(ApprovalBridge::new());
        let runtime = Arc::new(Runtime::new(RuntimeWiring {
            run_service: Arc::clone(&run_service) as Arc<dyn RunService>,
            approvals: Arc::clone(&approvals) as Arc<dyn ApprovalRegistry>,
            tools: Arc::new(CatalogueRegistry::new(ToolCatalog::new())) as Arc<dyn ToolRegistry>,
            instance_id: "test-instance".to_string(),
            confinement: Arc::new(FakeConfinement::new(Default::default())),
            sessions: Arc::new(MemorySession::default()),
            modules: Arc::new(ModuleStatus::new()),
            diagnostics: Arc::new(NullDiagnostics) as Arc<dyn Diagnostics>,
            config: Arc::new(crate::facades::config::ResolvedConfig::new(
                crate::domain::config::AppConfig::default(),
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
        let serving = Arc::clone(&runtime);
        let path_for_serve = socket_path.clone();
        let handle = tokio::spawn(async move {
            serving
                .serve(
                    listener,
                    PolicySnapshot::default(),
                    Limits::default(),
                    PricingTable::default(),
                    path_for_serve,
                )
                .await
        });

        let transport = connect(&socket_path).await;
        send_start(&transport, 0, "zeta").await;
        let first = recv(&transport).await;
        let first_run_id = match first.payload {
            EnvelopePayload::Result { result, .. } => {
                result["run_id"].as_str().expect("run id").to_string()
            }
            other => panic!("expected result, got {other:?}"),
        };

        // A second start for the same live session is refused before a run is created.
        send_start(&transport, 1, "zeta").await;
        let second = recv(&transport).await;
        match second.payload {
            EnvelopePayload::Error { error, .. } => {
                assert_eq!(error.code, "session_busy");
            }
            other => panic!("expected session_busy error, got {other:?}"),
        }
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);

        // The first run completes; its terminal event releases the session.
        gate.add_permits(1);
        loop {
            let envelope = recv(&transport).await;
            if let EnvelopePayload::Event(event) = &envelope.payload {
                if is_terminal(&event.event) {
                    assert_eq!(event.run_id, first_run_id);
                    break;
                }
            }
        }

        // Once terminal, the same session may start again and is not refused as busy.
        send_start(&transport, 2, "zeta").await;
        let third = loop {
            let envelope = recv(&transport).await;
            if let EnvelopePayload::Result { .. } = &envelope.payload {
                break envelope;
            }
            if let EnvelopePayload::Error { error, .. } = &envelope.payload {
                panic!("session was still busy after terminal: {}", error.code);
            }
        };
        assert!(matches!(third.payload, EnvelopePayload::Result { .. }));
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 2);

        handle.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
