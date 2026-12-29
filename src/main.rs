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
use innervate_rs::domain::config::AppConfig;
use innervate_rs::facades::config::FileConfig;

/// What `main` read once from the host's config file: the engine config plus, behind `mcp`, the
/// configured MCP server tables (D28). Both boot and `start`/`mcp serve` use this same value.
struct HostConfig {
    config: AppConfig,
    #[cfg(feature = "mcp")]
    mcp_servers: Vec<innervate_rs::facades::config::McpServerConfig>,
}

fn main() -> ExitCode {
    let cli = innervate_rs::commands::Cli::parse();

    // Bootstrap registers the capabilities (the daemon needs them; a client command is harmless to
    // bootstrap and keeps one entry path). The host's config is loaded **once** for a daemon start
    // and handed to both boot (the provider selection) and the pre-run step (policy, confinement,
    // limits). Every other command uses the configuration-free default.
    let host_config = if needs_host_config(&cli) {
        match load_host_config(&cli) {
            Ok(config) => Some(config),
            Err(error) => return error.report().into(),
        }
    } else {
        None
    };
    let started = match &host_config {
        Some(host) => {
            #[cfg(feature = "mcp")]
            {
                innervate_rs::boot::bootstrap_with_config_and_mcp(&host.config, &host.mcp_servers)
            }
            #[cfg(not(feature = "mcp"))]
            {
                innervate_rs::boot::bootstrap_with_config(&host.config)
            }
        }
        None => innervate_rs::boot::bootstrap(),
    };
    if let Err(error) = started {
        eprintln!("innervate: {error}");
        return error.exit().into();
    }

    // R15/D12: prepare the daemon before the async runtime creates its worker threads. Landlock
    // applies to the calling thread and everything it spawns afterwards, so this is the only point
    // at which the whole daemon (and every tool child) is covered by the domain. It is the single
    // explicit pre-run step in the lifecycle; everything else initialises lazily. A policy that
    // requires confinement and a kernel without Landlock fails here, before the socket binds.
    let daemon = if is_daemon_start(&cli) {
        match &host_config {
            Some(host) => match innervate_rs::commands::start::prepare_with_config(&host.config) {
                Ok(setup) => Some(setup),
                Err(error) => return error.report().into(),
            },
            None => {
                return innervate_rs::commands::error::CliError::internal(
                    "the daemon requires host configuration",
                )
                .report()
                .into();
            }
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
    let exit = runtime.block_on(innervate_rs::commands::dispatch::run(
        cli,
        daemon,
        host_config.map(|host| host.config),
    ));
    // D28/D17: the adapter owns every spawned MCP child; kill and reap them before the process
    // exits (covers `stop`, `-p`, `mcp serve` and early exits alike).
    #[cfg(feature = "mcp")]
    if let Ok(mcp) = innervate_rs::registry::app::get::<
        std::sync::Arc<innervate_rs::components::mcp::McpRuntime>,
    >() {
        mcp.shutdown();
    }
    exit
}

/// Load the host's config once (`--config` for a daemon start, else the XDG default).
///
/// The loader's errors are the CLI's config class (exit 3), even though the domain envelope only
/// carries a generic internal code.
fn load_host_config(cli: &Cli) -> Result<HostConfig, innervate_rs::commands::error::CliError> {
    let config_path = match &cli.command {
        Some(Command::Start(args)) => args.config.clone(),
        #[cfg(feature = "mcp")]
        Some(Command::Mcp(args)) => match &args.action {
            innervate_rs::commands::McpAction::Serve(serve) => serve.config.clone(),
        },
        _ => None,
    };
    let loaded = FileConfig::new(config_path)
        .load_bundle()
        .map_err(|error| {
            innervate_rs::commands::error::CliError::config(
                innervate_rs::commands::error::human_message(&error),
            )
        })?;
    Ok(HostConfig {
        config: loaded.config,
        #[cfg(feature = "mcp")]
        mcp_servers: loaded.mcp_servers,
    })
}

/// Whether this invocation serves the daemon (`start` or the hidden `--start` alias).
fn is_daemon_start(cli: &Cli) -> bool {
    cli.start_flag || matches!(cli.command, Some(Command::Start(_)))
}

/// Whether this invocation is the in-process one-shot (`-p`, D25).
fn is_oneshot(cli: &Cli) -> bool {
    cli.oneshot.is_some()
}

/// Commands that read the host config file (`start`, `-p`, `mcp serve`).
fn needs_host_config(cli: &Cli) -> bool {
    if is_daemon_start(cli) || is_oneshot(cli) {
        return true;
    }
    #[cfg(feature = "mcp")]
    if matches!(cli.command, Some(Command::Mcp(_))) {
        return true;
    }
    false
}
