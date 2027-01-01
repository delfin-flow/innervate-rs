//! The deterministic demo provider + tool catalogue (note 03's stand-in for the `genai`
//! adapter and the concrete tool set, which land in note 04).
//!
//! These are **not** the production capabilities: they exist so the daemon and the
//! black-box suite have deterministic ground truth with no live model, no keys and no
//! network. They are registered in `boot.rs` only when no real provider is configured, and
//! are documented as the note-03 provider.
//!
//! `unsafe` is confined to the `spawn` test double's process-group kill (`libc::kill`).
#![allow(unsafe_code)]

use std::future::Future;
use std::pin::Pin;

use futures_util::stream;
use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;

use crate::contracts::policy::Policy;
use crate::contracts::provider::{Provider, ProviderEvent, ProviderIdentity, ProviderStream};
use crate::contracts::transform::Transform;
use crate::domain::effect::Effect;
use crate::domain::error::Error;
use crate::domain::event::StopReason;
use crate::domain::message::MessageContent;
use crate::domain::policy::{PolicyDecision, PolicySnapshot};
use crate::domain::request::ModelRequest;

#[cfg(feature = "demo")]
use crate::contracts::tool::Tool;
#[cfg(feature = "demo")]
use crate::contracts::tool::ToolCatalog;
#[cfg(feature = "demo")]
use crate::domain::error::ErrorCode;
#[cfg(feature = "demo")]
use crate::domain::tool::{ToolArguments, ToolId};
#[cfg(feature = "demo")]
use std::sync::Arc;

// ---------------------------------------------------------------------------
// DemoProvider — a deterministic, prompt-driven script.
// ---------------------------------------------------------------------------

/// A deterministic provider: the last user message is a script.
///
/// Grammar (documented in the README):
/// - `TEXT <s>`            → one `TextDelta(s)`, then `RunEnded(Completed)`.
/// - `TOOL <name> <json>`  → `ToolCallStarted` + `ToolCallReady` for `<name>`, then
///   `RunEnded(ToolCall)`; the following turn (after the tool result) emits
///   `TextDelta("done")` + `RunEnded(Completed)`.
/// - `TOOLS <json array>`  → one turn declaring several calls at once: each entry is
///   `{"name": <string>, "arguments": <object>}`, emitted in array order with unique ids
///   (`demo-<index>-<name>`), then `RunEnded(ToolCall)`. This is the scripted multi-call shape
///   the run loop's bounded fan-out is exercised with.
/// - anything else         → `TextDelta("demo")`, then `RunEnded(Completed)`.
pub struct DemoProvider;

impl Provider for DemoProvider {
    fn stream<'a>(
        &'a self,
        request: &'a ModelRequest,
        _cancel: CancellationToken,
    ) -> Pin<Box<dyn Future<Output = Result<ProviderStream, Error>> + Send + 'a>> {
        Box::pin(async move {
            let events = script(request);
            Ok(Box::pin(stream::iter(events)) as ProviderStream)
        })
    }

    fn provider_identity(&self) -> ProviderIdentity {
        ProviderIdentity {
            provider: "demo".to_string(),
            model: "demo-model".to_string(),
        }
    }
}

fn script(request: &ModelRequest) -> Vec<ProviderEvent> {
    // A follow-up turn (after a tool result) always ends the run.
    let has_tool_result = request
        .messages
        .iter()
        .any(|m| matches!(m.content, MessageContent::ToolResult(_)));
    if has_tool_result {
        return vec![
            ProviderEvent::TextDelta {
                text: "done".to_string(),
            },
            ProviderEvent::RunEnded {
                stop_reason: StopReason::Completed,
                provider_details: json!({}),
            },
        ];
    }

    let directive = request
        .messages
        .iter()
        .rev()
        .find_map(|m| match &m.content {
            MessageContent::Text { text } => Some(text.clone()),
            _ => None,
        })
        .unwrap_or_default();

    if let Some(rest) = directive.strip_prefix("TEXT ") {
        return vec![
            ProviderEvent::TextDelta {
                text: rest.to_string(),
            },
            ProviderEvent::RunEnded {
                stop_reason: StopReason::Completed,
                provider_details: json!({}),
            },
        ];
    }

    #[cfg(feature = "demo")]
    if let Some(rest) = directive.strip_prefix("TOOLS ") {
        // A multi-call turn: declared order is the array order, ids are unique per position.
        let entries: Vec<Value> = serde_json::from_str(rest).unwrap_or_default();
        let calls: Vec<(String, Value)> = entries
            .into_iter()
            .filter_map(|entry| {
                let name = entry.get("name")?.as_str()?.to_string();
                let arguments = entry.get("arguments").cloned().unwrap_or_else(|| json!({}));
                Some((name, arguments))
            })
            .collect();
        if calls.is_empty() {
            return vec![
                ProviderEvent::TextDelta {
                    text: "demo".to_string(),
                },
                ProviderEvent::RunEnded {
                    stop_reason: StopReason::Completed,
                    provider_details: json!({}),
                },
            ];
        }
        let mut events = Vec::with_capacity(calls.len() * 2 + 1);
        for (index, (name, arguments)) in calls.into_iter().enumerate() {
            let id = format!("demo-{index}-{name}");
            events.push(ProviderEvent::ToolCallStarted {
                call_id: ToolId::new(id.clone()),
                tool_name: name.clone(),
            });
            events.push(ProviderEvent::ToolCallReady {
                call_id: ToolId::new(id),
                tool_name: name,
                arguments,
            });
        }
        events.push(ProviderEvent::RunEnded {
            stop_reason: StopReason::ToolCall,
            provider_details: json!({}),
        });
        return events;
    }

    #[cfg(feature = "demo")]
    if let Some(rest) = directive.strip_prefix("TOOL ") {
        let (name, args) = rest.split_once(' ').unwrap_or((rest, "{}"));
        let arguments: Value = serde_json::from_str(args).unwrap_or_else(|_| json!({}));
        let id = format!("demo-{name}");
        return vec![
            ProviderEvent::ToolCallStarted {
                call_id: ToolId::new(id.clone()),
                tool_name: name.to_string(),
            },
            ProviderEvent::ToolCallReady {
                call_id: ToolId::new(id),
                tool_name: name.to_string(),
                arguments,
            },
            ProviderEvent::RunEnded {
                stop_reason: StopReason::ToolCall,
                provider_details: json!({}),
            },
        ];
    }

    vec![
        ProviderEvent::TextDelta {
            text: "demo".to_string(),
        },
        ProviderEvent::RunEnded {
            stop_reason: StopReason::Completed,
            provider_details: json!({}),
        },
    ]
}

// ---------------------------------------------------------------------------
// SnapshotPolicy — the run's host-owned snapshot decides (R13).
// ---------------------------------------------------------------------------

/// A policy engine that evaluates the run's immutable [`PolicySnapshot`]: not-allowed →
/// deny, approval-required → require approval, else allow (R5's five states stay distinct).
pub struct SnapshotPolicy;

impl Policy for SnapshotPolicy {
    fn authorize(
        &self,
        call: &crate::domain::tool::ToolCall,
        effect: Effect,
        resource: Option<&str>,
        snapshot: &PolicySnapshot,
    ) -> PolicyDecision {
        PolicyDecision::authorize_call(snapshot, call, effect, resource)
    }
}

// ---------------------------------------------------------------------------
// DemoTransform — identity, except the `secret` tool is redacted (R14/R15).
// ---------------------------------------------------------------------------

/// Redacts the `secret` tool's output to a canonical form; everything else passes through.
/// This exercises the redaction guarantee without inventing a real `fs.*` tool (note 04).
pub struct DemoTransform;

impl Transform for DemoTransform {
    fn transform(&self, raw: &Value, call: &crate::domain::tool::ToolCall) -> Result<Value, Error> {
        if call.name == "secret" {
            return Ok(json!({ "redacted": true }));
        }
        Ok(raw.clone())
    }
}

// ---------------------------------------------------------------------------
// Demo tools — the note-03 catalogue (test doubles, not shipped capabilities).
// ---------------------------------------------------------------------------

/// Build the demo catalogue the daemon exposes to the model.
#[cfg(feature = "demo")]
mod demo_tools {
    use super::*;

    /// Build the demo catalogue the daemon exposes to the model.
    pub fn demo_catalog() -> ToolCatalog {
        ToolCatalog::new()
            .with(Arc::new(EchoTool::new()) as Arc<dyn Tool>)
            .with(Arc::new(SecretTool::new()) as Arc<dyn Tool>)
            .with(Arc::new(SlowTool::new()) as Arc<dyn Tool>)
            .with(Arc::new(SpawnTool::new()) as Arc<dyn Tool>)
    }

    struct EchoTool {
        id: ToolId,
    }
    struct SecretTool {
        id: ToolId,
    }
    struct SlowTool {
        id: ToolId,
    }
    struct SpawnTool {
        id: ToolId,
    }

    impl EchoTool {
        fn new() -> Self {
            Self {
                id: ToolId::new("demo.echo"),
            }
        }
    }

    impl SecretTool {
        fn new() -> Self {
            Self {
                id: ToolId::new("demo.secret"),
            }
        }
    }

    impl SlowTool {
        fn new() -> Self {
            Self {
                id: ToolId::new("demo.slow"),
            }
        }
    }

    impl SpawnTool {
        fn new() -> Self {
            Self {
                id: ToolId::new("demo.spawn"),
            }
        }
    }

    fn read_only_object_schema(props: Value) -> Value {
        json!({ "type": "object", "properties": props })
    }

    impl Tool for EchoTool {
        fn id(&self) -> &ToolId {
            &self.id
        }
        fn name(&self) -> &str {
            "echo"
        }
        fn description(&self) -> &str {
            "demo tool: echo the `msg` argument back (note-03 stand-in)"
        }
        fn effect(&self) -> Effect {
            Effect::read_only()
        }
        fn input_schema(&self) -> Value {
            read_only_object_schema(json!({ "msg": { "type": "string" } }))
        }
        fn execute<'a>(
            &'a self,
            args: &'a ToolArguments,
            _limits: &crate::domain::policy::ResourceLimits,
            _cancel: CancellationToken,
        ) -> Pin<Box<dyn Future<Output = Result<Value, Error>> + Send + 'a>> {
            Box::pin(async move {
                let msg = args.as_value().get("msg").cloned().unwrap_or(json!(null));
                Ok(json!({ "echo": msg }))
            })
        }
    }

    impl Tool for SecretTool {
        fn id(&self) -> &ToolId {
            &self.id
        }
        fn name(&self) -> &str {
            "secret"
        }
        fn description(&self) -> &str {
            "demo tool: returns a secret value the transform must redact (note-03 stand-in)"
        }
        fn effect(&self) -> Effect {
            Effect::read_only()
        }
        fn input_schema(&self) -> Value {
            read_only_object_schema(json!({}))
        }
        fn execute<'a>(
            &'a self,
            _args: &'a ToolArguments,
            _limits: &crate::domain::policy::ResourceLimits,
            _cancel: CancellationToken,
        ) -> Pin<Box<dyn Future<Output = Result<Value, Error>> + Send + 'a>> {
            Box::pin(async move { Ok(json!({ "secret": "s3cr3t-value-never-leak" })) })
        }
    }

    impl Tool for SlowTool {
        fn id(&self) -> &ToolId {
            &self.id
        }
        fn name(&self) -> &str {
            "slow"
        }
        fn description(&self) -> &str {
            "demo tool: sleep `ms` milliseconds, then return (note-03 stand-in)"
        }
        fn effect(&self) -> Effect {
            Effect::read_only()
        }
        fn input_schema(&self) -> Value {
            read_only_object_schema(json!({ "ms": { "type": "number" } }))
        }
        fn execute<'a>(
            &'a self,
            args: &'a ToolArguments,
            _limits: &crate::domain::policy::ResourceLimits,
            cancel: CancellationToken,
        ) -> Pin<Box<dyn Future<Output = Result<Value, Error>> + Send + 'a>> {
            Box::pin(async move {
                let ms = args
                    .as_value()
                    .get("ms")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0);
                tokio::select! {
                    _ = tokio::time::sleep(std::time::Duration::from_millis(ms)) => {
                        Ok(json!({ "slept": ms }))
                    }
                    _ = cancel.cancelled() => Err(Error::new(ErrorCode::Cancelled)),
                }
            })
        }
    }

    impl Tool for SpawnTool {
        fn id(&self) -> &ToolId {
            &self.id
        }
        fn name(&self) -> &str {
            "spawn"
        }
        fn description(&self) -> &str {
            "demo tool: spawn a child that spawns a grandchild, writing the grandchild pid to \
         `pid_file`; on cancel, kills the whole process group (note-03 stand-in)"
        }
        fn effect(&self) -> Effect {
            Effect::write()
        }
        fn input_schema(&self) -> Value {
            read_only_object_schema(json!({ "pid_file": { "type": "string" } }))
        }
        fn execute<'a>(
            &'a self,
            args: &'a ToolArguments,
            _limits: &crate::domain::policy::ResourceLimits,
            cancel: CancellationToken,
        ) -> Pin<Box<dyn Future<Output = Result<Value, Error>> + Send + 'a>> {
            Box::pin(async move {
                let pid_file = args
                    .as_value()
                    .get("pid_file")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| {
                        Error::with_detail(
                            ErrorCode::ToolInvalidInput,
                            json!({ "reason": "missing pid_file" }),
                        )
                    })?
                    .to_string();

                let mut cmd = tokio::process::Command::new("sh");
                cmd.arg("-c")
                    .arg(format!("sleep 100 & echo $! > \"{pid_file}\"; wait"));
                cmd.process_group(0);
                cmd.stdin(std::process::Stdio::null());
                cmd.stdout(std::process::Stdio::null());
                cmd.stderr(std::process::Stdio::null());

                let mut child = cmd.spawn().map_err(|e| {
                    Error::with_detail(
                        ErrorCode::ToolFailed,
                        json!({ "reason": "spawn_failed", "error": e.to_string() }),
                    )
                })?;
                let pid = child.id().ok_or_else(|| {
                    Error::with_detail(ErrorCode::ToolFailed, json!({ "reason": "no_pid" }))
                })?;

                let kill_group = async {
                    cancel.cancelled().await;
                    // Kill the whole process group (the grandchild included) — R16's process-
                    // group termination, exercised here by a test double.
                    unsafe {
                        libc::kill(-(pid as libc::pid_t), libc::SIGKILL);
                    }
                };

                tokio::select! {
                    status = child.wait() => {
                        match status {
                            Ok(_) => Ok(json!({ "spawned": true })),
                            Err(e) => Err(Error::with_detail(
                                ErrorCode::ToolFailed,
                                json!({ "reason": "wait_failed", "error": e.to_string() }),
                            )),
                        }
                    }
                    _ = kill_group => {
                        let _ = child.wait().await;
                        Err(Error::new(ErrorCode::Cancelled))
                    }
                }
            })
        }
    }
}

#[cfg(feature = "demo")]
pub use demo_tools::demo_catalog;
