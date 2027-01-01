//! CLI dispatch: route parsed arguments to the thin command handlers (R1).

use std::process::ExitCode;
use std::sync::Arc;

use serde_json::{json, Value};

use crate::commands::client::{ApprovalMode, Client};
use crate::commands::error::{human_message, CliError};
use crate::commands::start::DaemonSetup;
use crate::commands::{Cli, Command, RunArgs, SelectionArgs};
use crate::contracts::config::Config;
use crate::contracts::control::Control;
use crate::contracts::session::SessionStore;
use crate::domain::config::SessionStoreKind;
use crate::domain::exit::Exit;
use crate::domain::session::{SessionEntry, SessionEntryKind};
use crate::domain::session_id::{is_valid_session_id, SESSION_ID_RULES};
use crate::registry::app;

/// Route the parsed command. `daemon` carries the config/policy already loaded and the kernel
/// boundary already applied by `main` (R15/D12); `host_config` carries the config loaded for a
/// daemon start or the `-p` one-shot (D25). Every other command ignores both.
pub async fn run(cli: Cli, daemon: Option<DaemonSetup>) -> ExitCode {
    if let Some(prompt) = cli.oneshot.clone() {
        let config_cap = match app::get::<Arc<dyn Config>>() {
            Ok(config) => config,
            Err(error) => {
                return finish(Err(CliError::internal(format!(
                    "config not registered: {error}"
                ))))
            }
        };
        let config = match config_cap.app() {
            Ok(config) => config,
            Err(error) => return finish(Err(CliError::config(human_message(&error)))),
        };
        if let Err(error) = validate_session(cli.session.as_deref()) {
            return finish(Err(error));
        }
        if cli.session.is_some() && config.session_store != SessionStoreKind::File {
            return finish(Err(CliError::config(
                "-p --session requires session_store = \"file\": a memory session store \
                 cannot continue a transcript across invocations",
            )));
        }
        // D31: on `-p` the `--provider`/`--model`/`--effort` selection is a config mirror, already
        // folded into the boot config by `main`. The run uses the boot provider/model and the
        // boot default effort.
        return finish_run(
            crate::commands::oneshot::run(
                &prompt,
                cli.json,
                None,
                None,
                config.provider_effort,
                cli.session.clone(),
                cli.system_prompt.clone(),
            )
            .await,
        );
    }

    if cli.start_flag {
        return finish(serve_daemon(daemon).await);
    }

    let selection = cli.selection.clone();
    let cli_session = cli.session.clone();
    match cli.command {
        Some(Command::Start(_)) => finish(serve_daemon(daemon).await),
        Some(Command::Run(mut args)) => {
            if args.session.is_none() {
                args.session = cli_session;
            }
            if args.system_prompt.is_none() {
                args.system_prompt = cli.system_prompt.clone();
            }
            finish_run(run_prompt(cli.json, args).await)
        }
        Some(Command::Stop) => finish(run_control(cli.json, "runtime.stop", None).await),
        Some(Command::Cancel { run_id }) => {
            finish(run_control(cli.json, "runs.cancel", Some(json!({ "run_id": run_id }))).await)
        }
        Some(Command::Status) => finish(run_control(cli.json, "runtime.status", None).await),
        Some(Command::Tools { policy_profile }) => finish(
            run_control(
                cli.json,
                "tools.list",
                policy_profile.map(|p| json!({ "policy_profile": p.to_string_lossy() })),
            )
            .await,
        ),
        Some(Command::Sessions) => finish(run_control(cli.json, "sessions.list", None).await),
        Some(Command::Replay { run_id }) => finish(replay(cli.json, &run_id)),
        Some(Command::Config(_)) => {
            // `main` handles `config init`/`config validate` before dispatch; reaching this is a
            // programming error, never a user path.
            finish(Err(CliError::internal(
                "config must be handled before dispatch",
            )))
        }
        #[cfg(feature = "mcp")]
        Some(Command::Mcp(args)) => finish(mcp_serve(&args).await),
        None => match cli.prompt {
            Some(prompt) => finish_run(
                run_prompt(
                    cli.json,
                    RunArgs {
                        prompt: vec![prompt],
                        prompt_text: None,
                        non_interactive: false,
                        auto_approve: false,
                        session: cli_session,
                        system_prompt: cli.system_prompt.clone(),
                        fallback_model: Vec::new(),
                        selection,
                    },
                )
                .await,
            ),
            None => ExitCode::from(Exit::Usage),
        },
    }
}

/// `mcp serve` uses the config `main` loaded once (and booted with), never re-reads it.
#[cfg(feature = "mcp")]
async fn mcp_serve(args: &crate::commands::McpArgs) -> Result<(), CliError> {
    match &args.action {
        crate::commands::McpAction::Serve(serve_args) => {
            crate::commands::mcp::serve_command(serve_args).await
        }
    }
}

/// The daemon must have been prepared before the async runtime existed; reaching this without a
/// setup means the caller bypassed `main`, which would silently skip confinement.
async fn serve_daemon(daemon: Option<DaemonSetup>) -> Result<(), CliError> {
    let setup = daemon.ok_or_else(|| {
        CliError::internal(
            "the daemon must be prepared before the async runtime starts (kernel confinement)",
        )
    })?;
    crate::commands::start::serve(setup).await
}

fn finish(result: Result<(), CliError>) -> ExitCode {
    match result {
        Ok(()) => ExitCode::from(Exit::Ok),
        Err(error) => ExitCode::from(error.report()),
    }
}

/// A run's terminal event already rendered its failure; the exit code is returned as-is.
fn finish_run(result: Result<Exit, CliError>) -> ExitCode {
    match result {
        Ok(exit) => ExitCode::from(exit),
        Err(error) => ExitCode::from(error.report()),
    }
}

fn resolve_control() -> Result<Arc<dyn Control>, CliError> {
    app::get::<Arc<dyn Control>>()
        .map(|holder| (*holder).clone())
        .map_err(|e| CliError::internal(format!("control not registered: {e}")))
}

/// Resolve the prompt from the argument, `--prompt`, then stdin — a run with no prompt is a
/// usage error, never a hang (R1).
fn resolve_prompt(args: &RunArgs) -> Result<String, CliError> {
    if let Some(text) = &args.prompt_text {
        return Ok(text.clone());
    }
    if !args.prompt.is_empty() {
        return Ok(args.prompt.join(" "));
    }
    use std::io::IsTerminal;
    if !std::io::stdin().is_terminal() {
        let mut buf = String::new();
        if std::io::Read::read_to_string(&mut std::io::stdin(), &mut buf).is_ok() {
            let trimmed = buf.trim().to_string();
            if !trimmed.is_empty() {
                return Ok(trimmed);
            }
        }
    }
    Err(CliError::usage(
        "run requires a prompt (positional argument, --prompt, or stdin)",
    ))
}

/// D29: `--provider` without `--model` is a usage error (exit 2) on every run surface.
fn validate_selection(selection: &SelectionArgs) -> Result<(), CliError> {
    if selection.provider.is_some() && selection.model.is_none() {
        return Err(CliError::usage("--provider requires --model"));
    }
    Ok(())
}

/// D30: a session id is validated client-side before anything is sent or written; a malformed
/// id is a usage error (exit 2).
fn validate_session(session_id: Option<&str>) -> Result<(), CliError> {
    if let Some(id) = session_id {
        if !is_valid_session_id(id) {
            return Err(CliError::usage(format!(
                "invalid --session id {id:?}: {SESSION_ID_RULES}"
            )));
        }
    }
    Ok(())
}

async fn run_prompt(json_mode: bool, args: RunArgs) -> Result<Exit, CliError> {
    validate_selection(&args.selection)?;
    validate_session(args.session.as_deref())?;
    let prompt = resolve_prompt(&args)?;
    let mode = ApprovalMode::requested(json_mode, args.non_interactive, args.auto_approve);
    let control = resolve_control()?;
    let mut client = Client::connect(&control).await?;
    announce_target(&client);
    client
        .run(
            &prompt,
            json_mode,
            mode,
            args.selection.model.as_deref(),
            args.selection.provider.as_deref(),
            args.selection.effort,
            args.session.as_deref(),
            args.system_prompt.as_deref(),
            &args.fallback_model,
        )
        .await
        .map_err(CliError::from)
}

/// A buffered stdout renderer: `render_result` builds the whole report first and emits it once,
/// so a closed pipe is a single handled write rather than a panic inside a `println!`.
#[derive(Default)]
struct Render {
    buffer: String,
}

impl Render {
    fn line(&mut self, args: std::fmt::Arguments<'_>) {
        use std::fmt::Write;
        let _ = writeln!(self.buffer, "{args}");
    }

    fn buffer(&self) -> &str {
        &self.buffer
    }
}

/// Name the runtime a client is talking to, on stderr (D19: two instances must never be
/// ambiguous). stderr, so `--json` and piped output keep a clean result stream (R1).
fn announce_target(client: &Client) {
    let instance = if client.instance_id().is_empty() {
        "unknown"
    } else {
        client.instance_id()
    };
    eprintln!(
        "innervate: target instance {instance} at {}",
        client.socket_path().display()
    );
}

/// Write one line to stdout, treating a closed pipe as a normal end of output.
///
/// `println!` panics on `EPIPE`, so `innervate replay … | head` would abort the process (D17:
/// no panic points in orchestration). A consumer that stopped reading is not an error.
pub(crate) fn out(line: impl AsRef<str>) -> Result<(), CliError> {
    use std::io::Write;
    let mut stdout = std::io::stdout();
    match writeln!(stdout, "{}", line.as_ref()) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::BrokenPipe => Ok(()),
        Err(error) => Err(CliError::internal(format!(
            "cannot write to stdout: {error}"
        ))),
    }
}

async fn run_control(json_mode: bool, method: &str, params: Option<Value>) -> Result<(), CliError> {
    let control = resolve_control()?;
    let mut client = Client::connect(&control).await?;
    announce_target(&client);
    let result = client.request(method, params).await?;
    if json_mode {
        out(serde_json::to_string(&json!({
            "schema_version": crate::domain::protocol::SCHEMA_VERSION,
            "type": "result",
            "result": result,
        }))
        .unwrap_or_default())?;
    } else {
        render_result(method, &result)?;
    }
    Ok(())
}

/// `replay` reads the recorded log through the registered [`SessionStore`] contract — it is a
/// client command with no daemon: the entries are the whole input, so a provider, a tool
/// catalogue and a clock are all absent (R26). The output is the live envelope shape, one per
/// recorded entry in append order.
fn replay(json_mode: bool, run_id: &str) -> Result<(), CliError> {
    let store = app::get::<Arc<dyn SessionStore>>()
        .map_err(|e| CliError::internal(format!("session store not registered: {e}")))?;
    let entries = store.replay(run_id).map_err(replay_error)?;
    if json_mode {
        for (seq, entry) in entries.iter().enumerate() {
            let envelope = json!({
                "schema_version": crate::domain::protocol::SCHEMA_VERSION,
                "type": "event",
                "run_id": run_id,
                "seq": seq as u64,
                "event": entry.kind,
            });
            out(serde_json::to_string(&envelope).unwrap_or_default())?;
        }
        return Ok(());
    }
    out(format!(
        "replay {run_id}: {} recorded entr{}",
        entries.len(),
        if entries.len() == 1 { "y" } else { "ies" }
    ))?;
    for (seq, entry) in entries.iter().enumerate() {
        out(format!(
            "#{seq} {:<17} {}",
            entry.kind.tag(),
            summarise(entry)
        ))?;
    }
    Ok(())
}

/// A malformed run id is a usage error; a missing or corrupt log is a storage error (R1).
fn replay_error(error: crate::domain::error::Error) -> CliError {
    let kind = error
        .detail()
        .and_then(|detail| detail.get("kind"))
        .and_then(|kind| kind.as_str());
    match kind {
        Some("session_invalid_run_id") => {
            CliError::usage(crate::commands::error::human_message(&error))
        }
        _ => CliError::from(error),
    }
}

/// One compact line of what an entry recorded — never the raw shape of a tool's output, only
/// what a human reads a log for.
fn summarise(entry: &SessionEntry) -> String {
    match &entry.kind {
        SessionEntryKind::Input(message) | SessionEntryKind::Assistant(message) => {
            match &message.content {
                crate::domain::message::MessageContent::Text { text } => {
                    format!("{:?}: {}", message.role, snippet(text))
                }
                crate::domain::message::MessageContent::ToolCalls { calls } => {
                    format!("{:?}: {} tool call(s)", message.role, calls.len())
                }
                crate::domain::message::MessageContent::ToolResult(result) => {
                    format!("{:?}: {}", message.role, result.call_id)
                }
            }
        }
        SessionEntryKind::ProviderSelected(selection) => match selection.effort {
            Some(effort) => format!(
                "{}/{} effort {}",
                selection.provider, selection.model, effort
            ),
            None => format!("{}/{}", selection.provider, selection.model),
        },
        SessionEntryKind::PolicyRecorded(snapshot) => {
            let tools = snapshot
                .allowed_tools
                .as_ref()
                .map(|tools| tools.len().to_string())
                .unwrap_or_else(|| "all".to_string());
            format!(
                "tools: {tools}, read_only: {}, approval: {}, network: {}",
                snapshot.read_only, snapshot.require_approval, snapshot.network_allowed
            )
        }
        SessionEntryKind::ToolCall(call) => format!("{}({})", call.name, call.id),
        SessionEntryKind::PolicyDecision { call_id, decision } => match decision {
            crate::domain::policy::PolicyDecision::Allow => format!("{call_id}: allow"),
            crate::domain::policy::PolicyDecision::Deny { reason } => {
                format!("{call_id}: deny — {reason}")
            }
            crate::domain::policy::PolicyDecision::RequireApproval { reason } => {
                format!("{call_id}: require approval — {reason}")
            }
        },
        SessionEntryKind::ApprovalResolved { call_id, outcome } => {
            format!("{call_id}: {}", outcome.as_wire_str())
        }
        SessionEntryKind::ToolResult(result) => {
            format!(
                "{}: {} bytes",
                result.call_id,
                serde_json::to_string(&result.output)
                    .map(|s| s.len())
                    .unwrap_or(0)
            )
        }
        SessionEntryKind::ProviderLimited { reason, wait_ms } => {
            format!("{reason}: wait {wait_ms} ms")
        }
        SessionEntryKind::ProviderFallback { from, to, reason } => {
            format!("{from} -> {to} ({reason})")
        }
        SessionEntryKind::ContextPolicy {
            policy,
            window_tokens,
            estimated_tokens_in,
            estimated_tokens_out,
            removed_tool_results,
            removed_messages,
        } => {
            let window = window_tokens
                .map(|tokens| format!("window {tokens}"))
                .unwrap_or_else(|| "no window".to_string());
            format!(
                "{policy}: {estimated_tokens_in} -> {estimated_tokens_out} tokens ({window}), removed {removed_tool_results} tool result(s) / {removed_messages} message(s)"
            )
        }
        SessionEntryKind::TurnUsage {
            turn,
            provider,
            model,
            usage,
            cost_micros,
        } => {
            let cost = cost_micros
                .map(|micros| format!(" cost {micros} micros"))
                .unwrap_or_default();
            format!(
                "turn {turn} {provider}/{model}: in {:?} out {:?} cache_read {:?}{cost}",
                usage.input_tokens, usage.output_tokens, usage.cache_read_tokens
            )
        }
        SessionEntryKind::SpendLimit {
            cap, limit, used, ..
        } => format!("{cap}: used {used} / limit {limit}"),
        SessionEntryKind::Outcome {
            stop_reason,
            usage,
            error,
        } => match error {
            Some(code) => format!("failed: {}", code.code()),
            None => format!(
                "{stop_reason:?} (in {:?}, out {:?})",
                usage.input_tokens, usage.output_tokens
            ),
        },
    }
}

/// The first ~60 characters of a message, on one line.
fn snippet(text: &str) -> String {
    let flattened: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if flattened.chars().count() <= 60 {
        return flattened;
    }
    let head: String = flattened.chars().take(57).collect();
    format!("{head}…")
}

fn render_result(method: &str, result: &Value) -> Result<(), CliError> {
    let mut sink = Render::default();
    match method {
        "runtime.stop" => eprintln!("innervate: runtime stopping"),
        "runs.cancel" => eprintln!("innervate: run cancelled"),
        "runtime.status" => {
            sink.line(format_args!(
                "instance: {}",
                result["instance_id"].as_str().unwrap_or("?")
            ));
            sink.line(format_args!(
                "socket: {}",
                result["socket_path"].as_str().unwrap_or("?")
            ));
            sink.line(format_args!(
                "protocol: v{}",
                result["protocol_version"].as_u64().unwrap_or(0)
            ));
            // R15: the boundary the kernel is actually enforcing, not the configured intent.
            let confinement = &result["confinement"];
            match (confinement["state"].as_str(), confinement["abi"].as_u64()) {
                (Some(state), Some(abi)) => {
                    sink.line(format_args!("confinement: {state} (landlock abi v{abi})"));
                }
                (Some(state), None) => sink.line(format_args!("confinement: {state}")),
                _ => {}
            }
            // D17: a module that failed to construct or panicked is named here, never omitted.
            for module in result["modules"]
                .as_array()
                .map(|a| a.as_slice())
                .unwrap_or(&[])
            {
                if module["healthy"].as_bool() == Some(false) {
                    sink.line(format_args!(
                        "module {}: unavailable",
                        module["name"].as_str().unwrap_or("?")
                    ));
                }
            }
            for run in result["runs"]
                .as_array()
                .map(|a| a.as_slice())
                .unwrap_or(&[])
            {
                sink.line(format_args!(
                    "run {}: {}",
                    run["run_id"].as_str().unwrap_or("?"),
                    run["state"].as_str().unwrap_or("?")
                ));
            }
        }
        "tools.list" => {
            for tool in result["tools"]
                .as_array()
                .map(|a| a.as_slice())
                .unwrap_or(&[])
            {
                sink.line(format_args!(
                    "{} — {}",
                    tool["name"].as_str().unwrap_or("?"),
                    tool["description"].as_str().unwrap_or("?")
                ));
            }
        }
        "sessions.list" => {
            for session in result["sessions"]
                .as_array()
                .map(|a| a.as_slice())
                .unwrap_or(&[])
            {
                let entries = session["entries"]
                    .as_u64()
                    .map(|n| format!(" ({n} entries)"))
                    .unwrap_or_default();
                sink.line(format_args!(
                    "{}: {}{entries}",
                    session["run_id"].as_str().unwrap_or("?"),
                    session["state"].as_str().unwrap_or("?")
                ));
            }
        }
        _ => {
            sink.line(format_args!(
                "{}",
                serde_json::to_string_pretty(result).unwrap_or_default()
            ));
        }
    }
    out(sink.buffer())
}
