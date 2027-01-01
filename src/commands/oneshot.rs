//! The `-p` one-shot (D25): boot the engine in-process, run one prompt, render, exit.
//!
//! No daemon, no control socket, no single-instance guard: the same [`RunService`] the socket
//! runtime drives is called directly from this process and its event stream is rendered the same
//! way as `innervate run`. The exit code is the run terminal's (R1).

use std::io::Write;
use std::sync::Arc;

use futures_util::StreamExt;
use serde_json::json;
use tokio_util::sync::CancellationToken;

use crate::commands::client::{exit_for_terminal, render_human};
use crate::commands::dispatch::out;
use crate::commands::error::{human_message, CliError};
use crate::components::runtime::budget_from_limits;
use crate::contracts::approval::ApprovalRegistry;
use crate::contracts::config::Config;
use crate::contracts::run_service::RunService;
use crate::contracts::tool::ToolRegistry;
use crate::domain::approval::ApprovalOutcome;
use crate::domain::effort::Effort;
use crate::domain::event::RunEventKind;
use crate::domain::exit::Exit;
use crate::domain::message::Message;
use crate::domain::protocol::{Envelope, Event};
use crate::domain::request::RunRequest;
use crate::facades::config::{credential_missing, PROVIDER_KEY_ENV};
use crate::registry::app;

/// Boot is already done by `main`; this resolves the same engine and drives one run to its
/// terminal, rendering the event stream on stdout (human or `--json` NDJSON).
pub async fn run(
    prompt: &str,
    json_mode: bool,
    model: Option<String>,
    provider: Option<String>,
    effort: Option<Effort>,
    session_id: Option<String>,
    system_prompt: Option<String>,
) -> Result<Exit, CliError> {
    let config_cap = app::get::<Arc<dyn Config>>()
        .map_err(|e| CliError::internal(format!("config not registered: {e}")))?;
    let config = config_cap
        .app()
        .map_err(|e| CliError::config(human_message(&e)))?;
    config
        .validate()
        .map_err(|e| CliError::config(human_message(&e)))?;
    if credential_missing(&config) {
        return Err(CliError::config(format!(
            "a provider model is configured but {PROVIDER_KEY_ENV} is not set in the environment"
        )));
    }
    let policy = config_cap
        .policy(config.policy_profile_path.as_deref())
        .map_err(|e| CliError::config(human_message(&e)))?;

    let tool_registry = app::get::<Arc<dyn ToolRegistry>>()
        .map_err(|e| CliError::internal(format!("tool registry not registered: {e}")))?;
    let run_service = app::get::<Arc<dyn RunService>>()
        .map_err(|e| CliError::internal(format!("run service not registered: {e}")))?;
    let approvals = app::get::<Arc<dyn ApprovalRegistry>>()
        .map_err(|e| CliError::internal(format!("approval registry not registered: {e}")))?;

    let run_id = format!("oneshot-{}", crate::facades::random::hex(8));
    let request = RunRequest {
        run_id: run_id.clone(),
        messages: vec![Message::user(prompt)],
        tools: tool_registry.catalogue(),
        policy,
        budget: budget_from_limits(&config.limits),
        limits: config.limits.clone(),
        pricing: config.pricing.clone(),
        provider_details: json!({}),
        cwd: None,
        model,
        provider,
        effort,
        session_id,
        fallback_models: config.provider_fallback_models.clone(),
        system_prompt,
        context_policy: config.context_policy,
        context_windows: config.context_windows.clone(),
        context_policy_hook: None,
    };

    let mut stream = run_service.run(request, CancellationToken::new());
    while let Some(event) = stream.next().await {
        if let RunEventKind::ApprovalRequired { request } = &event.kind {
            // The one-shot has no terminal to ask a human: fail closed with an explicit denial
            // (never an implicit yes), matching the non-interactive client (R20).
            approvals.bind(&run_id, &request.token);
            let _ = approvals.respond(
                &run_id,
                request.tool_call.id.as_str(),
                &request.token,
                ApprovalOutcome::Denied,
            );
        }
        if json_mode {
            let envelope = Envelope::event(Event {
                run_id: run_id.clone(),
                seq: event.seq,
                event: event.kind.clone(),
            });
            let line = serde_json::to_string(&envelope)
                .map_err(|e| CliError::internal(format!("cannot encode event: {e}")))?;
            out(line)?;
        } else {
            render_human(&event.kind);
        }
        if crate::domain::protocol::is_terminal(&event.kind) {
            if !json_mode {
                let _ = std::io::stdout().flush();
            }
            return Ok(exit_for_terminal(&event.kind));
        }
    }
    Err(CliError::internal("the run ended without a terminal event"))
}
