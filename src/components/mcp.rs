//! The MCP edge adapter (R19/D28): import external MCP tools as ordinary [`Tool`]s.
//!
//! The loop, contracts and domain stay MCP-free: every imported capability is a `Tool` with the
//! `mcp.<server>.<tool>` name and the conservative effect declaration. The adapter owns the child
//! process (spawned directly, never through a shell), performs the stdio `initialize` +
//! `tools/list` handshake at boot, sends `tools/call` per execution, and kills/reaps every child
//! on shutdown. A server that fails to start, list, or dies is reported through the diagnostics
//! contract and contributes no tools — never a daemon crash (D17).

use std::collections::HashMap;
use std::future::Future;
use std::io::{BufRead, BufReader, Write};
use std::pin::Pin;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;

use crate::contracts::config::McpServerConfig;
use crate::contracts::diagnostics::{Diagnostic, Diagnostics};
use crate::contracts::tool::Tool;
use crate::domain::effect::{Effect, EffectClass};
use crate::domain::error::{Error, ErrorCode};
use crate::domain::policy::ResourceLimits;
use crate::domain::tool::{ToolArguments, ToolId};

/// How long the boot handshake may take per server before it is treated as failed (D17: a
/// broken server never blocks the daemon from serving).
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);

/// What the reader thread delivers to one waiting request.
#[derive(Debug, Clone)]
enum ReaderEvent {
    Response(Value),
    Closed(String),
}

/// The response sink a pending request registered (sync at boot, async during a run).
enum ReplySender {
    Async(tokio::sync::oneshot::Sender<ReaderEvent>),
    Sync(std::sync::mpsc::Sender<ReaderEvent>),
}

struct Pending {
    sender: ReplySender,
}

/// Removes a pending waiter when its future is dropped (a tool deadline or run cancellation
/// dropping the execution future), so a silent server cannot leak map entries.
struct PendingCleanup<'a> {
    shared: &'a Shared,
    id: u64,
}

impl Drop for PendingCleanup<'_> {
    fn drop(&mut self) {
        self.shared
            .pending
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(&self.id);
    }
}

impl Pending {
    fn deliver(self, event: ReaderEvent) {
        match self.sender {
            ReplySender::Async(tx) => {
                let _ = tx.send(event);
            }
            ReplySender::Sync(tx) => {
                let _ = tx.send(event);
            }
        }
    }
}

/// Shared between the connection and its stdout reader thread.
struct Shared {
    pending: Mutex<HashMap<u64, Pending>>,
    closed: Mutex<Option<String>>,
    next_id: AtomicU64,
}

impl Shared {
    fn new() -> Self {
        Self {
            pending: Mutex::new(HashMap::new()),
            closed: Mutex::new(None),
            next_id: AtomicU64::new(1),
        }
    }

    fn next_id(&self) -> u64 {
        self.next_id.fetch_add(1, Ordering::Relaxed)
    }

    fn deliver(&self, id: u64, event: ReaderEvent) {
        let pending = self
            .pending
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(&id);
        if let Some(pending) = pending {
            pending.deliver(event);
        }
    }

    /// Mark the connection closed and fail every request still waiting. The first reason wins,
    /// so a later EOF after an explicit kill does not overwrite the useful diagnostic.
    fn close(&self, reason: String) {
        {
            let mut closed = self
                .closed
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if closed.is_none() {
                *closed = Some(reason.clone());
            }
        }
        let drained: Vec<Pending> = self
            .pending
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .drain()
            .map(|(_, pending)| pending)
            .collect();
        for pending in drained {
            pending.deliver(ReaderEvent::Closed(reason.clone()));
        }
    }

    fn closed_reason(&self) -> Option<String> {
        self.closed
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }
}

/// One live stdio MCP server connection. The adapter owns the child: shutdown closes stdin,
/// kills the process if it is still alive, reaps it, and joins the stdout reader thread.
pub struct McpConnection {
    shared: Arc<Shared>,
    child: Mutex<Option<Child>>,
    stdin: Mutex<Option<ChildStdin>>,
    reader: Mutex<Option<JoinHandle<()>>>,
}

impl McpConnection {
    fn spawn(server: &McpServerConfig) -> Result<Arc<Self>, String> {
        let mut command = Command::new(&server.command);
        command.args(&server.args);
        // Direct argv execution: no shell parses the command or its arguments (R16/D28).
        command.env_clear();
        command.envs(scrubbed_child_env());
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut child = command.spawn().map_err(|error| {
            format!(
                "server `{}` could not start ({}): {error}",
                server.name, server.command
            )
        })?;
        let Some(stdin) = child.stdin.take() else {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!("server `{}` has no stdin pipe", server.name));
        };
        let Some(stdout) = child.stdout.take() else {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!("server `{}` has no stdout pipe", server.name));
        };

        let shared = Arc::new(Shared::new());
        let reader_shared = Arc::clone(&shared);
        let reader = std::thread::spawn(move || read_responses(stdout, reader_shared));
        Ok(Arc::new(Self {
            shared,
            child: Mutex::new(Some(child)),
            stdin: Mutex::new(Some(stdin)),
            reader: Mutex::new(Some(reader)),
        }))
    }

    fn send_line(&self, line: &str) -> Result<(), String> {
        if let Some(reason) = self.shared.closed_reason() {
            return Err(reason);
        }
        let mut guard = self
            .stdin
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let Some(writer) = guard.as_mut() else {
            return Err("MCP server stdin is closed".to_string());
        };
        match writer
            .write_all(line.as_bytes())
            .and_then(|()| writer.flush())
        {
            Ok(()) => Ok(()),
            Err(error) => {
                let reason = format!("cannot write to MCP server: {error}");
                drop(guard);
                self.shared.close(reason.clone());
                Err(reason)
            }
        }
    }

    fn send_request(&self, id: u64, method: &str, params: Value) -> Result<(), String> {
        let message = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        });
        self.send_line(&format!("{}\n", message))
    }

    fn send_notification(&self, method: &str, params: Value) -> Result<(), String> {
        let message = json!({
            "jsonrpc": "2.0",
            "method": method,
            "params": params,
        });
        self.send_line(&format!("{}\n", message))
    }

    /// One synchronous request, used only during the boot handshake (no Tokio runtime exists
    /// yet at that point).
    fn request_sync(&self, method: &str, params: Value) -> Result<Value, String> {
        let id = self.shared.next_id();
        let (tx, rx) = std::sync::mpsc::channel();
        self.shared
            .pending
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(
                id,
                Pending {
                    sender: ReplySender::Sync(tx),
                },
            );
        if let Err(error) = self.send_request(id, method, params) {
            self.shared
                .pending
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .remove(&id);
            return Err(error);
        }
        let deadline = Instant::now() + HANDSHAKE_TIMEOUT;
        let remaining = deadline.saturating_duration_since(Instant::now());
        match rx.recv_timeout(remaining) {
            Ok(ReaderEvent::Response(value)) => Ok(value),
            Ok(ReaderEvent::Closed(reason)) => Err(reason),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                self.shared
                    .pending
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .remove(&id);
                Err(format!("MCP request `{method}` timed out"))
            }
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                Err(format!("MCP server closed during `{method}`"))
            }
        }
    }

    /// One asynchronous request. Cancellation is a typed `cancelled` error, and dropping the
    /// pending waiter never leaks an entry in the map.
    async fn request_async(
        &self,
        method: &str,
        params: Value,
        cancel: CancellationToken,
    ) -> Result<Value, Error> {
        let id = self.shared.next_id();
        let (tx, mut rx) = tokio::sync::oneshot::channel();
        self.shared
            .pending
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(
                id,
                Pending {
                    sender: ReplySender::Async(tx),
                },
            );
        let _cleanup = PendingCleanup {
            shared: &self.shared,
            id,
        };
        if let Err(reason) = self.send_request(id, method, params) {
            return Err(mcp_failure("mcp_transport_error", reason));
        }
        let event = tokio::select! {
            event = &mut rx => match event {
                Ok(event) => event,
                Err(_) => ReaderEvent::Closed("MCP server response channel closed".to_string()),
            },
            _ = cancel.cancelled() => {
                return Err(Error::new(ErrorCode::Cancelled));
            }
        };
        match event {
            ReaderEvent::Response(value) => Ok(value),
            ReaderEvent::Closed(reason) => Err(mcp_failure("mcp_transport_error", reason)),
        }
    }

    /// Boot discovery: `initialize` + `notifications/initialized` + `tools/list`.
    fn discover(&self) -> Result<Vec<ImportedToolMeta>, String> {
        initialize_envelope(self)?;
        let listed = self.request_sync("tools/list", json!({}))?;
        let result = response_result(&listed)?;
        let parsed: rmcp::model::ListToolsResult = serde_json::from_value(result)
            .map_err(|error| format!("invalid tools/list result: {error}"))?;
        Ok(parsed
            .tools
            .into_iter()
            .map(|tool| ImportedToolMeta {
                name: tool.name.to_string(),
                description: tool.description.map(|d| d.to_string()).unwrap_or_default(),
                input_schema: Value::Object((*tool.input_schema).clone()),
            })
            .collect())
    }

    /// Send `tools/call` and return the MCP result object (still carrying `isError` and
    /// `content` for the caller to map).
    async fn call_tool(
        &self,
        remote_name: &str,
        arguments: Value,
        cancel: CancellationToken,
    ) -> Result<Value, Error> {
        let params = json!({ "name": remote_name, "arguments": arguments });
        let envelope = self.request_async("tools/call", params, cancel).await?;
        let result = match envelope.get("error") {
            Some(error) => {
                return Err(Error::with_detail(
                    ErrorCode::ToolFailed,
                    json!({ "kind": "mcp_rpc_error", "error": error }),
                ))
            }
            None => envelope.get("result").cloned().ok_or_else(|| {
                Error::with_detail(
                    ErrorCode::ToolFailed,
                    json!({ "kind": "mcp_invalid_response" }),
                )
            })?,
        };
        Ok(result)
    }

    /// Kill and reap the owned child, then join its reader thread. Idempotent.
    pub fn shutdown(&self) {
        // Closing stdin gives a well-behaved server a chance to exit on its own.
        {
            let mut guard = self
                .stdin
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let _ = guard.take();
        }
        {
            let mut guard = self
                .child
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if let Some(mut child) = guard.take() {
                let already_exited = matches!(child.try_wait(), Ok(Some(_)));
                if !already_exited {
                    let _ = child.kill();
                }
                let _ = child.wait();
            }
        }
        let handle = self
            .reader
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();
        if let Some(handle) = handle {
            let _ = handle.join();
        }
        self.shared.close("MCP server stopped".to_string());
    }
}

impl Drop for McpConnection {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn initialize_envelope(connection: &McpConnection) -> Result<(), String> {
    let init = connection.request_sync(
        "initialize",
        json!({
            "protocolVersion": "2024-11-05",
            "capabilities": {},
            "clientInfo": { "name": "innervate", "version": env!("CARGO_PKG_VERSION") },
        }),
    )?;
    response_result(&init)?;
    connection.send_notification("notifications/initialized", json!({}))?;
    Ok(())
}

/// Extract the `result` from a JSON-RPC response or surface its error as a readable reason.
fn response_result(envelope: &Value) -> Result<Value, String> {
    if let Some(error) = envelope.get("error") {
        return Err(format!("JSON-RPC error from MCP server: {error}"));
    }
    envelope
        .get("result")
        .cloned()
        .ok_or_else(|| "JSON-RPC response has no result".to_string())
}

/// Read line-delimited JSON-RPC from the child's stdout and route responses to waiters.
fn read_responses(stdout: ChildStdout, shared: Arc<Shared>) {
    let reader = BufReader::new(stdout);
    for line in reader.lines() {
        let line = match line {
            Ok(line) => line,
            Err(error) => {
                shared.close(format!("MCP server stdout read failed: {error}"));
                return;
            }
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let message: Value = match serde_json::from_str(trimmed) {
            Ok(message) => message,
            // A non-JSON line is not a protocol response; ignore it rather than crash.
            Err(_) => continue,
        };
        let Some(id) = message.get("id").and_then(Value::as_u64) else {
            continue;
        };
        if message.get("result").is_some() || message.get("error").is_some() {
            shared.deliver(id, ReaderEvent::Response(message));
        }
    }
    shared.close("MCP server closed its stdout".to_string());
}

/// The child environment: the parent's variables minus daemon internals and anything
/// credential-shaped (R21). A fixture or real server still sees PATH, HOME, locale, and any
/// non-secret server configuration the host exported.
fn scrubbed_child_env() -> Vec<(String, String)> {
    std::env::vars_os()
        .filter_map(|(key, value)| {
            let key = key.into_string().ok()?;
            let value = value.into_string().ok()?;
            if key.starts_with("INNERVATE_") || credential_shaped(&key) {
                return None;
            }
            Some((key, value))
        })
        .collect()
}

fn credential_shaped(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    [
        "KEY",
        "TOKEN",
        "SECRET",
        "PASSWORD",
        "PASSWD",
        "CREDENTIAL",
        "AUTH",
    ]
    .iter()
    .any(|marker| upper.contains(marker))
}

fn mcp_failure(kind: &str, message: String) -> Error {
    Error::with_detail(
        ErrorCode::ToolFailed,
        json!({ "kind": kind, "message": message }),
    )
}

/// One tool advertised by an MCP server, before it is wrapped as a `Tool`.
struct ImportedToolMeta {
    name: String,
    description: String,
    input_schema: Value,
}

/// The registry of live imported MCP servers. Boot registers it; the process entrypoint calls
/// [`McpRuntime::shutdown`] before exiting, so every child is killed and reaped even on the
/// daemon's clean `stop` path.
#[derive(Default)]
pub struct McpRuntime {
    connections: Vec<Arc<McpConnection>>,
}

impl McpRuntime {
    pub fn shutdown(&self) {
        for connection in &self.connections {
            connection.shutdown();
        }
    }
}

/// Spawn every configured MCP server, discover its tools and return them as ordinary `Tool`s
/// plus the runtime that owns the children. Per-server failures are logged and skipped (D17).
pub fn spawn_servers(
    servers: &[McpServerConfig],
    diagnostics: &Arc<dyn Diagnostics>,
) -> (Vec<Arc<dyn Tool>>, Arc<McpRuntime>) {
    let mut tools: Vec<Arc<dyn Tool>> = Vec::new();
    let mut connections: Vec<Arc<McpConnection>> = Vec::new();
    for server in servers {
        let connection = match McpConnection::spawn(server) {
            Ok(connection) => connection,
            Err(reason) => {
                diagnostics.report(
                    Diagnostic::warn("mcp", format!("MCP server `{}` disabled", server.name))
                        .with_detail(json!({ "server": server.name, "reason": reason })),
                );
                continue;
            }
        };
        let discovered = match connection.discover() {
            Ok(discovered) => discovered,
            Err(reason) => {
                connection.shutdown();
                diagnostics.report(
                    Diagnostic::warn("mcp", format!("MCP server `{}` disabled", server.name))
                        .with_detail(json!({ "server": server.name, "reason": reason })),
                );
                continue;
            }
        };
        for meta in discovered {
            let full_name = format!("mcp.{}.{}", server.name, meta.name);
            let tool = ImportedTool {
                id: ToolId::new(full_name.clone()),
                name: full_name,
                description: meta.description,
                input_schema: meta.input_schema,
                remote_name: meta.name,
                connection: Arc::clone(&connection),
            };
            tools.push(Arc::new(tool) as Arc<dyn Tool>);
        }
        connections.push(connection);
    }
    (tools, Arc::new(McpRuntime { connections }))
}

/// An MCP server tool exposed to the innervate loop as just another `Tool` (R19/D28).
struct ImportedTool {
    id: ToolId,
    name: String,
    description: String,
    input_schema: Value,
    remote_name: String,
    connection: Arc<McpConnection>,
}

impl Tool for ImportedTool {
    fn id(&self) -> &ToolId {
        &self.id
    }

    fn name(&self) -> &str {
        &self.name
    }

    fn description(&self) -> &str {
        &self.description
    }

    /// Conservative by construction: an external server may read or write, reaches outside the
    /// process, and is not assumed retry-safe (D28).
    fn effect(&self) -> Effect {
        Effect {
            class: EffectClass::Write,
            external_network: true,
            credential_bearing: false,
            idempotent: false,
        }
    }

    fn input_schema(&self) -> Value {
        self.input_schema.clone()
    }

    /// An MCP tool has no host filesystem resource domain; its arguments stay opaque to the
    /// loop's canonicalisation and are governed by the host policy on the tool name.
    fn resource_field(&self) -> Option<&'static str> {
        None
    }

    fn execute<'a>(
        &'a self,
        args: &'a ToolArguments,
        _limits: &'a ResourceLimits,
        cancel: CancellationToken,
    ) -> Pin<Box<dyn Future<Output = Result<Value, Error>> + Send + 'a>> {
        Box::pin(async move {
            let arguments = match args.as_value() {
                Value::Object(object) => Value::Object(object.clone()),
                _ => {
                    return Err(Error::with_detail(
                        ErrorCode::ToolInvalidInput,
                        json!({ "reason": "arguments_must_be_an_object" }),
                    ))
                }
            };
            let result = self
                .connection
                .call_tool(&self.remote_name, arguments, cancel)
                .await?;
            let Some(object) = result.as_object() else {
                return Err(Error::with_detail(
                    ErrorCode::ToolFailed,
                    json!({ "kind": "mcp_invalid_response" }),
                ));
            };
            let is_error = object
                .get("isError")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            if is_error {
                return Err(Error::with_detail(
                    ErrorCode::ToolFailed,
                    json!({ "kind": "mcp_tool_error" }),
                ));
            }
            let content = object
                .get("content")
                .cloned()
                .unwrap_or_else(|| Value::Array(Vec::new()));
            Ok(json!({ "content": content }))
        })
    }
}
