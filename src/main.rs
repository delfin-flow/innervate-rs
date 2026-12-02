//! Thin binary entrypoint (R1): bootstrap, then dispatch to the CLI surface.

#![deny(unsafe_code)]
// D17/R32: panic is never control flow. Production code has no `unwrap`/`expect`/`panic!`/
// `todo!`/`unimplemented!`; unit tests keep them as the testing idiom, hence `not(test)`.
#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::todo,
        clippy::unimplemented
    )
)]

use clap::Parser;
use std::process::ExitCode;

use innervate_rs::commands::{Cli, Command};

fn main() -> ExitCode {
    let cli = innervate_rs::commands::Cli::parse();

    // Bootstrap registers the capabilities (the daemon needs them; a client command is
    // harmless to bootstrap and keeps one entry path). A daemon start resolves the host's
    // config first so the provider selection (`provider = "genai"` + `provider_model_id`)
    // can pick the real adapter; every other command uses the configuration-free default.
    let started = if is_daemon_start(&cli) {
        let config_path = match &cli.command {
            Some(Command::Start(args)) => args.config.clone(),
            _ => None,
        };
        innervate_rs::boot::bootstrap_with_config_path(config_path)
    } else {
        innervate_rs::boot::bootstrap()
    };
    if let Err(error) = started {
        // The config loader's errors are the CLI's config class (exit 3), even though the
        // domain envelope only carries a generic internal code.
        let is_config = error
            .detail()
            .and_then(|detail| detail.get("kind"))
            .and_then(|kind| kind.as_str())
            == Some("config");
        if is_config {
            return innervate_rs::commands::error::CliError::config(
                innervate_rs::commands::error::human_message(&error),
            )
            .report()
            .into();
        }
        eprintln!("innervate: {error}");
        return error.exit().into();
    }

    // R15/D12: prepare the daemon before the async runtime creates its worker threads. Landlock
    // applies to the calling thread and everything it spawns afterwards, so this is the only point
    // at which the whole daemon (and every tool child) is covered by the domain. The same call
    // loads config and policy, so neither is re-read after `restrict_self`. A policy that requires
    // confinement and a kernel without Landlock fails here, before the socket binds.
    let daemon = if is_daemon_start(&cli) {
        let config = match &cli.command {
            Some(Command::Start(args)) => args.config.clone(),
            _ => None,
        };
        match innervate_rs::commands::start::prepare(config) {
            Ok(setup) => Some(setup),
            Err(error) => return error.report().into(),
        }
    } else {
        None
    };

    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        // A startup failure is a typed exit code with a message on stderr (R1), never an unwind.
        Err(error) => {
            return innervate_rs::commands::error::CliError::internal(format!(
                "cannot start the async runtime: {error}"
            ))
            .report()
            .into();
        }
    };
    runtime.block_on(innervate_rs::commands::dispatch::run(cli, daemon))
}

/// Whether this invocation serves the daemon (`start` or the hidden `--start` alias).
fn is_daemon_start(cli: &Cli) -> bool {
    cli.start_flag || matches!(cli.command, Some(Command::Start(_)))
}
