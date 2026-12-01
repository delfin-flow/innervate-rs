//! CLI dispatch: route parsed arguments to the thin command handlers (R1).

use std::process::ExitCode;

use serde_json::{json, Value};

use crate::commands::error::CliError;
use crate::commands::start::DaemonSetup;
use crate::commands::{Cli, Command, RunArgs};
use crate::components::client::{ApprovalMode, Client};
use crate::domain::exit::Exit;

/// Route the parsed command. `daemon` carries the config/policy already loaded and the kernel
/// boundary already applied by `main` (R15/D12); every non-daemon command ignores it.
pub async fn run(cli: Cli, daemon: Option<DaemonSetup>) -> ExitCode {
    if cli.start_flag {
        return finish(serve_daemon(daemon).await);
    }

    match cli.command {
        Some(Command::Start(_)) => finish(serve_daemon(daemon).await),
        Some(Command::Run(args)) => finish_run(run_prompt(cli.json, args).await),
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
        None => match cli.prompt {
            Some(prompt) => finish_run(
                run_prompt(
                    cli.json,
                    RunArgs {
                        prompt: vec![prompt],
                        prompt_text: None,
                        non_interactive: false,
                        auto_approve: false,
                    },
                )
                .await,
            ),
            None => ExitCode::from(Exit::Usage),
        },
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

async fn run_prompt(json_mode: bool, args: RunArgs) -> Result<Exit, CliError> {
    let prompt = resolve_prompt(&args)?;
    let mode = ApprovalMode::requested(json_mode, args.non_interactive, args.auto_approve);
    let mut client = Client::connect().await?;
    client
        .run(&prompt, json_mode, mode)
        .await
        .map_err(CliError::from)
}

async fn run_control(json_mode: bool, method: &str, params: Option<Value>) -> Result<(), CliError> {
    let mut client = Client::connect().await?;
    let result = client.request(method, params).await?;
    if json_mode {
        println!(
            "{}",
            serde_json::to_string(&json!({
                "schema_version": crate::domain::protocol::SCHEMA_VERSION,
                "type": "result",
                "result": result,
            }))
            .unwrap_or_default()
        );
    } else {
        render_result(method, &result);
    }
    Ok(())
}

fn render_result(method: &str, result: &Value) {
    match method {
        "runtime.stop" => eprintln!("innervate: runtime stopping"),
        "runs.cancel" => eprintln!("innervate: run cancelled"),
        "runtime.status" => {
            println!(
                "instance: {}",
                result["instance_id"].as_str().unwrap_or("?")
            );
            println!(
                "protocol: v{}",
                result["protocol_version"].as_u64().unwrap_or(0)
            );
            // R15: the boundary the kernel is actually enforcing, not the configured intent.
            let confinement = &result["confinement"];
            match (confinement["state"].as_str(), confinement["abi"].as_u64()) {
                (Some(state), Some(abi)) => {
                    println!("confinement: {state} (landlock abi v{abi})")
                }
                (Some(state), None) => println!("confinement: {state}"),
                _ => {}
            }
            for run in result["runs"]
                .as_array()
                .map(|a| a.as_slice())
                .unwrap_or(&[])
            {
                println!(
                    "run {}: {}",
                    run["run_id"].as_str().unwrap_or("?"),
                    run["state"].as_str().unwrap_or("?")
                );
            }
        }
        "tools.list" => {
            for tool in result["tools"]
                .as_array()
                .map(|a| a.as_slice())
                .unwrap_or(&[])
            {
                println!(
                    "{} — {}",
                    tool["name"].as_str().unwrap_or("?"),
                    tool["description"].as_str().unwrap_or("?")
                );
            }
        }
        "sessions.list" => {
            for session in result["sessions"]
                .as_array()
                .map(|a| a.as_slice())
                .unwrap_or(&[])
            {
                println!(
                    "{}: {}",
                    session["run_id"].as_str().unwrap_or("?"),
                    session["state"].as_str().unwrap_or("?")
                );
            }
        }
        _ => {
            println!(
                "{}",
                serde_json::to_string_pretty(result).unwrap_or_default()
            );
        }
    }
}
