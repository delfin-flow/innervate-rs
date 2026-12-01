//! The client component: the other half of the single binary (R2).
//!
//! Any invocation that is not `start` connects to the runtime's control socket, negotiates
//! the protocol, and either runs a prompt (streaming the provider-neutral event stream) or
//! issues a read/control request. Rendering lives here: human mode puts the rendered result
//! on stdout and progress on stderr; `--json` mode prints NDJSON envelopes on stdout.

use std::io::IsTerminal;
use std::io::Write;
use std::sync::Arc;

use serde_json::{json, Value};

use crate::contracts::transport::Transport;
use crate::domain::approval::{ApprovalOutcome, ApprovalRequest};
use crate::domain::error::ErrorCode;
use crate::domain::event::RunEventKind;
use crate::domain::exit::Exit;
use crate::domain::protocol::{
    Envelope, EnvelopePayload, Hello, ProtocolError, DEFAULT_MAX_FRAME, PROTOCOL_VERSION,
    RUN_NOT_FOUND,
};
use crate::facades::socket::{control_socket_path, runtime_dir, UnixSocketTransport};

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
    transport: Arc<UnixSocketTransport>,
    next_id: u64,
}

impl Client {
    pub async fn connect() -> Result<Client, ClientError> {
        let dir = runtime_dir().map_err(ClientError::Broken)?;
        let socket_path = control_socket_path(&dir).map_err(ClientError::Broken)?;
        let stream = tokio::net::UnixStream::connect(&socket_path)
            .await
            .map_err(|_| ClientError::NotRunning)?;
        let transport = Arc::new(UnixSocketTransport::new(stream, DEFAULT_MAX_FRAME));
        let client = Client {
            transport,
            next_id: 0,
        };
        client.handshake().await?;
        Ok(client)
    }

    fn next_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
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

    async fn handshake(&self) -> Result<(), ClientError> {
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
                Ok(())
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
    /// event. `json` forces NDJSON output and non-interactive behaviour; human mode prompts
    /// for approval only when stdin is a terminal.
    pub async fn run(&mut self, prompt: &str, json_mode: bool) -> Result<Exit, ClientError> {
        let interactive = !json_mode && std::io::stdin().is_terminal();
        let id = self.next_id();
        self.send(Envelope::request(
            id,
            "runs.start",
            Some(json!({ "prompt": prompt })),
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
                        if interactive {
                            let outcome = prompt_approval(request);
                            let reply_id = self.next_id();
                            self.send(Envelope::request(
                                reply_id,
                                "approval.respond",
                                Some(json!({
                                    "run_id": run_id.as_deref().unwrap_or(""),
                                    "call_id": request.tool_call.id.as_str(),
                                    "token": request.token,
                                    "outcome": approval_outcome_str(outcome),
                                })),
                            ))
                            .await?;
                        } else {
                            // Never prompt without a terminal: fail closed immediately (the
                            // daemon resolves the abandoned approval to Expired on disconnect).
                            return Ok(Exit::ApprovalRequired);
                        }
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

fn approval_outcome_str(outcome: ApprovalOutcome) -> &'static str {
    match outcome {
        ApprovalOutcome::Approved => "approved",
        ApprovalOutcome::Denied => "denied",
        ApprovalOutcome::Expired => "denied",
    }
}

fn exit_for_terminal(kind: &RunEventKind) -> Exit {
    match kind {
        RunEventKind::RunFinished { .. } => Exit::Ok,
        RunEventKind::RunFailed { error } => error.exit(),
        RunEventKind::RunCancelled => Exit::Cancelled,
        _ => Exit::Internal,
    }
}

fn render_human(kind: &RunEventKind) {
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
            eprintln!("innervate: approval {outcome:?}");
        }
        RunEventKind::ToolStarted { tool_name, .. } => {
            eprintln!("innervate: running {tool_name}");
        }
        RunEventKind::ToolFinished { tool_name, .. } => {
            eprintln!("innervate: {tool_name} finished");
        }
        RunEventKind::UsageUpdated { .. } => {}
        RunEventKind::RunFinished { .. } => {}
        RunEventKind::RunFailed { error } => {
            eprintln!("innervate: {error}");
        }
        RunEventKind::RunCancelled => {
            eprintln!("innervate: run cancelled");
        }
    }
}

fn prompt_approval(request: &ApprovalRequest) -> ApprovalOutcome {
    eprint!(
        "innervate: approve tool `{}`? [y/N] ",
        request.tool_call.name
    );
    let _ = std::io::stderr().flush();
    let mut line = String::new();
    if std::io::stdin().read_line(&mut line).is_ok() {
        let answer = line.trim().to_ascii_lowercase();
        if answer == "y" || answer == "yes" {
            return ApprovalOutcome::Approved;
        }
    }
    ApprovalOutcome::Denied
}
