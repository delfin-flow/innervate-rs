//! The run loop: an explicit state machine (R22/R23) over the contracts.
//!
//! Request → Stream → CompleteMessage → validate tool calls → authorise → (approve) →
//! execute → transform → append → repeat → Finished. It never dispatches from a partial
//! call, and it is invoked only through the [`RunService`] contract (library call in
//! tests, socket call in note 03).

use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use futures_core::Stream;
use futures_util::stream::FuturesOrdered;
use futures_util::StreamExt;
use serde_json::json;
use tokio::sync::{mpsc, Semaphore};
use tokio_util::sync::CancellationToken;

use crate::contracts::approval::ApprovalSource;
use crate::contracts::clock::Clock;
use crate::contracts::context::ContextPolicy;
use crate::contracts::conversation::ConversationStore;
use crate::contracts::fs::Fs;
use crate::contracts::policy::Policy;
use crate::contracts::provider::{Provider, ProviderEvent};
use crate::contracts::run_service::{RunEventStream, RunService};
use crate::contracts::session::{Session, SessionStore};
use crate::contracts::tool::Tool;
use crate::contracts::transform::Transform;
use crate::domain::approval::{ApprovalId, ApprovalOutcome, ApprovalRequest};
use crate::domain::concurrency::{plan, PlannedCall, Wave};
use crate::domain::context::{
    estimate_tokens, ContextPolicyMode, NoContextPolicy, PruneContextPolicy,
};
use crate::domain::effect::Effect;
use crate::domain::error::{Error, ErrorCode};
use crate::domain::event::{
    RunEvent, RunEventKind, RunOutcome, StopReason, PROVIDER_ERROR_STOP_REASON,
};
use crate::domain::message::{Message, MessageContent, Role};
use crate::domain::policy::{PolicyDecision, ResourceLimits};
use crate::domain::pricing::{cost_micros, PricingTable};
use crate::domain::provider_limit::ProviderLimit;
use crate::domain::request::{ModelRequest, ModelSelection, RunRequest};
use crate::domain::session::{SessionEntry, SessionEntryKind};
use crate::domain::session_id::is_valid_session_id;
use crate::domain::tool::{ToolArguments, ToolCall, ToolResult};
use crate::domain::usage::Usage;

/// The run loop: provider + policy + transform + approval + clock + session store, wired once
/// and invoked through [`RunService`]. No component's concrete type is imported here.
///
/// The loop holds the *store*, not a log: each run opens its own append-only log (R26), so two
/// concurrent runs never share one file and a restart finds every run under its own id.
pub struct RunLoop {
    provider: Arc<dyn Provider>,
    policy: Arc<dyn Policy>,
    transform: Arc<dyn Transform>,
    approval: Arc<dyn ApprovalSource>,
    clock: Arc<dyn Clock>,
    session_store: Arc<dyn SessionStore>,
    conversations: Arc<dyn ConversationStore>,
    fs: Arc<dyn Fs>,
}

impl RunLoop {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        provider: Arc<dyn Provider>,
        policy: Arc<dyn Policy>,
        transform: Arc<dyn Transform>,
        approval: Arc<dyn ApprovalSource>,
        clock: Arc<dyn Clock>,
        session_store: Arc<dyn SessionStore>,
        conversations: Arc<dyn ConversationStore>,
        fs: Arc<dyn Fs>,
    ) -> Self {
        Self {
            provider,
            policy,
            transform,
            approval,
            clock,
            session_store,
            conversations,
            fs,
        }
    }
}

impl RunService for RunLoop {
    fn run(&self, request: RunRequest, cancel: CancellationToken) -> RunEventStream {
        let (tx, rx) = mpsc::unbounded_channel();

        let driver = Driver {
            provider: Arc::clone(&self.provider),
            policy: Arc::clone(&self.policy),
            transform: Arc::clone(&self.transform),
            approval: Arc::clone(&self.approval),
            clock: Arc::clone(&self.clock),
            // R26: the log of *this* run, opened when the run starts.
            session: self.session_store.open(&request.run_id),
            conversations: Arc::clone(&self.conversations),
            fs: Arc::clone(&self.fs),
            emitter: Emitter::new(tx),
        };

        tokio::spawn(async move {
            driver.run(request, cancel).await;
        });

        Box::pin(ReceiverStream { rx })
    }
}

/// Owns the loop's collaborators and the emitter, so the state machine is a method with a
/// small signature rather than a free function taking every contract.
struct Driver {
    provider: Arc<dyn Provider>,
    policy: Arc<dyn Policy>,
    transform: Arc<dyn Transform>,
    approval: Arc<dyn ApprovalSource>,
    clock: Arc<dyn Clock>,
    session: Arc<dyn Session>,
    conversations: Arc<dyn ConversationStore>,
    fs: Arc<dyn Fs>,
    emitter: Emitter,
}

/// A call the batch admission stage has fully cleared: canonical resource substituted into its
/// arguments, the tool resolved, the effect recorded. Nothing here can still be refused, so the
/// execution stage never consults policy again.
struct AdmittedCall {
    index: usize,
    call: ToolCall,
    tool: Arc<dyn Tool>,
    effect: Effect,
    resource: Option<String>,
    /// A refusal decided during admission (unresolvable resource, policy denial, denied or
    /// expired approval). It is committed in declared order as a typed tool result, not as a
    /// run failure (R20 amended / D22): the model must see why, and the call never executes.
    refusal: Option<Error>,
}

/// The per-run event emitter: assigns the strictly increasing `seq` (R24).
struct Emitter {
    seq: u64,
    tx: mpsc::UnboundedSender<RunEvent>,
}

impl Emitter {
    fn new(tx: mpsc::UnboundedSender<RunEvent>) -> Self {
        Self { seq: 0, tx }
    }

    fn emit(&mut self, kind: RunEventKind) {
        let _ = self.tx.send(RunEvent {
            seq: self.seq,
            kind,
        });
        self.seq = self.seq.saturating_add(1);
    }
}

/// A thin `Stream` wrapper over the channel the run task writes into.
struct ReceiverStream {
    rx: mpsc::UnboundedReceiver<RunEvent>,
}

impl Stream for ReceiverStream {
    type Item = RunEvent;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        self.rx.poll_recv(cx)
    }
}

impl Driver {
    /// The state machine. The terminal event is always `RunFinished`, `RunFailed` or
    /// `RunCancelled`.
    async fn run(mut self, mut request: RunRequest, cancel: CancellationToken) {
        // The concurrency cap is validated before anything is recorded: `Some(0)` is a config
        // error, not a silent serial or unbounded run (R20/R23).
        let max_outstanding_calls = match request.budget.outstanding_call_cap() {
            Ok(cap) => cap,
            Err(error) => {
                self.emitter.emit(RunEventKind::RunFailed { error });
                return;
            }
        };

        // D30: a named session continues its stored transcript. The id is validated before it
        // reaches any store; an unreadable/corrupt transcript fails the run closed rather than
        // starting from a silently truncated history.
        let session_id = request.session_id.clone();
        let history = match &session_id {
            None => Vec::new(),
            Some(id) => {
                if !is_valid_session_id(id) {
                    self.emitter.emit(RunEventKind::RunFailed {
                        error: Error::with_detail(
                            ErrorCode::Internal,
                            json!({ "kind": "session_invalid_id" }),
                        ),
                    });
                    return;
                }
                match self.conversations.load(id) {
                    Ok(history) => history,
                    Err(_) => {
                        self.emitter.emit(RunEventKind::RunFailed {
                            error: Error::with_detail(
                                ErrorCode::Internal,
                                json!({ "kind": "conversation_unreadable" }),
                            ),
                        });
                        return;
                    }
                }
            }
        };

        // R23: the run's wall deadline (config `run_deadline_ms`). Checked at every turn
        // boundary and used to bound the per-turn stream and each tool call, so a run can never
        // outlive it by sitting idle in a slow turn or a slow tool.
        let started = Instant::now();
        let run_deadline = request.budget.max_wall_time().map(|limit| started + limit);

        // D40: the system prompt is a per-run field, never session history. A loaded transcript
        // contributes conversation messages only: a legacy transcript that still carries System
        // messages has them stripped (and the next save persists the normalised transcript). A
        // `Message::system` in the request (or the explicit `system_prompt` field) is hoisted to
        // the front of each provider request and never written back to the transcript.
        let mut system_parts: Vec<String> = Vec::new();
        if let Some(prompt) = request.system_prompt.take() {
            if !prompt.is_empty() {
                system_parts.push(prompt);
            }
        }
        let incoming: Vec<Message> = std::mem::take(&mut request.messages)
            .into_iter()
            .filter_map(|message| {
                if message.role == Role::System {
                    if let MessageContent::Text { text } = message.content {
                        if !text.is_empty() {
                            system_parts.push(text);
                        }
                    }
                    None
                } else {
                    Some(message)
                }
            })
            .collect();
        let system_prompt = if system_parts.is_empty() {
            None
        } else {
            Some(system_parts.join("\n\n"))
        };

        // D30: the stored history precedes the request's own messages; the audit log below
        // records this whole input list (conversation messages only — never the system prompt).
        let mut messages: Vec<Message> = history
            .into_iter()
            .filter(|message| message.role != Role::System)
            .collect();
        messages.extend(incoming);
        let mut usage = Usage::default();
        let mut turns: u64 = 0;
        let mut total_tool_calls: u64 = 0;
        let mut approval_seq: u64 = 0;
        // D23/S8: the cumulative provider-limit wait budget per run (default 0 = never wait).
        let retry_budget_ms = request.limits.provider_retry_budget_ms;
        let mut retry_waited_ms: u64 = 0;
        // D24/S9: host-side spend caps and accumulated host-priced cost (integer micro-units).
        let max_total_tokens = request.limits.max_total_tokens;
        let max_cost_micros = request.limits.max_cost_micros;
        let mut spent_micros: u64 = 0;
        // R25/S11: cumulative provider I/O byte budgets, measured provider-agnostically at
        // the loop boundary.
        let max_bytes_in = request.budget.max_bytes_in;
        let max_bytes_out = request.budget.max_bytes_out;
        let mut bytes_in: u64 = 0;
        let mut bytes_out: u64 = 0;

        for entry in input_entries(&messages, self.clock.as_ref()) {
            self.session.append(entry);
        }

        // R6's provider axis is recorded, never inferred (D10/R31): the turn's provider and
        // model are part of the audit log beside the messages they produced. D29 resolves the
        // effective selection once per run: a per-run override, else the boot identity.
        let identity = self.provider.provider_identity();
        let provider = request
            .provider
            .clone()
            .unwrap_or_else(|| identity.provider.clone());
        let model = request
            .model
            .clone()
            .unwrap_or_else(|| identity.model.clone());
        let effective = ModelSelection::new(provider, model).with_effort(request.effort);
        let has_override =
            request.provider.is_some() || request.model.is_some() || request.effort.is_some();
        // D33: the model chain. A run starts on the effective selection; a pre-event
        // provider-turn failure advances through the configured chain (each tried at most once
        // per turn), then falls back to the D23 wait/terminal on the last model.
        let mut current = effective.clone();
        let mut turn_selection = has_override.then(|| effective.clone());
        let mut fallbacks = std::collections::VecDeque::from(request.fallback_models.clone());
        self.session.append(SessionEntry {
            timestamp_ms: now_ms(self.clock.as_ref()),
            kind: SessionEntryKind::ProviderSelected(effective.clone()),
        });

        // R26: the snapshot the loop authorises against, recorded once per run. A decision
        // without its rules cannot be re-read after the host changes the profile.
        self.session.append(SessionEntry {
            timestamp_ms: now_ms(self.clock.as_ref()),
            kind: SessionEntryKind::PolicyRecorded(request.policy.clone()),
        });

        loop {
            if let Some(max_turns) = request.budget.max_turns {
                if turns >= max_turns {
                    self.emitter.emit(RunEventKind::RunFailed {
                        error: Error::new(ErrorCode::BudgetExceeded),
                    });
                    return;
                }
            }
            if run_deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                self.emitter.emit(RunEventKind::RunFailed {
                    error: Error::with_detail(
                        ErrorCode::BudgetExceeded,
                        json!({ "reason": "run_deadline_exceeded" }),
                    ),
                });
                return;
            }
            if cancel.is_cancelled() {
                self.emitter.emit(RunEventKind::RunCancelled);
                return;
            }
            // D24/S9: a cap already spent (including delegated expert usage from the previous
            // turn's tools) stops the run before the next provider request. R25/S11 byte caps
            // are checked at the same turn boundary.
            if let Some(stop) = spend_cap_stop(
                max_total_tokens,
                max_cost_micros,
                max_bytes_in,
                max_bytes_out,
                &usage,
                spent_micros,
                bytes_in,
                bytes_out,
            ) {
                self.stop_for_spend(stop, &usage);
                return;
            }

            // Request → Stream. A recoverable provider limit (D23/S8) is waited out inside
            // this turn when the host's retry budget covers the provider's required wait;
            // otherwise — or when the limit is not recoverable — it is a typed terminal.
            let mut stream = loop {
                // D38: the context policy is invoked before every provider request, against the
                // declared window for the effective model (a fallback switch changes the model,
                // so the window follows it). The policy only shapes the dispatched copy; the
                // persistent conversation and the audit log keep the full canonical history.
                let dispatch_base = with_system_prefix(system_prompt.as_deref(), &messages);
                let window = request
                    .context_windows
                    .tokens(&current.provider, &current.model);
                let policy: &dyn ContextPolicy = match request.context_policy_hook.as_deref() {
                    Some(hook) => hook,
                    None => match request.context_policy {
                        ContextPolicyMode::Prune => &PruneContextPolicy,
                        ContextPolicyMode::None => &NoContextPolicy,
                    },
                };
                let estimated_in = estimate_tokens(&dispatch_base);
                let context_outcome = policy.apply(&dispatch_base, window);
                let estimated_out = estimate_tokens(&context_outcome.messages);
                if window.is_some()
                    || context_outcome.removed_tool_results > 0
                    || context_outcome.removed_messages > 0
                {
                    self.session.append(SessionEntry {
                        timestamp_ms: now_ms(self.clock.as_ref()),
                        kind: SessionEntryKind::ContextPolicy {
                            policy: policy.name().to_string(),
                            window_tokens: window,
                            estimated_tokens_in: estimated_in,
                            estimated_tokens_out: estimated_out,
                            removed_tool_results: context_outcome.removed_tool_results,
                            removed_messages: context_outcome.removed_messages,
                        },
                    });
                }
                // D38: a request that still exceeds the declared window after the policy ran is
                // a typed failure *before* dispatch — never a provider-side `internal`.
                if let Some(window) = window {
                    if estimated_out > window {
                        self.emitter.emit(RunEventKind::RunFailed {
                            error: Error::with_detail(
                                ErrorCode::ContextWindowExceeded,
                                json!({
                                    "window": window,
                                    "estimated_tokens": estimated_out,
                                    "policy": policy.name(),
                                    "provider": current.provider,
                                    "model": current.model,
                                }),
                            ),
                        });
                        return;
                    }
                }
                let model_request = ModelRequest {
                    messages: context_outcome.messages,
                    tools: request.tools.clone(),
                    budget: request.budget.clone(),
                    provider_details: request.provider_details.clone(),
                    // A run streams from its boot-selected provider; a per-run override
                    // (D29) is carried as the effective selection, and an expert call overrides
                    // the model per request (D10/R31). No override keeps `None` as before —
                    // except after a fallback (D33), which must send the new model.
                    selection: turn_selection.clone(),
                };
                // R25/S11: bytes in = the serialised outgoing request messages, counted when
                // the request leaves the loop. A missing measurement fails closed.
                if max_bytes_in.is_some() {
                    match serde_json::to_string(&model_request.messages) {
                        Ok(serialized) => {
                            bytes_in = bytes_in.saturating_add(serialized.len() as u64);
                        }
                        Err(_) => {
                            self.stop_for_spend(
                                SpendStop::Unenforceable {
                                    reason: "bytes_unmeasurable",
                                    cap: "max_bytes_in",
                                    limit: max_bytes_in.unwrap_or(0),
                                },
                                &usage,
                            );
                            return;
                        }
                    }
                }
                match self.provider.stream(&model_request, cancel.clone()).await {
                    Ok(stream) => break stream,
                    Err(error) => {
                        // D33: a provider-turn failure before any neutral event can advance to
                        // the next model and retry the same turn immediately — no wait, no
                        // retry-budget spend, `turns` untouched. The D23 wait/terminal applies
                        // only on the last model (no fallback remains).
                        let limit = ProviderLimit::from_error(&error);
                        if let Some(to) = fallbacks.pop_front() {
                            let from = current.model.clone();
                            let reason = limit
                                .as_ref()
                                .map(|limit| limit.reason.clone())
                                .unwrap_or_else(|| "provider_error".to_string());
                            current = ModelSelection::new(current.provider.clone(), to.clone())
                                .with_effort(current.effort);
                            turn_selection = Some(current.clone());
                            self.emitter.emit(RunEventKind::ProviderFallback {
                                from: from.clone(),
                                to: to.clone(),
                                reason: reason.clone(),
                            });
                            self.session.append(SessionEntry {
                                timestamp_ms: now_ms(self.clock.as_ref()),
                                kind: SessionEntryKind::ProviderFallback { from, to, reason },
                            });
                            continue;
                        }
                        let Some(limit) = limit else {
                            self.emitter.emit(RunEventKind::RunFailed { error });
                            return;
                        };
                        let remaining = retry_budget_ms.saturating_sub(retry_waited_ms);
                        if !limit.recoverable || limit.required_wait_ms > remaining {
                            let detail = limit.terminal_detail(retry_waited_ms, retry_budget_ms);
                            self.emitter.emit(RunEventKind::RunFailed {
                                error: Error::with_detail(ErrorCode::ProviderLimited, detail),
                            });
                            return;
                        }

                        // The wait fits: expose the pause, record it, wait (cancellably and
                        // within the run deadline), then retry the same turn.
                        let reason = limit.reason.clone();
                        let wait_ms = limit.required_wait_ms;
                        self.emitter.emit(RunEventKind::ProviderLimited {
                            reason: reason.clone(),
                            wait_ms,
                        });
                        self.session.append(SessionEntry {
                            timestamp_ms: now_ms(self.clock.as_ref()),
                            kind: SessionEntryKind::ProviderLimited { reason, wait_ms },
                        });
                        let wait = tokio::time::sleep(Duration::from_millis(wait_ms));
                        tokio::pin!(wait);
                        let outcome = match run_deadline {
                            Some(deadline) => {
                                let deadline_wait = tokio::time::sleep_until(
                                    tokio::time::Instant::from_std(deadline),
                                );
                                tokio::pin!(deadline_wait);
                                tokio::select! {
                                    _ = &mut wait => WaitOutcome::Elapsed,
                                    _ = cancel.cancelled() => WaitOutcome::Cancelled,
                                    _ = &mut deadline_wait => WaitOutcome::Deadline,
                                }
                            }
                            None => {
                                tokio::select! {
                                    _ = &mut wait => WaitOutcome::Elapsed,
                                    _ = cancel.cancelled() => WaitOutcome::Cancelled,
                                }
                            }
                        };
                        match outcome {
                            WaitOutcome::Elapsed => {
                                retry_waited_ms = retry_waited_ms.saturating_add(wait_ms);
                                continue;
                            }
                            WaitOutcome::Cancelled => {
                                self.emitter.emit(RunEventKind::RunCancelled);
                                return;
                            }
                            WaitOutcome::Deadline => {
                                self.emitter.emit(RunEventKind::RunFailed {
                                    error: Error::with_detail(
                                        ErrorCode::BudgetExceeded,
                                        json!({ "reason": "run_deadline_exceeded" }),
                                    ),
                                });
                                return;
                            }
                        }
                    }
                }
            };

            // Stream → CompleteMessage
            let mut text = String::new();
            let mut calls: Vec<(ToolCall, Arc<dyn Tool>)> = Vec::new();
            let mut seen_ids = std::collections::HashSet::new();
            let mut stop_reason = StopReason::Completed;
            let mut provider_details = serde_json::Value::Null;
            let mut turn_usage = Usage::default();

            loop {
                let next = match run_deadline {
                    None => stream.next().await,
                    Some(deadline) => {
                        let sleep =
                            tokio::time::sleep_until(tokio::time::Instant::from_std(deadline));
                        tokio::pin!(sleep);
                        tokio::select! {
                            event = stream.next() => event,
                            _ = &mut sleep => {
                                self.emitter.emit(RunEventKind::RunFailed {
                                    error: Error::with_detail(
                                        ErrorCode::BudgetExceeded,
                                        json!({ "reason": "run_deadline_exceeded" }),
                                    ),
                                });
                                return;
                            }
                        }
                    }
                };
                let Some(event) = next else { break };
                if cancel.is_cancelled() {
                    self.emitter.emit(RunEventKind::RunCancelled);
                    return;
                }
                match event {
                    ProviderEvent::TextDelta { text: delta } => {
                        if max_bytes_out.is_some() {
                            bytes_out = bytes_out.saturating_add(delta.len() as u64);
                        }
                        text.push_str(&delta);
                        self.emitter.emit(RunEventKind::TextDelta { text: delta });
                    }
                    ProviderEvent::ToolCallStarted { call_id, tool_name } => {
                        self.emitter
                            .emit(RunEventKind::ToolCallStarted { call_id, tool_name });
                    }
                    ProviderEvent::ToolCallReady {
                        call_id,
                        tool_name,
                        arguments,
                    } => {
                        // Validate: duplicate call id (R22).
                        if !seen_ids.insert(call_id.clone()) {
                            self.emitter.emit(RunEventKind::RunFailed {
                                error: Error::with_detail(
                                    ErrorCode::ToolInvalidInput,
                                    json!({ "reason": "duplicate_call_id", "call_id": call_id.as_str() }),
                                ),
                            });
                            return;
                        }
                        // Validate: unknown tool id (R5 capability_missing). The resolved tool
                        // travels with the call, so the dispatch path never re-looks-up a
                        // catalogue entry the admission phase already resolved (R22/D17).
                        let Some(tool) = request.tools.get(&tool_name).cloned() else {
                            self.emitter.emit(RunEventKind::RunFailed {
                                error: Error::with_detail(
                                    ErrorCode::CapabilityMissing,
                                    json!({ "tool": tool_name }),
                                ),
                            });
                            return;
                        };
                        // R25/S11: bytes out = emitted text deltas plus tool-argument JSON.
                        if max_bytes_out.is_some() {
                            match serde_json::to_string(&arguments) {
                                Ok(serialized) => {
                                    bytes_out = bytes_out.saturating_add(serialized.len() as u64);
                                }
                                Err(_) => {
                                    self.stop_for_spend(
                                        SpendStop::Unenforceable {
                                            reason: "bytes_unmeasurable",
                                            cap: "max_bytes_out",
                                            limit: max_bytes_out.unwrap_or(0),
                                        },
                                        &usage,
                                    );
                                    return;
                                }
                            }
                        }
                        let call = ToolCall {
                            id: call_id.clone(),
                            name: tool_name.clone(),
                            arguments: crate::domain::tool::ToolArguments::from_json(arguments),
                        };
                        self.emitter.emit(RunEventKind::ToolCallReady {
                            call_id,
                            tool_name,
                            arguments: call.arguments.clone(),
                        });
                        calls.push((call, tool));
                    }
                    ProviderEvent::UsageUpdated { usage: reported } => {
                        turn_usage.accumulate(&reported);
                        self.emitter
                            .emit(RunEventKind::UsageUpdated { usage: reported });
                    }
                    ProviderEvent::RunEnded {
                        stop_reason: reason,
                        provider_details: details,
                    } => {
                        stop_reason = reason;
                        provider_details = details;
                        break;
                    }
                }
            }

            // A mid-stream provider failure is terminal in-band; it must fail the run, not
            // finish it with an empty answer (R20).
            if matches!(&stop_reason, StopReason::Other(reason) if reason == PROVIDER_ERROR_STOP_REASON)
            {
                let code = provider_details
                    .get("code")
                    .and_then(serde_json::Value::as_str)
                    .and_then(ErrorCode::from_code_str)
                    .unwrap_or(ErrorCode::Internal);
                self.emitter.emit(RunEventKind::RunFailed {
                    error: Error::with_detail(code, provider_details),
                });
                return;
            }

            // A cancelled turn is a cancellation, not a finished answer with a strange reason.
            if stop_reason == StopReason::Cancelled {
                self.emitter.emit(RunEventKind::RunCancelled);
                return;
            }

            // D39: each provider turn records its per-turn usage (OTel GenAI-shaped counters)
            // plus the host price estimate when the effective model is priced, so replay alone
            // reconstructs cache-hit ratio and fallback cost.
            let price_estimate = request
                .pricing
                .rates(&current.provider, &current.model)
                .map(|rates| cost_micros(&turn_usage, &rates));
            self.session.append(SessionEntry {
                timestamp_ms: now_ms(self.clock.as_ref()),
                kind: SessionEntryKind::TurnUsage {
                    turn: turns.saturating_add(1),
                    provider: current.provider.clone(),
                    model: current.model.clone(),
                    usage: turn_usage.clone(),
                    cost_micros: price_estimate,
                },
            });

            // D24/S9: validate this completed turn's usage and account for it against the host
            // price table. Missing/incomplete usage under a set cap fails closed.
            match validate_usage_report(
                &request.pricing,
                max_total_tokens,
                max_cost_micros,
                &current.provider,
                &current.model,
                &turn_usage,
            ) {
                Ok(turn_cost) => {
                    if usage_reported(&turn_usage) {
                        usage.accumulate(&turn_usage);
                    }
                    spent_micros = spent_micros.saturating_add(turn_cost);
                }
                Err(stop) => {
                    self.stop_for_spend(stop, &usage);
                    return;
                }
            }

            // CompleteMessage: no tool calls → the model produced a final answer. Its own usage
            // may cross a cap: the cap bounds further requests, and there is no further request.
            if calls.is_empty() {
                if !text.is_empty() {
                    let assistant = Message::assistant_text(text);
                    self.session.append(SessionEntry {
                        timestamp_ms: now_ms(self.clock.as_ref()),
                        kind: SessionEntryKind::Assistant(assistant.clone()),
                    });
                    messages.push(assistant);
                }
                // D30: only a clean final answer commits the session transcript, before the
                // terminal is emitted. A save failure fails the run closed so the caller knows
                // the conversation was not durably continued.
                if let Some(id) = &session_id {
                    // D40: the stored transcript is conversation-only; a pre-existing System
                    // message is normalised away on this write.
                    let stored: Vec<Message> = messages
                        .iter()
                        .filter(|message| message.role != Role::System)
                        .cloned()
                        .collect();
                    if self.conversations.save(id, &stored).is_err() {
                        self.emitter.emit(RunEventKind::RunFailed {
                            error: Error::with_detail(
                                ErrorCode::Internal,
                                json!({ "kind": "conversation_save_failed" }),
                            ),
                        });
                        return;
                    }
                }
                self.session.append(SessionEntry {
                    timestamp_ms: now_ms(self.clock.as_ref()),
                    kind: SessionEntryKind::Outcome {
                        stop_reason: stop_reason.clone(),
                        usage: usage.clone(),
                        error: None,
                    },
                });
                self.emitter.emit(RunEventKind::RunFinished {
                    outcome: RunOutcome {
                        stop_reason,
                        usage: usage.clone(),
                        turns: turns.saturating_add(1),
                        tool_calls: total_tool_calls,
                    },
                });
                return;
            }

            // D24/S9: a spent cap terminates before any further tool work or provider request;
            // the token cap is reported first when both are exceeded. R25/S11 byte caps are
            // checked here too.
            if let Some(stop) = spend_cap_stop(
                max_total_tokens,
                max_cost_micros,
                max_bytes_in,
                max_bytes_out,
                &usage,
                spent_micros,
                bytes_in,
                bytes_out,
            ) {
                self.stop_for_spend(stop, &usage);
                return;
            }

            // The model requested tools: record the assistant turn in the transcript.
            let assistant =
                Message::assistant_tool_calls(calls.iter().map(|(call, _)| call.clone()).collect());
            self.session.append(SessionEntry {
                timestamp_ms: now_ms(self.clock.as_ref()),
                kind: SessionEntryKind::Assistant(assistant.clone()),
            });
            messages.push(assistant);

            // Admission: canonicalise, authorise and resolve approvals for the **whole**
            // batch, in declared order, before executing any of it (D15). A denial, an
            // expired approval or an unresolvable resource therefore fails the run before the
            // first call has run — the fail-closed improvement the batch admits.
            if let Some(max_tool_calls) = request.budget.max_tool_calls {
                let requested = calls.len() as u64;
                if total_tool_calls.saturating_add(requested) > max_tool_calls {
                    self.emitter.emit(RunEventKind::RunFailed {
                        error: Error::new(ErrorCode::BudgetExceeded),
                    });
                    return;
                }
            }

            let mut limits = request.policy.resource_limits();
            // R25/S11: the run's subprocess rlimits ride the host-owned limits, not the policy
            // snapshot, and are handed to every process-backed tool at execution.
            limits.max_subprocess_cpu_ms = request.budget.max_subprocess_cpu_ms;
            limits.max_subprocess_memory_bytes = request.budget.max_subprocess_memory_bytes;
            let mut admitted: Vec<AdmittedCall> = Vec::with_capacity(calls.len());
            for (index, (call, tool)) in calls.iter().enumerate() {
                let tool = Arc::clone(tool);
                if cancel.is_cancelled() {
                    self.emitter.emit(RunEventKind::RunCancelled);
                    return;
                }

                // Canonicalise the resource, then authorise it (R14/R15). No path is ever
                // authorised as the model spelled it. The tool declares which argument names its
                // resource (`path` for the file and git families, `cwd` for `process.run`).
                let resource_field = tool.resource_field();
                let mut refusal = None;
                let resource = match canonical_resource(
                    self.fs.as_ref(),
                    call,
                    &request,
                    resource_field,
                )
                .await
                {
                    Ok(resource) => resource,
                    Err(error) => {
                        // A resource that cannot be resolved is a typed refusal: never a
                        // fall-through to execution, and never a silent success (R20).
                        refusal = Some(error);
                        None
                    }
                };
                let effect = tool.effect();

                // Authorise. A refused resource is already decided; it is still recorded so the
                // log shows the call was seen (R26).
                let decision = match &refusal {
                    Some(_) => PolicyDecision::Deny {
                        reason: "the resource could not be resolved".to_string(),
                    },
                    None => {
                        self.policy
                            .authorize(call, effect, resource.as_deref(), &request.policy)
                    }
                };
                self.session.append(SessionEntry {
                    timestamp_ms: now_ms(self.clock.as_ref()),
                    kind: SessionEntryKind::PolicyDecision {
                        call_id: call.id.clone(),
                        decision: decision.clone(),
                    },
                });
                match decision {
                    PolicyDecision::Allow => {}
                    PolicyDecision::Deny { .. } => {
                        // Never execute; the refusal is the call's result (R20/D22). A refusal
                        // decided earlier (an unresolvable resource) keeps its own detail and
                        // code — the policy's generic reason would erase it.
                        refusal.get_or_insert_with(|| Error::new(ErrorCode::PolicyDenied));
                    }
                    PolicyDecision::RequireApproval { reason } => {
                        let outcome = self
                            .approve(
                                &request,
                                call,
                                &reason,
                                resource.as_deref(),
                                effect,
                                &mut approval_seq,
                            )
                            .await;
                        // R26: the answer is part of the audit log, not only the question —
                        // including an `AutoApproved` host opt-in and an `Expired` fail-closed.
                        self.session.append(SessionEntry {
                            timestamp_ms: now_ms(self.clock.as_ref()),
                            kind: SessionEntryKind::ApprovalResolved {
                                call_id: call.id.clone(),
                                outcome,
                            },
                        });
                        if !outcome.allows() {
                            // Fail closed: timeout or client loss → approval_required, never an
                            // implicit yes (R20). The model sees the refusal, not a silent no.
                            let code = match outcome {
                                ApprovalOutcome::Denied => ErrorCode::PolicyDenied,
                                _ => ErrorCode::ApprovalRequired,
                            };
                            refusal = Some(Error::new(code));
                        }
                    }
                }

                admitted.push(AdmittedCall {
                    index,
                    call: with_canonical_resource(call, resource_field, resource.as_deref()),
                    tool,
                    effect,
                    resource,
                    refusal,
                });
            }

            // Execution: maximal runs of eligible reads may overlap, bounded by the
            // outstanding-call cap; every write is its own wave (R23/D15). `ToolStarted` is
            // emitted at launch, in declared order; commits happen in declared order, so the
            // recorded event and session sequences never depend on which future finishes first.
            let planned: Vec<PlannedCall> = admitted
                .iter()
                .map(|admitted| PlannedCall {
                    index: admitted.index,
                    // A refusal executes nothing, so it never needs a barrier of its own.
                    effect: if admitted.refusal.is_some() {
                        Effect::read_only()
                    } else {
                        admitted.effect
                    },
                    resource: admitted.resource.clone(),
                    idempotent: admitted.refusal.is_some() || admitted.effect.idempotent,
                })
                .collect();
            let semaphore = Arc::new(Semaphore::new(max_outstanding_calls));

            for wave in plan(&planned) {
                if cancel.is_cancelled() {
                    self.emitter.emit(RunEventKind::RunCancelled);
                    return;
                }
                let indices = match wave {
                    Wave::Concurrent(indices) => indices,
                    Wave::Solo(index) => vec![index],
                };

                // One future per call in the wave: the tool's outcome, or its admission refusal.
                type CallOutcome = (usize, Result<serde_json::Value, Error>);
                let mut outstanding = FuturesOrdered::<
                    std::pin::Pin<Box<dyn std::future::Future<Output = CallOutcome> + Send>>,
                >::new();
                for index in indices {
                    let admitted = &admitted[index];

                    if let Some(refusal) = admitted.refusal.clone() {
                        // Refused at admission: nothing runs and nothing "starts", but the
                        // call still commits a typed result the model sees (R20/D22).
                        outstanding.push_back(Box::pin(async move { (index, Err(refusal)) }));
                        continue;
                    }

                    self.emitter.emit(RunEventKind::ToolStarted {
                        call_id: admitted.call.id.clone(),
                        tool_name: admitted.call.name.clone(),
                    });

                    // Own everything the future needs: a wave's futures are independent of
                    // the loop's borrows, and nothing is emitted or appended from inside one.
                    let tool = Arc::clone(&admitted.tool);
                    let call = admitted.call.clone();
                    let limits = limits.clone();
                    let deadline = tool_deadline(request.limits.tool_deadline_ms, run_deadline);
                    let cancel = cancel.clone();
                    let semaphore = Arc::clone(&semaphore);
                    outstanding.push_back(Box::pin(async move {
                        let permit = tokio::select! {
                            permit = semaphore.acquire_owned() => permit,
                            // A wait for a permit is still cancellable: the run never hangs on
                            // a queue once its token is spent.
                            _ = cancel.cancelled() => {
                                return (index, Err(Error::new(ErrorCode::Cancelled)));
                            }
                        };
                        let _permit = match permit {
                            Ok(permit) => permit,
                            // The semaphore is never closed during a run; treating a closed one
                            // as an internal failure keeps the fail-closed shape if it ever is.
                            Err(_) => return (index, Err(Error::new(ErrorCode::Internal))),
                        };
                        let outcome =
                            execute_with_deadline(tool.as_ref(), &call, deadline, &limits, cancel)
                                .await;
                        (index, outcome)
                    }));
                }

                while let Some((index, outcome)) = outstanding.next().await {
                    let admitted = &admitted[index];
                    if cancel.is_cancelled() {
                        self.emitter.emit(RunEventKind::RunCancelled);
                        return;
                    }
                    // Cancellation stays run-level: it is the host's decision, not the model's
                    // to absorb. Everything else becomes this call's typed result (R20/D22).
                    let raw = match outcome {
                        Ok(value) => value,
                        Err(error) if error.code() == ErrorCode::Cancelled => {
                            self.emitter.emit(RunEventKind::RunCancelled);
                            return;
                        }
                        // A host budget (the run's wall clock, the batch cap) is the host's
                        // decision: it ends the run, it is not a result the model absorbs.
                        Err(error) if error.code() == ErrorCode::BudgetExceeded => {
                            self.emitter.emit(RunEventKind::RunFailed { error });
                            return;
                        }
                        Err(error) => {
                            self.commit_refusal(admitted, error, &mut messages);
                            total_tool_calls = total_tool_calls.saturating_add(1);
                            continue;
                        }
                    };

                    // Transform. A refusal never leaks raw output (R20): the refusal itself is
                    // the call's result, and the untransformed value is dropped here.
                    let output = match self.transform.transform(&raw, &admitted.call) {
                        Ok(value) => value,
                        Err(error) => {
                            self.commit_refusal(admitted, error, &mut messages);
                            total_tool_calls = total_tool_calls.saturating_add(1);
                            continue;
                        }
                    };

                    // The reserved `$meta` envelope is out-of-band accounting, never model-visible
                    // text (D16/S5): lift it into `meta`, strip it from the output, and roll an
                    // expert's provider usage into the run's totals (R25 — a parent's report must
                    // not omit delegated spend).
                    let (output, meta) = lift_meta(output);
                    if let Some(reported) = meta
                        .as_ref()
                        .and_then(|meta| meta.get("usage"))
                        .and_then(|usage| serde_json::from_value::<Usage>(usage.clone()).ok())
                    {
                        let provider = meta
                            .as_ref()
                            .and_then(|meta| meta.get("provider"))
                            .and_then(serde_json::Value::as_str)
                            .unwrap_or(current.provider.as_str());
                        let model = meta
                            .as_ref()
                            .and_then(|meta| meta.get("model"))
                            .and_then(serde_json::Value::as_str)
                            .unwrap_or(current.model.as_str());
                        match validate_usage_report(
                            &request.pricing,
                            max_total_tokens,
                            max_cost_micros,
                            provider,
                            model,
                            &reported,
                        ) {
                            Ok(cost) => {
                                if usage_reported(&reported) {
                                    usage.accumulate(&reported);
                                }
                                spent_micros = spent_micros.saturating_add(cost);
                            }
                            Err(stop) => {
                                self.stop_for_spend(stop, &usage);
                                return;
                            }
                        }
                    }

                    let result = ToolResult {
                        call_id: admitted.call.id.clone(),
                        output,
                        meta,
                    };
                    // Append (transformed result only) and account. Commit order is declared
                    // order (R26/D14), whatever the completion order was.
                    self.session.append(SessionEntry {
                        timestamp_ms: now_ms(self.clock.as_ref()),
                        kind: SessionEntryKind::ToolResult(result.clone()),
                    });
                    messages.push(Message::tool_result(result.clone()));
                    self.emitter.emit(RunEventKind::ToolFinished {
                        call_id: admitted.call.id.clone(),
                        tool_name: admitted.call.name.clone(),
                        result,
                    });
                    total_tool_calls = total_tool_calls.saturating_add(1);
                }
            }

            turns = turns.saturating_add(1);
        }
    }

    /// Terminate the run on a host spend outcome (D24/S9): a spent cap records a `spend_limit`
    /// session entry and fails with `budget_exceeded`; an unenforceable cap fails closed with
    /// `budget_unenforceable` and records no spend cap entry.
    fn stop_for_spend(&mut self, stop: SpendStop, usage: &Usage) {
        match stop {
            SpendStop::Cap { cap, limit, used } => {
                let usage_json = serde_json::to_value(usage).unwrap_or(serde_json::Value::Null);
                self.session.append(SessionEntry {
                    timestamp_ms: now_ms(self.clock.as_ref()),
                    kind: SessionEntryKind::SpendLimit {
                        cap: cap.to_string(),
                        limit,
                        used,
                        usage: usage.clone(),
                    },
                });
                self.emitter.emit(RunEventKind::RunFailed {
                    error: Error::with_detail(
                        ErrorCode::BudgetExceeded,
                        json!({
                            "cap": cap,
                            "limit": limit,
                            "used": used,
                            "usage": usage_json,
                        }),
                    ),
                });
            }
            SpendStop::Unenforceable { reason, cap, limit } => {
                self.emitter.emit(RunEventKind::RunFailed {
                    error: Error::with_detail(
                        ErrorCode::BudgetUnenforceable,
                        json!({ "reason": reason, "cap": cap, "limit": limit }),
                    ),
                });
            }
        }
    }

    /// Commit one refused call: a typed error result the model sees, an audited session entry,
    /// and the same `ToolFinished` shape an executed call produces (R20/D22).
    ///
    /// The error's code is preserved, so `policy_denied`, `approval_required`,
    /// `capability_missing`, `tool_invalid_input` and `tool_failed` stay distinguishable to the
    /// model and in the log (R5).
    fn commit_refusal(
        &mut self,
        admitted: &AdmittedCall,
        error: Error,
        messages: &mut Vec<Message>,
    ) {
        let result = ToolResult {
            call_id: admitted.call.id.clone(),
            output: json!({
                "error": {
                    "code": error.code().code(),
                    "message": error.message(),
                    "detail": error.detail(),
                }
            }),
            meta: None,
        };
        self.session.append(SessionEntry {
            timestamp_ms: now_ms(self.clock.as_ref()),
            kind: SessionEntryKind::ToolResult(result.clone()),
        });
        messages.push(Message::tool_result(result.clone()));
        self.emitter.emit(RunEventKind::ToolFinished {
            call_id: admitted.call.id.clone(),
            tool_name: admitted.call.name.clone(),
            result,
        });
    }

    /// Authorise with a bounded wait (R20). Returns `Expired` on timeout — fail closed.
    async fn approve(
        &mut self,
        request: &RunRequest,
        call: &ToolCall,
        reason: &str,
        resource: Option<&str>,
        effect: Effect,
        approval_seq: &mut u64,
    ) -> ApprovalOutcome {
        *approval_seq = approval_seq.saturating_add(1);
        let req = ApprovalRequest {
            id: ApprovalId::new(*approval_seq),
            tool_call: call.clone(),
            wait_ms: request.limits.approval_wait_ms,
            reason: reason.to_string(),
            token: self.approval.next_token(),
            // The human decides on the canonical resource and the declared effect, not on
            // the model's spelling of the path (R14/R15, R11).
            resource: resource.map(str::to_string),
            effect: Some(effect),
        };
        self.emitter.emit(RunEventKind::ApprovalRequired {
            request: req.clone(),
        });

        let wait = Duration::from_millis(request.limits.approval_wait_ms);
        let outcome = match tokio::time::timeout(wait, self.approval.request(&req)).await {
            Ok(outcome) => outcome,
            Err(_elapsed) => ApprovalOutcome::Expired,
        };
        self.emitter.emit(RunEventKind::ApprovalResolved {
            request_id: req.id,
            outcome,
        });
        outcome
    }
}

/// Split a tool's reserved `$meta` envelope from the model-visible output (D16).
///
/// A tool that needs out-of-band accounting returns `{ ...data, "$meta": {...} }`; the loop keeps
/// the data for the transcript and the envelope for `ToolResult.meta`. The key is stripped even
/// when the value is not an object, so it can never leak into the model's context; only a
/// non-null envelope is reported. A malformed `usage` block is ignored rather than guessed —
/// accounting is not a gate.
pub(crate) fn lift_meta(
    output: serde_json::Value,
) -> (serde_json::Value, Option<serde_json::Value>) {
    let serde_json::Value::Object(mut object) = output else {
        return (output, None);
    };
    match object.remove("$meta") {
        Some(meta) if !meta.is_null() => (serde_json::Value::Object(object), Some(meta)),
        _ => (serde_json::Value::Object(object), None),
    }
}

/// R14 step 2: resolve the call's resource **before** any authorisation, so the policy decides on
/// the object the facade will open and not on the string the model produced (R15). `field` is the
/// argument the tool declared as its resource domain (R12); a call without that argument is not a
/// resource operation and yields `None`.
async fn canonical_resource(
    fs: &dyn Fs,
    call: &ToolCall,
    request: &RunRequest,
    field: Option<&str>,
) -> Result<Option<String>, Error> {
    let Some(path) = field
        .and_then(|field| call.arguments.as_value().get(field))
        .and_then(|value| value.as_str())
    else {
        return Ok(None);
    };
    let canonical = fs
        .canonicalize(path, request.cwd.as_deref(), request.policy.follow_symlinks)
        .await?;
    Ok(Some(canonical))
}

/// Hand the tool the canonical resource, not the model's spelling of it: a re-resolution would
/// reopen the TOCTOU window the canonicalisation exists to close (R15).
fn with_canonical_resource(
    call: &ToolCall,
    field: Option<&str>,
    resource: Option<&str>,
) -> ToolCall {
    let (Some(field), Some(resource)) = (field, resource) else {
        return call.clone();
    };
    let mut value = call.arguments.as_value().clone();
    if let Some(object) = value.as_object_mut() {
        object.insert(field.to_string(), json!(resource));
    }
    ToolCall {
        id: call.id.clone(),
        name: call.name.clone(),
        arguments: ToolArguments::from_json(value),
    }
}

/// Run one tool call, enforcing the per-tool deadline when configured (R23). Takes owned-by-the-
/// caller values only, so a concurrent wave can hold one of these per call without borrowing the
/// loop.
/// A host-side spend termination (D24/S9).
enum SpendStop {
    /// A configured cap was reached: which cap, its limit, and the usage against it.
    Cap {
        cap: &'static str,
        limit: u64,
        used: u64,
    },
    /// The cap cannot be enforced (missing usage, or no price entry at runtime): fail closed.
    Unenforceable {
        reason: &'static str,
        cap: &'static str,
        limit: u64,
    },
}

fn usage_reported(usage: &Usage) -> bool {
    usage.input_tokens.is_some()
        || usage.output_tokens.is_some()
        || usage.reasoning_tokens.is_some()
        || usage.cache_read_tokens.is_some()
        || usage.cache_write_tokens.is_some()
}

fn token_total(usage: &Usage) -> u64 {
    usage
        .input_tokens
        .unwrap_or(0)
        .saturating_add(usage.output_tokens.unwrap_or(0))
        .saturating_add(usage.reasoning_tokens.unwrap_or(0))
}

/// The cap check itself (D24 point 3): token cap first, then cost, then the R25/S11 byte caps.
#[allow(clippy::too_many_arguments)]
fn spend_cap_stop(
    max_total_tokens: Option<u64>,
    max_cost_micros: Option<u64>,
    max_bytes_in: Option<u64>,
    max_bytes_out: Option<u64>,
    usage: &Usage,
    spent_micros: u64,
    bytes_in: u64,
    bytes_out: u64,
) -> Option<SpendStop> {
    if let Some(limit) = max_total_tokens {
        let used = token_total(usage);
        if used >= limit {
            return Some(SpendStop::Cap {
                cap: "max_total_tokens",
                limit,
                used,
            });
        }
    }
    if let Some(limit) = max_cost_micros {
        if spent_micros >= limit {
            return Some(SpendStop::Cap {
                cap: "max_cost_micros",
                limit,
                used: spent_micros,
            });
        }
    }
    if let Some(limit) = max_bytes_in {
        if bytes_in >= limit {
            return Some(SpendStop::Cap {
                cap: "max_bytes_in",
                limit,
                used: bytes_in,
            });
        }
    }
    if let Some(limit) = max_bytes_out {
        if bytes_out >= limit {
            return Some(SpendStop::Cap {
                cap: "max_bytes_out",
                limit,
                used: bytes_out,
            });
        }
    }
    None
}

/// Validate one turn's (or expert's) usage report against the configured caps and price it.
///
/// Required counters (D24 point 5): `input_tokens` and `output_tokens` whenever a cap is set,
/// plus `cache_read_tokens` / `cache_write_tokens` when the model's configured rate is non-zero.
/// Missing/incomplete usage is `budget_unenforceable`, never zero or a silent bypass.
fn validate_usage_report(
    pricing: &PricingTable,
    max_total_tokens: Option<u64>,
    max_cost_micros: Option<u64>,
    provider: &str,
    model: &str,
    report: &Usage,
) -> Result<u64, SpendStop> {
    if max_total_tokens.is_none() && max_cost_micros.is_none() {
        return Ok(0);
    }
    let missing_cap = if let Some(limit) = max_total_tokens {
        ("max_total_tokens", limit)
    } else if let Some(limit) = max_cost_micros {
        ("max_cost_micros", limit)
    } else {
        return Ok(0);
    };
    if report.input_tokens.is_none() || report.output_tokens.is_none() {
        return Err(SpendStop::Unenforceable {
            reason: "usage_unreported",
            cap: missing_cap.0,
            limit: missing_cap.1,
        });
    }
    let Some(cost_limit) = max_cost_micros else {
        return Ok(0);
    };
    let Some(rates) = pricing.rates(provider, model) else {
        return Err(SpendStop::Unenforceable {
            reason: "pricing_missing",
            cap: "max_cost_micros",
            limit: cost_limit,
        });
    };
    let missing_priced_cache_counter = (rates.cache_read > 0 && report.cache_read_tokens.is_none())
        || (rates.cache_write > 0 && report.cache_write_tokens.is_none());
    if missing_priced_cache_counter {
        return Err(SpendStop::Unenforceable {
            reason: "usage_unreported",
            cap: "max_cost_micros",
            limit: cost_limit,
        });
    }
    Ok(cost_micros(report, &rates))
}

/// How a provider-limit wait ended: elapsed (retry the turn), cancelled (host stop), or the
/// run's wall deadline expired during the wait.
enum WaitOutcome {
    Elapsed,
    Cancelled,
    Deadline,
}

/// Which budget a tool call is running against, and what to report when it expires: a tool never
/// overshoots the run it belongs to (R23), and the code names the limit that actually fired —
/// `tool_failed` for the tool's own deadline, `budget_exceeded` for the run's.
#[derive(Debug, Clone, Copy)]
struct ToolDeadline {
    limit: Duration,
    code: ErrorCode,
    reason: &'static str,
}

/// The tighter of the tool's configured deadline and the run's remaining time. A tie goes to the
/// run: the run boundary is the authority, the tool deadline is a refinement of it.
fn tool_deadline(
    configured_ms: Option<u64>,
    run_deadline: Option<Instant>,
) -> Option<ToolDeadline> {
    let configured = configured_ms.map(Duration::from_millis);
    let remaining = run_deadline.map(|deadline| deadline.saturating_duration_since(Instant::now()));
    match (configured, remaining) {
        (None, None) => None,
        (Some(limit), None) => Some(ToolDeadline {
            limit,
            code: ErrorCode::ToolFailed,
            reason: "tool_deadline_exceeded",
        }),
        (None, Some(limit)) => Some(ToolDeadline {
            limit,
            code: ErrorCode::BudgetExceeded,
            reason: "run_deadline_exceeded",
        }),
        (Some(tool), Some(run)) if run <= tool => Some(ToolDeadline {
            limit: run,
            code: ErrorCode::BudgetExceeded,
            reason: "run_deadline_exceeded",
        }),
        (Some(tool), Some(_)) => Some(ToolDeadline {
            limit: tool,
            code: ErrorCode::ToolFailed,
            reason: "tool_deadline_exceeded",
        }),
    }
}

async fn execute_with_deadline(
    tool: &dyn Tool,
    call: &ToolCall,
    deadline: Option<ToolDeadline>,
    limits: &ResourceLimits,
    cancel: CancellationToken,
) -> Result<serde_json::Value, Error> {
    match deadline {
        Some(deadline) => {
            match tokio::time::timeout(
                deadline.limit,
                tool.execute(&call.arguments, limits, cancel),
            )
            .await
            {
                Ok(result) => result,
                Err(_elapsed) => Err(Error::with_detail(
                    deadline.code,
                    json!({ "reason": deadline.reason, "call_id": call.id.as_str() }),
                )),
            }
        }
        None => tool.execute(&call.arguments, limits, cancel).await,
    }
}

/// D40: place the per-run system prompt at the front of the outgoing message list as exactly
/// one System message. A continued session's conversation messages follow unchanged.
fn with_system_prefix(system_prompt: Option<&str>, messages: &[Message]) -> Vec<Message> {
    match system_prompt {
        Some(text) if !text.is_empty() => {
            let mut out = Vec::with_capacity(messages.len() + 1);
            out.push(Message::system(text));
            out.extend(messages.iter().cloned());
            out
        }
        _ => messages.to_vec(),
    }
}

fn input_entries(messages: &[Message], clock: &dyn Clock) -> Vec<SessionEntry> {
    messages
        .iter()
        .cloned()
        .map(|message| SessionEntry {
            timestamp_ms: now_ms(clock),
            kind: SessionEntryKind::Input(message),
        })
        .collect()
}

fn now_ms(clock: &dyn Clock) -> u64 {
    clock
        .now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lift_meta_strips_the_envelope_from_the_model_visible_output() {
        let (output, meta) = lift_meta(json!({
            "answer": "done",
            "$meta": { "usage": { "input_tokens": 5 } },
        }));
        assert_eq!(output, json!({ "answer": "done" }));
        assert_eq!(meta, Some(json!({ "usage": { "input_tokens": 5 } })));
    }

    #[test]
    fn lift_meta_leaves_plain_output_alone() {
        let (output, meta) = lift_meta(json!({ "path": "/tmp/x" }));
        assert_eq!(output, json!({ "path": "/tmp/x" }));
        assert_eq!(meta, None);
    }

    #[test]
    fn lift_meta_strips_a_non_object_envelope_so_it_can_never_leak() {
        let (output, meta) = lift_meta(json!({ "answer": "done", "$meta": null }));
        assert_eq!(output, json!({ "answer": "done" }));
        assert_eq!(meta, None);
    }

    #[test]
    fn lift_meta_ignores_non_object_output() {
        let (output, meta) = lift_meta(json!("plain text"));
        assert_eq!(output, json!("plain text"));
        assert_eq!(meta, None);
    }

    // --- D33: model fallback chain ---------------------------------------

    use std::collections::VecDeque;
    use std::pin::Pin;
    use std::sync::{Arc, Mutex};

    use crate::components::conversation::MemoryConversation;
    use crate::components::session::MemorySession;
    use crate::contracts::approval::ApprovalSource;
    use crate::contracts::clock::Clock;
    use crate::contracts::conversation::ConversationStore;
    use crate::contracts::policy::Policy;
    use crate::contracts::provider::{ProviderIdentity, ProviderStream};
    use crate::contracts::run_service::RunService;
    use crate::contracts::session::SessionStore;
    use crate::contracts::tool::ToolCatalog;
    use crate::contracts::transform::Transform;
    use crate::domain::approval::ApprovalOutcome;
    use crate::domain::budget::Budget;
    use crate::domain::config::Limits;
    use crate::domain::policy::PolicySnapshot;
    use crate::domain::pricing::{PriceRates, PricingTable};
    use crate::domain::usage::Usage;
    use crate::testsupport::{
        catalog, FakeApprovalSource, FakeClock, FakeFs, FakePolicy, FakeProvider, FakeTool,
        FakeTransform,
    };

    /// A provider whose `stream` pops the next scripted outcome: `Err` (a pre-event provider
    /// failure, the D23/D33 seam) or `Ok` (a turn of neutral events).
    struct ScriptedProvider {
        turns: Mutex<VecDeque<Result<Vec<ProviderEvent>, Error>>>,
    }

    impl ScriptedProvider {
        fn new() -> Self {
            Self {
                turns: Mutex::new(VecDeque::new()),
            }
        }

        fn fail(self, error: Error) -> Self {
            self.turns
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .push_back(Err(error));
            self
        }

        fn turn(self, events: Vec<ProviderEvent>) -> Self {
            self.turns
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .push_back(Ok(events));
            self
        }
    }

    impl Provider for ScriptedProvider {
        fn stream<'a>(
            &'a self,
            _request: &'a ModelRequest,
            _cancel: tokio_util::sync::CancellationToken,
        ) -> Pin<Box<dyn std::future::Future<Output = Result<ProviderStream, Error>> + Send + 'a>>
        {
            Box::pin(async move {
                let next = self
                    .turns
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .pop_front()
                    .unwrap_or_else(|| Ok(vec![FakeProvider::ev_ended(StopReason::Completed)]));
                match next {
                    Err(error) => Err(error),
                    Ok(events) => {
                        Ok(Box::pin(futures_util::stream::iter(events)) as ProviderStream)
                    }
                }
            })
        }

        fn provider_identity(&self) -> ProviderIdentity {
            ProviderIdentity {
                provider: "fake".to_string(),
                model: "fake-model".to_string(),
            }
        }
    }

    fn fallback_loop(provider: ScriptedProvider) -> RunLoop {
        RunLoop::new(
            Arc::new(provider),
            Arc::new(FakePolicy::allow()) as Arc<dyn Policy>,
            Arc::new(FakeTransform::identity()) as Arc<dyn Transform>,
            Arc::new(FakeApprovalSource::answer(ApprovalOutcome::Approved))
                as Arc<dyn ApprovalSource>,
            Arc::new(FakeClock::at_unix_ms(0)) as Arc<dyn Clock>,
            Arc::new(MemorySession::default()) as Arc<dyn SessionStore>,
            Arc::new(MemoryConversation::default()) as Arc<dyn ConversationStore>,
            Arc::new(FakeFs) as Arc<dyn crate::contracts::fs::Fs>,
        )
    }

    fn fallback_request(tools: ToolCatalog, fallbacks: Vec<String>) -> RunRequest {
        RunRequest {
            run_id: "test-run".to_string(),
            messages: vec![Message::user("hi")],
            tools,
            policy: PolicySnapshot::default(),
            budget: Budget::default(),
            limits: Limits::default(),
            pricing: PricingTable::default(),
            provider_details: json!({}),
            cwd: None,
            model: None,
            provider: None,
            effort: None,
            session_id: None,
            fallback_models: fallbacks,
            system_prompt: None,
            context_policy: Default::default(),
            context_windows: Default::default(),
            context_policy_hook: None,
        }
    }

    fn usage(input: u64, output: u64) -> Usage {
        Usage {
            input_tokens: Some(input),
            output_tokens: Some(output),
            reasoning_tokens: None,
            cache_read_tokens: None,
            cache_write_tokens: None,
            details: json!({}),
        }
    }

    fn limit(reason: &str, recoverable: bool, wait_ms: u64) -> Error {
        ProviderLimit {
            reason: reason.to_string(),
            recoverable,
            required_wait_ms: wait_ms,
            provider: json!(null),
        }
        .to_error()
    }

    fn fallback_events(events: &[RunEvent]) -> Vec<(String, String, String)> {
        events
            .iter()
            .filter_map(|event| match &event.kind {
                RunEventKind::ProviderFallback { from, to, reason } => {
                    Some((from.clone(), to.clone(), reason.clone()))
                }
                _ => None,
            })
            .collect()
    }

    #[tokio::test]
    async fn a_pre_event_limit_switches_to_the_fallback_model_without_waiting() {
        // Retry-After is 60 s: if the loop waited instead of switching the run would not finish.
        let provider = ScriptedProvider::new()
            .fail(limit("rate_limited", true, 60_000))
            .turn(vec![
                FakeProvider::ev_text("recovered"),
                FakeProvider::ev_ended(StopReason::Completed),
            ]);
        let loop_ = fallback_loop(provider);
        let mut request = fallback_request(ToolCatalog::new(), vec!["alt-model".to_string()]);
        request.limits = Limits {
            provider_retry_budget_ms: 0,
            ..Limits::default()
        };
        let events = loop_
            .run(request, tokio_util::sync::CancellationToken::new())
            .collect::<Vec<_>>()
            .await;

        assert_eq!(
            fallback_events(&events),
            vec![(
                "fake-model".to_string(),
                "alt-model".to_string(),
                "rate_limited".to_string()
            )]
        );
        assert!(
            events
                .iter()
                .all(|event| !matches!(event.kind, RunEventKind::ProviderLimited { .. })),
            "a fallback switch never waits: {events:?}"
        );
        assert!(
            matches!(
                events.last().map(|event| &event.kind),
                Some(RunEventKind::RunFinished { .. })
            ),
            "the fallback model's answer finishes the run: {events:?}"
        );
    }

    #[tokio::test]
    async fn the_retry_budget_applies_only_on_the_last_model() {
        // Budget 1 ms; each limit wants 1 ms. The fallback must not consume the budget, so the
        // wait happens only once — on the last model — and the third turn succeeds.
        let provider = ScriptedProvider::new()
            .fail(limit("rate_limited", true, 1))
            .fail(limit("rate_limited", true, 1))
            .turn(vec![
                FakeProvider::ev_text("done"),
                FakeProvider::ev_ended(StopReason::Completed),
            ]);
        let loop_ = fallback_loop(provider);
        let mut request = fallback_request(ToolCatalog::new(), vec!["alt-model".to_string()]);
        request.limits = Limits {
            provider_retry_budget_ms: 1,
            ..Limits::default()
        };
        let events = loop_
            .run(request, tokio_util::sync::CancellationToken::new())
            .collect::<Vec<_>>()
            .await;

        assert_eq!(fallback_events(&events).len(), 1, "one switch: {events:?}");
        let waits = events
            .iter()
            .filter(|event| matches!(event.kind, RunEventKind::ProviderLimited { .. }))
            .count();
        assert_eq!(
            waits, 1,
            "the wait happens only on the last model: {events:?}"
        );
        assert!(
            matches!(
                events.last().map(|event| &event.kind),
                Some(RunEventKind::RunFinished { .. })
            ),
            "the run recovers on the last model: {events:?}"
        );
    }

    #[tokio::test]
    async fn an_exhausted_chain_terminates_provider_limited_after_one_switch() {
        let provider = ScriptedProvider::new()
            .fail(limit("rate_limited", true, 1))
            .fail(limit("rate_limited", true, 1));
        let loop_ = fallback_loop(provider);
        let mut request = fallback_request(ToolCatalog::new(), vec!["alt-model".to_string()]);
        request.limits = Limits {
            provider_retry_budget_ms: 0,
            ..Limits::default()
        };
        let events = loop_
            .run(request, tokio_util::sync::CancellationToken::new())
            .collect::<Vec<_>>()
            .await;

        assert_eq!(
            fallback_events(&events).len(),
            1,
            "exactly one switch: {events:?}"
        );
        match events.last().map(|event| &event.kind) {
            Some(RunEventKind::RunFailed { error }) => {
                assert_eq!(error.code(), ErrorCode::ProviderLimited);
            }
            other => panic!("expected a provider_limited terminal, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn a_non_limit_failure_maps_to_reason_provider_error() {
        let provider = ScriptedProvider::new()
            .fail(Error::with_detail(
                ErrorCode::Internal,
                json!({ "reason": "provider_connect" }),
            ))
            .turn(vec![
                FakeProvider::ev_text("recovered"),
                FakeProvider::ev_ended(StopReason::Completed),
            ]);
        let loop_ = fallback_loop(provider);
        let events = loop_
            .run(
                fallback_request(ToolCatalog::new(), vec!["alt-model".to_string()]),
                tokio_util::sync::CancellationToken::new(),
            )
            .collect::<Vec<_>>()
            .await;

        assert_eq!(
            fallback_events(&events),
            vec![(
                "fake-model".to_string(),
                "alt-model".to_string(),
                "provider_error".to_string()
            )]
        );
    }

    #[tokio::test]
    async fn an_unrecoverable_quota_carries_its_limit_reason() {
        let provider = ScriptedProvider::new()
            .fail(limit("insufficient_credits", false, 1_000))
            .turn(vec![
                FakeProvider::ev_text("recovered"),
                FakeProvider::ev_ended(StopReason::Completed),
            ]);
        let loop_ = fallback_loop(provider);
        let events = loop_
            .run(
                fallback_request(ToolCatalog::new(), vec!["alt-model".to_string()]),
                tokio_util::sync::CancellationToken::new(),
            )
            .collect::<Vec<_>>()
            .await;

        assert_eq!(
            fallback_events(&events),
            vec![(
                "fake-model".to_string(),
                "alt-model".to_string(),
                "insufficient_credits".to_string()
            )]
        );
    }

    #[tokio::test]
    async fn pricing_after_a_switch_uses_the_fallback_models_rates() {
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
        let provider = ScriptedProvider::new()
            .fail(limit("rate_limited", true, 60_000))
            .turn(vec![
                ProviderEvent::UsageUpdated {
                    usage: usage(30, 5),
                },
                FakeProvider::ev_ready("c1", "echo", json!({})),
                FakeProvider::ev_ended(StopReason::ToolCall),
            ]);
        let loop_ = fallback_loop(provider);
        let mut request = fallback_request(
            catalog(vec![FakeTool::new("echo")]),
            vec!["alt-model".to_string()],
        );
        request.limits = Limits {
            max_cost_micros: Some(40),
            ..Limits::default()
        };
        request.pricing = pricing;
        let events = loop_
            .run(request, tokio_util::sync::CancellationToken::new())
            .collect::<Vec<_>>()
            .await;

        assert_eq!(fallback_events(&events).len(), 1, "one switch: {events:?}");
        match events.last().map(|event| &event.kind) {
            Some(RunEventKind::RunFailed { error }) => {
                assert_eq!(error.code(), ErrorCode::BudgetExceeded);
                assert_eq!(error.detail().unwrap()["cap"], "max_cost_micros");
                assert_eq!(
                    error.detail().unwrap()["used"],
                    40,
                    "cost at the switched model's rates"
                );
            }
            other => panic!("expected a budget terminal, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn a_mid_stream_provider_error_does_not_fall_back() {
        use crate::domain::event::PROVIDER_ERROR_STOP_REASON;

        let provider = ScriptedProvider::new().turn(vec![
            FakeProvider::ev_text("partial"),
            ProviderEvent::RunEnded {
                stop_reason: StopReason::Other(PROVIDER_ERROR_STOP_REASON.to_string()),
                provider_details: json!({ "reason": "provider_stream" }),
            },
        ]);
        let loop_ = fallback_loop(provider);
        let events = loop_
            .run(
                fallback_request(ToolCatalog::new(), vec!["alt-model".to_string()]),
                tokio_util::sync::CancellationToken::new(),
            )
            .collect::<Vec<_>>()
            .await;

        assert!(
            fallback_events(&events).is_empty(),
            "a mid-stream in-band provider error keeps the internal terminal: {events:?}"
        );
        match events.last().map(|event| &event.kind) {
            Some(RunEventKind::RunFailed { error }) => {
                assert_eq!(error.code(), ErrorCode::Internal);
            }
            other => panic!("expected an internal terminal, got {other:?}"),
        }
    }
}
