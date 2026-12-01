//! Thin binary entrypoint (R1): bootstrap, then dispatch to the CLI surface.

#![deny(unsafe_code)]

use clap::Parser;
use std::process::ExitCode;

use innervate_rs::commands::{Cli, Command};

fn main() -> ExitCode {
    let cli = innervate_rs::commands::Cli::parse();

    // Bootstrap registers the capabilities (the daemon needs them; a client command is
    // harmless to bootstrap and keeps one entry path).
    if let Err(error) = innervate_rs::boot::bootstrap() {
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

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("build the tokio runtime");
    runtime.block_on(innervate_rs::commands::dispatch::run(cli, daemon))
}

/// Whether this invocation serves the daemon (`start` or the hidden `--start` alias).
fn is_daemon_start(cli: &Cli) -> bool {
    cli.start_flag || matches!(cli.command, Some(Command::Start(_)))
}
