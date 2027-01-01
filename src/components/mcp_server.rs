//! The MCP edge adapter's export side (R19/D28): publish registered innervate tools over stdio.
//!
//! `tools/list` mirrors `innervate tools` narrowed by the host policy; `tools/call` runs the same
//! pipeline the run loop uses — canonicalise the declared resource, authorise against the host
//! snapshot, execute through the real tool (and its supervisor facade), then transform — without
//! starting a daemon, a socket, or a run loop. Approval-gated calls fail closed.

use std::sync::Arc;
use std::time::Duration;

use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, ErrorData as McpError,
    Implementation, ListToolsResult, PaginatedRequestParams, ServerCapabilities, ServerConfig,
    Tool as McpTool,
};
use rmcp::service::{RequestContext, RoleServer};
use rmcp::ServerHandler;
use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;

use crate::contracts::fs::Fs;
use crate::contracts::policy::Policy;
use crate::contracts::tool::ToolCatalog;
use crate::contracts::transform::Transform;
use crate::domain::config::Limits;
use crate::domain::error::{Error, ErrorCode};
use crate::domain::policy::{PolicyDecision, PolicySnapshot};
use crate::domain::tool::{ToolArguments, ToolCall, ToolId};

/// The server handler: one resolved catalogue, policy snapshot and the real collaborators.
pub struct ExportServer {
    tools: ToolCatalog,
    policy: PolicySnapshot,
    limits: crate::domain::policy::ResourceLimits,
    tool_deadline_ms: Option<u64>,
    fs: Arc<dyn Fs>,
    policy_engine: Arc<dyn Policy>,
    transform: Arc<dyn Transform>,
}

impl ExportServer {
    pub fn new(
        tools: ToolCatalog,
        policy: PolicySnapshot,
        config_limits: &Limits,
        fs: Arc<dyn Fs>,
        policy_engine: Arc<dyn Policy>,
        transform: Arc<dyn Transform>,
    ) -> Self {
        let mut limits = policy.resource_limits();
        // R25/S11: the same per-subprocess rlimits the daemon hands every tool call.
        limits.max_subprocess_cpu_ms = config_limits.max_subprocess_cpu_ms;
        limits.max_subprocess_memory_bytes = config_limits.max_subprocess_memory_bytes;
        Self {
            tools,
            policy,
            limits,
            tool_deadline_ms: config_limits.tool_deadline_ms,
            fs,
            policy_engine,
            transform,
        }
    }

    /// Run one tool call through validation, canonicalisation, policy, execution and transform.
    async fn run_call(&self, name: &str, arguments: Value) -> Result<Value, Error> {
        let Some(tool) = self.tools.get(name).cloned() else {
            return Err(Error::new(ErrorCode::CapabilityMissing));
        };
        let mut call = ToolCall {
            id: ToolId::new("mcp"),
            name: name.to_string(),
            arguments: ToolArguments::from_json(arguments),
        };

        // R14/R15: canonicalise the tool's declared resource before authorising, and hand the
        // tool the canonical value — exactly the admission stage the loop performs.
        let resource = match tool.resource_field() {
            Some(field) => {
                let path = call
                    .arguments
                    .as_value()
                    .get(field)
                    .and_then(Value::as_str)
                    .map(str::to_string);
                match path {
                    Some(path) => {
                        let canonical = self
                            .fs
                            .canonicalize(&path, None, self.policy.follow_symlinks)
                            .await?;
                        let mut value = call.arguments.as_value().clone();
                        if let Some(map) = value.as_object_mut() {
                            map.insert(field.to_string(), json!(canonical));
                        }
                        call.arguments = ToolArguments::from_json(value);
                        Some(canonical)
                    }
                    None => None,
                }
            }
            None => None,
        };

        let effect = tool.effect();
        match self
            .policy_engine
            .authorize(&call, effect, resource.as_deref(), &self.policy)
        {
            PolicyDecision::Allow => {}
            PolicyDecision::Deny { .. } => return Err(Error::new(ErrorCode::PolicyDenied)),
            // No interactive client exists on the MCP edge: an approval-gated call fails closed.
            PolicyDecision::RequireApproval { .. } => {
                return Err(Error::new(ErrorCode::ApprovalRequired))
            }
        }

        let cancel = CancellationToken::new();
        let execute = tool.execute(&call.arguments, &self.limits, cancel);
        let raw = match self.tool_deadline_ms {
            Some(ms) => match tokio::time::timeout(Duration::from_millis(ms), execute).await {
                Ok(result) => result?,
                Err(_) => {
                    return Err(Error::with_detail(
                        ErrorCode::ToolFailed,
                        json!({ "reason": "tool_deadline_exceeded" }),
                    ))
                }
            },
            None => execute.await?,
        };
        let transformed = self.transform.transform(&raw, &call)?;
        // D16: the reserved `$meta` envelope is out-of-band accounting, never MCP content.
        let visible = match transformed {
            Value::Object(mut object) => match object.remove("$meta") {
                Some(meta) if !meta.is_null() => Value::Object(object),
                _ => Value::Object(object),
            },
            other => other,
        };
        Ok(visible)
    }
}

impl ServerHandler for ExportServer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("innervate", env!("CARGO_PKG_VERSION")))
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, McpError> {
        let narrowed = self.tools.filtered(self.policy.allowed_tools.as_deref());
        let mut definitions: Vec<McpTool> = Vec::new();
        for name in narrowed.names() {
            if let Some(tool) = narrowed.get(name) {
                let schema = match tool.input_schema() {
                    Value::Object(map) => map,
                    _ => serde_json::Map::new(),
                };
                definitions.push(McpTool::new(
                    tool.name().to_string(),
                    tool.description().to_string(),
                    Arc::new(schema),
                ));
            }
        }
        Ok(ListToolsResult::with_all_items(definitions))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, McpError> {
        let name = request.name.to_string();
        let arguments = request
            .arguments
            .map(Value::Object)
            .unwrap_or_else(|| json!({}));
        match self.run_call(&name, arguments).await {
            Ok(output) => {
                let text = serde_json::to_string(&output).unwrap_or_else(|_| "null".to_string());
                Ok(CallToolResult::success(vec![ContentBlock::text(text)]).into())
            }
            Err(error) => Ok(error_result(&error)),
        }
    }
}

fn error_result(error: &Error) -> CallToolResponse {
    let text = format!("{}: {}", error.code_str(), error.message());
    CallToolResult::error(vec![ContentBlock::text(text)]).into()
}

/// Serve the export handler over stdio (line-delimited JSON-RPC) until the client closes stdin.
pub async fn serve(server: ExportServer) -> Result<(), String> {
    let running = rmcp::serve_server(server, rmcp::transport::stdio())
        .await
        .map_err(|error| format!("MCP server failed to start: {error}"))?;
    running
        .waiting()
        .await
        .map(|_| ())
        .map_err(|error| format!("MCP server stopped unexpectedly: {error}"))
}
