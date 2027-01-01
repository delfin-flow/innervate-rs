//! The client surface adapter: the other half of the single binary (R2).
//!
//! Any invocation that is not `start` connects to the runtime's control socket, negotiates
//! the protocol, and either runs a prompt (streaming the provider-neutral event stream) or
//! issues a read/control request. Rendering lives here: human mode puts the rendered result
//! on stdout and progress on stderr; `--json` mode prints NDJSON envelopes on stdout.

use std::io::IsTerminal;
use std::io::Write;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};

use crate::contracts::control::Control;
use crate::contracts::transport::Transport;
use crate::domain::approval::{ApprovalAnswer, ApprovalOutcome, ApprovalRequest};
use crate::domain::effect::Effect;
use crate::domain::effort::Effort;
use crate::domain::error::ErrorCode;
use crate::domain::event::RunEventKind;
use crate::domain::exit::Exit;
use crate::domain::protocol::{
    Envelope, EnvelopePayload, Hello, ProtocolError, DEFAULT_MAX_FRAME, PROTOCOL_VERSION,
    RUN_NOT_FOUND,
};
use crate::domain::tool::ToolArguments;

/// How many characters of an argument summary an approval prompt shows.
const ARGUMENT_SUMMARY_LIMIT: usize = 240;

/// How this client answers a run's approval requests (R20).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApprovalMode {
    /// Ask a human on the terminal; a non-answer denies.
    Interactive,
    /// Never ask: the run fails closed with `approval_required`.
    NonInteractive,
    /// The host opted in explicitly: answer `auto_approved`, recorded in the audit log.
    AutoApprove,
}

impl ApprovalMode {
    /// The mode the flags ask for. `--json` is machine output, so it is never interactive;
    /// `--auto-approve` is an explicit host decision and outranks both.
    pub fn requested(json_mode: bool, non_interactive: bool, auto_approve: bool) -> Self {
        if auto_approve {
            Self::AutoApprove
        } else if non_interactive || json_mode {
            Self::NonInteractive
        } else {
            Self::Interactive
        }
    }

    /// Interactive needs a terminal to read the answer from. Without one the client does not
    /// read prompt text out of a pipe — it degrades to the fail-closed mode (R1/R20).
    fn resolve(self, stdin_is_terminal: bool) -> Self {
        match self {
            Self::Interactive if !stdin_is_terminal => Self::NonInteractive,
            other => other,
        }
    }
}

/// A standing "allow for this run" answer: the same tool against the same canonical resource.
/// Kept by the client, never granted to the daemon — the daemon still asks for every call.
struct StandingApproval {
    tool: String,
    resource: Option<String>,
}

impl StandingApproval {
    fn from_request(request: &ApprovalRequest) -> Self {
        Self {
            tool: request.tool_call.name.clone(),
            resource: request.resource.clone(),
        }
    }

    fn matches(&self, request: &ApprovalRequest) -> bool {
        self.tool == request.tool_call.name && self.resource == request.resource
    }
}

/// A client-side failure, mapped to a process exit code.
#[derive(Debug)]
pub enum ClientError {
    /// No runtime is listening on the control socket.
    NotRunning,
    /// The server answered with an error envelope. Boxed because the feature-gated `genai`
    /// adapter turns on `serde_json`'s `preserve_order`, which grows `Value` enough that an
    /// inline variant trips `result_large_err` with `--all-features`.
    Protocol(Box<ProtocolError>),
    /// The connection was lost mid-request.
    Broken(crate::domain::error::Error),
    /// The server sent an envelope the client could not parse.
    Malformed(String),
}

impl ClientError {
    pub fn exit(&self) -> Exit {
        match self {
            ClientError::NotRunning => Exit::RuntimeNotRunning,
            ClientError::Protocol(protocol) => protocol_error_exit(protocol),
            ClientError::Broken(_) | ClientError::Malformed(_) => Exit::Internal,
        }
    }

    pub fn message(&self) -> String {
        match self {
            ClientError::NotRunning => {
                "the runtime is not running; start it with `innervate start`".to_string()
            }
            ClientError::Protocol(protocol) => {
                format!("{}: {}", protocol.code, protocol.message)
            }
            ClientError::Broken(error) => error.to_string(),
            ClientError::Malformed(message) => format!("malformed response: {message}"),
        }
    }
}

fn protocol_error_exit(protocol: &ProtocolError) -> Exit {
    match protocol.code.as_str() {
        RUN_NOT_FOUND | "unsupported_version" => Exit::Usage,
        other => ErrorCode::from_code_str(other)
            .map(|code| code.exit())
            .unwrap_or(Exit::Internal),
    }
}

/// A connected client.
pub struct Client {
    transport: Arc<dyn Transport>,
    next_id: u64,
    /// The instance this client is talking to, and where: a client that does not say which
    /// runtime it reached is a client you cannot aim (D19).
    instance_id: String,
    socket_path: std::path::PathBuf,
}

impl Client {
    pub async fn connect(control: &Arc<dyn Control>) -> Result<Client, ClientError> {
        let dir = control.runtime_dir().map_err(ClientError::Broken)?;
        let socket_path = control
            .control_socket_path(&dir)
            .map_err(ClientError::Broken)?;
        let transport = control
            .connect(&socket_path)
            .await
            .map_err(|_| ClientError::NotRunning)?;
        let mut client = Client {
            transport,
            next_id: 0,
            instance_id: String::new(),
            socket_path,
        };
        client.instance_id = client.handshake().await?;
        Ok(client)
    }

    /// The daemon this client is bound to (from its handshake), and its socket path.
    pub fn instance_id(&self) -> &str {
        &self.instance_id
    }

    pub fn socket_path(&self) -> &std::path::Path {
        &self.socket_path
    }

    fn next_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        id
    }

    async fn send(&self, envelope: Envelope) -> Result<(), ClientError> {
        let bytes =
            serde_json::to_vec(&envelope).map_err(|e| ClientError::Malformed(e.to_string()))?;
        self.transport
            .send(&bytes)
            .await
            .map_err(ClientError::Broken)
    }

    async fn recv(&self) -> Result<Envelope, ClientError> {
        let bytes = self
            .transport
            .receive()
            .await
            .map_err(ClientError::Broken)?;
        serde_json::from_slice(&bytes).map_err(|e| ClientError::Malformed(e.to_string()))
    }

    /// Handshake, returning the daemon's instance id (R3: the instance ID is negotiated).
    async fn handshake(&self) -> Result<String, ClientError> {
        self.send(Envelope::hello(Hello {
            protocol_version: PROTOCOL_VERSION,
            instance_id: None,
            features: vec![],
            max_frame: DEFAULT_MAX_FRAME as u32,
        }))
        .await?;
        match self.recv().await?.payload {
            EnvelopePayload::Hello(hello) => {
                if hello.protocol_version != PROTOCOL_VERSION {
                    return Err(ClientError::Protocol(Box::new(
                        ProtocolError::unsupported_version(
                            PROTOCOL_VERSION,
                            hello.protocol_version,
                        ),
                    )));
                }
                Ok(hello.instance_id.unwrap_or_default())
            }
            EnvelopePayload::Error { error, .. } => Err(ClientError::Protocol(Box::new(error))),
            other => Err(ClientError::Malformed(format!(
                "unexpected handshake: {other:?}"
            ))),
        }
    }

    /// Issue one request and return its result (read/control commands).
    pub async fn request(
        &mut self,
        method: &str,
        params: Option<Value>,
    ) -> Result<Value, ClientError> {
        let id = self.next_id();
        self.send(Envelope::request(id, method, params)).await?;
        loop {
            match self.recv().await?.payload {
                EnvelopePayload::Result { id: rid, result } if rid == id => return Ok(result),
                EnvelopePayload::Error { id: rid, error } if rid == id => {
                    return Err(ClientError::Protocol(Box::new(error)));
                }
                _ => {}
            }
        }
    }

    /// Run a prompt and render the event stream. Returns the exit code for the terminal
    /// event. `json` forces NDJSON output and non-interactive behaviour; `mode` says how the
    /// client answers an approval the policy requires (R20).
    #[allow(clippy::too_many_arguments)]
    pub async fn run(
        &mut self,
        prompt: &str,
        json_mode: bool,
        mode: ApprovalMode,
        model: Option<&str>,
        provider: Option<&str>,
        effort: Option<Effort>,
        session_id: Option<&str>,
        system_prompt: Option<&str>,
        fallback_models: &[String],
    ) -> Result<Exit, ClientError> {
        let mode = mode.resolve(std::io::stdin().is_terminal());
        let mut standing: Vec<StandingApproval> = Vec::new();
        let id = self.next_id();
        let mut params = serde_json::Map::new();
        params.insert("prompt".to_string(), json!(prompt));
        // D29: additive optional params; absent stays absent so older daemons see the old shape.
        if let Some(model) = model {
            params.insert("model".to_string(), json!(model));
        }
        if let Some(provider) = provider {
            params.insert("provider".to_string(), json!(provider));
        }
        if let Some(effort) = effort {
            params.insert("effort".to_string(), json!(effort.to_string()));
        }
        // D30: additive optional session id; absent stays absent.
        if let Some(session_id) = session_id {
            params.insert("session_id".to_string(), json!(session_id));
        }
        // D40: additive optional system prompt; absent stays absent.
        if let Some(system_prompt) = system_prompt {
            params.insert("system_prompt".to_string(), json!(system_prompt));
        }
        // D33: additive optional fallback chain; absent stays absent.
        if !fallback_models.is_empty() {
            params.insert("fallback_models".to_string(), json!(fallback_models));
        }
        self.send(Envelope::request(
            id,
            "runs.start",
            Some(Value::Object(params)),
        ))
        .await?;

        let mut run_id: Option<String> = None;
        loop {
            let envelope = self.recv().await?;
            let print_json = json_mode
                && matches!(
                    &envelope.payload,
                    EnvelopePayload::Result { .. } | EnvelopePayload::Event(_)
                );
            if print_json {
                println!("{}", serde_json::to_string(&envelope).unwrap_or_default());
            }
            match envelope.payload {
                EnvelopePayload::Result { result, .. } => {
                    if let Some(rid) = result.get("run_id").and_then(|v| v.as_str()) {
                        run_id = Some(rid.to_string());
                    }
                }
                EnvelopePayload::Event(event) => {
                    if !json_mode {
                        render_human(&event.event);
                    }
                    if let RunEventKind::ApprovalRequired { request } = &event.event {
                        let outcome = match mode {
                            ApprovalMode::NonInteractive => {
                                // Never an implicit yes, and never a prompt into machine output
                                // or a pipe. Answer explicitly "no" so the daemon resolves the
                                // call at once: the model sees the refusal as its result and the
                                // run continues (R20 amended / D22).
                                eprintln!(
                                    "innervate: `{}` requires approval; this client is \
                                     non-interactive (no terminal, --json or --non-interactive), \
                                     so the call is denied",
                                    request.tool_call.name
                                );
                                ApprovalOutcome::Denied
                            }
                            ApprovalMode::AutoApprove => {
                                eprintln!(
                                    "innervate: auto-approved `{}` (--auto-approve; recorded in \
                                     the audit log)",
                                    request.tool_call.name
                                );
                                ApprovalOutcome::AutoApproved
                            }
                            ApprovalMode::Interactive => {
                                if standing.iter().any(|granted| granted.matches(request)) {
                                    eprintln!(
                                        "innervate: `{}` already allowed for this run",
                                        request.tool_call.name
                                    );
                                    ApprovalOutcome::ApprovedForRun
                                } else {
                                    match ask_approval(request).await {
                                        Some(answer) => {
                                            if answer == ApprovalAnswer::AllowForRun {
                                                standing
                                                    .push(StandingApproval::from_request(request));
                                            }
                                            answer.outcome()
                                        }
                                        // The bounded wait elapsed while the human was
                                        // deciding: send nothing and let the daemon's
                                        // fail-closed path resolve it to `Expired` (R20).
                                        None => continue,
                                    }
                                }
                            }
                        };
                        let reply_id = self.next_id();
                        self.send(Envelope::request(
                            reply_id,
                            "approval.respond",
                            Some(json!({
                                "run_id": run_id.as_deref().unwrap_or(""),
                                "call_id": request.tool_call.id.as_str(),
                                "token": request.token,
                                "outcome": outcome.as_wire_str(),
                            })),
                        ))
                        .await?;
                    }
                    if crate::domain::protocol::is_terminal(&event.event) {
                        let exit = exit_for_terminal(&event.event);
                        if !json_mode {
                            let _ = std::io::stdout().flush();
                        }
                        return Ok(exit);
                    }
                }
                EnvelopePayload::Error { error, .. } => {
                    return Err(ClientError::Protocol(Box::new(error)))
                }
                _ => {}
            }
        }
    }
}

pub(crate) fn exit_for_terminal(kind: &RunEventKind) -> Exit {
    match kind {
        RunEventKind::RunFinished { .. } => Exit::Ok,
        RunEventKind::RunFailed { error } => error.exit(),
        RunEventKind::RunCancelled => Exit::Cancelled,
        _ => Exit::Internal,
    }
}

pub(crate) fn render_human(kind: &RunEventKind) {
    match kind {
        RunEventKind::TextDelta { text } => {
            print!("{text}");
        }
        RunEventKind::ToolCallStarted { tool_name, .. } => {
            eprintln!("innervate: calling {tool_name}");
        }
        RunEventKind::ToolCallReady { tool_name, .. } => {
            eprintln!("innervate: {tool_name} ready");
        }
        RunEventKind::ApprovalRequired { .. } => {}
        RunEventKind::ApprovalResolved { outcome, .. } => {
            eprintln!("innervate: approval {}", outcome.as_wire_str());
        }
        RunEventKind::ToolStarted { tool_name, .. } => {
            eprintln!("innervate: running {tool_name}");
        }
        RunEventKind::ToolFinished { tool_name, .. } => {
            eprintln!("innervate: {tool_name} finished");
        }
        RunEventKind::UsageUpdated { .. } => {}
        RunEventKind::ProviderLimited { reason, wait_ms } => {
            eprintln!("innervate: provider limited ({reason}); waiting {wait_ms} ms");
        }
        RunEventKind::ProviderFallback { from, to, reason } => {
            eprintln!("innervate: provider fallback: {from} -> {to} ({reason})");
        }
        RunEventKind::RunFinished { .. } => {}
        RunEventKind::RunFailed { error } => {
            eprintln!("innervate: {error}");
        }
        RunEventKind::RunCancelled => {
            eprintln!("innervate: run cancelled");
        }
    }
}

/// What one prompt read produced.
enum PromptInput {
    /// A line of terminal input.
    Answer(String),
    /// stdin closed (Ctrl-D or a closed pipe): a refusal, never an implicit yes.
    EndOfInput,
    /// The approval budget elapsed before an answer arrived.
    Timeout,
}

/// Ask a human to decide one call, within the request's `wait_ms` budget (R20).
///
/// `None` means the budget elapsed: the client sends no answer at all and the daemon's
/// bounded wait resolves the request to `Expired` — the fail-closed path wins.
async fn ask_approval(request: &ApprovalRequest) -> Option<ApprovalAnswer> {
    render_approval_request(request);

    let started = tokio::time::Instant::now();
    let budget = Duration::from_millis(request.wait_ms);
    let mut attempts = 0;
    loop {
        // No budget left: do not answer (the daemon is about to expire the request).
        let remaining = budget.checked_sub(started.elapsed())?;
        eprint!(
            "innervate: [y]es / [a]llow for this run / [n]o ({}s): ",
            remaining.as_secs()
        );
        let _ = std::io::stderr().flush();

        match read_line(remaining).await {
            PromptInput::Answer(line) => {
                if let Some(answer) = ApprovalAnswer::parse(&line) {
                    return Some(answer);
                }
                attempts += 1;
                if attempts >= 2 {
                    eprintln!("innervate: no valid answer — denying");
                    return Some(ApprovalAnswer::Deny);
                }
                eprintln!("innervate: answer `y`, `a` or `n`");
            }
            PromptInput::EndOfInput => {
                eprintln!("innervate: no answer (stdin closed) — denying");
                return Some(ApprovalAnswer::Deny);
            }
            PromptInput::Timeout => {
                eprintln!("innervate: approval wait elapsed — no answer sent (fail closed)");
                return None;
            }
        }
    }
}

/// Read one line from stdin within `budget`. The blocking read runs on the blocking pool so
/// the event stream keeps flowing; a timed-out read leaves that thread behind, which is
/// harmless because a timed-out approval ends the run.
async fn read_line(budget: Duration) -> PromptInput {
    let read = tokio::task::spawn_blocking(|| {
        let mut line = String::new();
        match std::io::stdin().read_line(&mut line) {
            Ok(0) | Err(_) => None,
            Ok(_) => Some(line),
        }
    });
    match tokio::time::timeout(budget, read).await {
        Ok(Ok(Some(line))) => PromptInput::Answer(line),
        Ok(Ok(None)) => PromptInput::EndOfInput,
        // A panicked reader or an elapsed budget: no usable answer either way.
        Ok(Err(_join)) => PromptInput::Timeout,
        Err(_elapsed) => PromptInput::Timeout,
    }
}

/// Render what the human is deciding on: the tool, the canonical resource, the effect class,
/// the policy's reason and a redacted argument summary (R21: arguments yes, credentials no).
fn render_approval_request(request: &ApprovalRequest) {
    let mut block = String::from("\ninnervate: approval required\n");
    block.push_str(&format!("  tool:     {}\n", request.tool_call.name));
    if let Some(resource) = &request.resource {
        block.push_str(&format!("  resource: {resource}\n"));
    }
    if let Some(effect) = request.effect {
        block.push_str(&format!("  effect:   {}\n", effect_summary(effect)));
    }
    block.push_str(&format!("  reason:   {}\n", request.reason));
    block.push_str(&format!(
        "  args:     {}\n",
        summarise_arguments(&request.tool_call.arguments)
    ));
    eprint!("{block}");
}

fn effect_summary(effect: Effect) -> String {
    let mut notes = Vec::new();
    if effect.external_network {
        notes.push("external network");
    }
    if effect.credential_bearing {
        notes.push("credentials");
    }
    if !effect.idempotent {
        notes.push("not idempotent");
    }
    if notes.is_empty() {
        effect.class.as_str().to_string()
    } else {
        format!("{} ({})", effect.class.as_str(), notes.join(", "))
    }
}

fn summarise_arguments(arguments: &ToolArguments) -> String {
    let redacted = redact_arguments(arguments.as_value(), None);
    let rendered = serde_json::to_string(&redacted).unwrap_or_else(|_| "{}".to_string());
    truncate(&rendered, ARGUMENT_SUMMARY_LIMIT)
}

fn truncate(text: &str, limit: usize) -> String {
    let total = text.chars().count();
    if total <= limit {
        return text.to_string();
    }
    let kept: String = text.chars().take(limit).collect();
    format!("{kept}… ({total} chars)")
}

/// R21: an approval shows the arguments, never a credential. A value whose key names a
/// credential is replaced at any depth.
fn redact_arguments(value: &Value, key: Option<&str>) -> Value {
    if key.is_some_and(is_credential_key) {
        return Value::String("<redacted>".to_string());
    }
    match value {
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(key, value)| (key.clone(), redact_arguments(value, Some(key))))
                .collect(),
        ),
        Value::Array(items) => Value::Array(
            items
                .iter()
                .map(|item| redact_arguments(item, None))
                .collect(),
        ),
        other => other.clone(),
    }
}

fn is_credential_key(key: &str) -> bool {
    let key = key.to_ascii_lowercase();
    [
        "secret",
        "token",
        "password",
        "passwd",
        "credential",
        "api_key",
        "apikey",
        "authorization",
    ]
    .iter()
    .any(|needle| key.contains(needle))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::approval::ApprovalId;
    use crate::domain::tool::{ToolCall, ToolId};

    fn approval_request(resource: Option<&str>) -> ApprovalRequest {
        ApprovalRequest {
            id: ApprovalId::new(1),
            tool_call: ToolCall {
                id: ToolId::new("c1"),
                name: "fs.write".to_string(),
                arguments: ToolArguments::from_json(json!({ "path": "notes.md" })),
            },
            wait_ms: 60_000,
            reason: "writes need a human".to_string(),
            token: "tok".to_string(),
            resource: resource.map(str::to_string),
            effect: Some(Effect::write()),
        }
    }

    #[test]
    fn json_mode_is_never_interactive() {
        assert_eq!(
            ApprovalMode::requested(true, false, false),
            ApprovalMode::NonInteractive
        );
        assert_eq!(
            ApprovalMode::requested(false, true, false),
            ApprovalMode::NonInteractive
        );
        assert_eq!(
            ApprovalMode::requested(false, false, true),
            ApprovalMode::AutoApprove
        );
        assert_eq!(
            ApprovalMode::requested(false, false, false),
            ApprovalMode::Interactive
        );
    }

    #[test]
    fn interactive_without_a_terminal_fails_closed() {
        assert_eq!(
            ApprovalMode::Interactive.resolve(false),
            ApprovalMode::NonInteractive
        );
        assert_eq!(
            ApprovalMode::Interactive.resolve(true),
            ApprovalMode::Interactive
        );
        // The explicit modes are never silently changed.
        assert_eq!(
            ApprovalMode::AutoApprove.resolve(false),
            ApprovalMode::AutoApprove
        );
    }

    #[test]
    fn a_standing_answer_matches_the_same_tool_and_resource_only() {
        let granted = StandingApproval::from_request(&approval_request(Some("/srv/work/a")));
        assert!(granted.matches(&approval_request(Some("/srv/work/a"))));
        assert!(!granted.matches(&approval_request(Some("/srv/work/b"))));
        assert!(!granted.matches(&approval_request(None)));

        let resource_free = StandingApproval::from_request(&approval_request(None));
        assert!(resource_free.matches(&approval_request(None)));
        assert!(!resource_free.matches(&approval_request(Some("/srv/work/a"))));
    }

    #[test]
    fn the_argument_summary_is_bounded_and_marked() {
        let long = json!({ "contents": "x".repeat(1_000) });
        let summary = summarise_arguments(&ToolArguments::from_json(long));
        assert!(summary.chars().count() < 300, "summary stayed bounded");
        assert!(summary.contains('…'), "truncation is visible: {summary}");
        assert!(
            summary.contains("chars)"),
            "the full size is reported: {summary}"
        );
    }

    #[test]
    fn credentials_never_reach_the_prompt() {
        let arguments = ToolArguments::from_json(json!({
            "path": "notes.md",
            "api_key": "sk-live-123",
            "nested": { "password": "hunter2", "keep": "visible" },
            "list": [{ "token": "t0k" }, "plain"]
        }));
        let summary = summarise_arguments(&arguments);
        assert!(!summary.contains("sk-live-123"), "{summary}");
        assert!(!summary.contains("hunter2"), "{summary}");
        assert!(!summary.contains("t0k"), "{summary}");
        assert!(summary.contains("notes.md"), "{summary}");
        assert!(summary.contains("visible"), "{summary}");
        assert!(summary.contains("<redacted>"), "{summary}");
    }

    #[test]
    fn the_effect_summary_names_class_and_flags() {
        assert_eq!(effect_summary(Effect::read_only()), "read_only");
        assert_eq!(effect_summary(Effect::write()), "write (not idempotent)");
        let networked = Effect {
            external_network: true,
            credential_bearing: true,
            ..Effect::read_only()
        };
        assert_eq!(
            effect_summary(networked),
            "read_only (external network, credentials)"
        );
    }
}
