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

use innervate_rs::commands::error::{human_message, CliError};
use innervate_rs::commands::{Cli, Command, ConfigArgs, SelectionArgs};
use innervate_rs::domain::config::AppConfig;
use innervate_rs::facades::config::FileConfig;

/// What `main` read once from the host's config file: the engine config plus, behind `mcp`, the
/// configured MCP server tables (D28). Both boot and `start`/`mcp serve` use this same value.
struct HostConfig {
    config: AppConfig,
    #[cfg(feature = "mcp")]
    mcp_servers: Vec<innervate_rs::contracts::config::McpServerConfig>,
}

fn main() -> ExitCode {
    let cli = innervate_rs::commands::Cli::parse();

    // D31: config-mirror/selection flags are only meaningful where config is loaded. A mirror
    // flag before a client subcommand is silently ignored otherwise; fail it loudly instead.
    if let Err(error) = reject_misplaced_config_flags(&cli) {
        return error.report().into();
    }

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
        None if is_replay(&cli) => {
            // `replay` reads recorded file logs directly (R26): a client command with no
            // daemon config, it boots the file-backed SessionStore regardless of the default
            // (memory) selection.
            let config = AppConfig {
                session_store: innervate_rs::domain::config::SessionStoreKind::File,
                ..AppConfig::default()
            };
            innervate_rs::boot::bootstrap_with_config(&config)
        }
        None => innervate_rs::boot::bootstrap(),
    };
    if let Err(error) = started {
        eprintln!("innervate: {error}");
        return error.exit().into();
    }

    // D31: `config init`/`config validate` are file/loader operations — booted so the command
    // resolves the `Fs` and `Config` capabilities instead of touching the OS directly. No daemon,
    // no socket.
    if let Some(Command::Config(config_command)) = &cli.command {
        return innervate_rs::commands::config::run(cli.json, cli.config.clone(), config_command);
    }

    // R15/D12: prepare the daemon before the async runtime creates its worker threads. Landlock
    // applies to the calling thread and everything it spawns afterwards, so this is the only point
    // at which the whole daemon (and every tool child) is covered by the domain. It is the single
    // explicit pre-run step in the lifecycle; everything else initialises lazily. A policy that
    // requires confinement and a kernel without Landlock fails here, before the socket binds.
    let daemon = if is_daemon_start(&cli) {
        match innervate_rs::commands::start::prepare() {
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
    let exit = runtime.block_on(innervate_rs::commands::dispatch::run(cli, daemon));
    // D28/D17: the adapter owns every spawned MCP child; kill and reap them before the process
    // exits (covers `stop`, `-p`, `mcp serve` and early exits alike).
    #[cfg(feature = "mcp")]
    if let Err(error) = innervate_rs::boot::shutdown_mcp() {
        eprintln!("innervate: {error}");
    }
    exit
}

/// Load the host's config once (`--config` for a daemon start, else the XDG default), folding the
/// CLI mirror layer (D31) in above env and file.
///
/// The loader's errors are the CLI's config class (exit 3), even though the domain envelope only
/// carries a generic internal code.
fn load_host_config(cli: &Cli) -> Result<HostConfig, CliError> {
    let (config_args, selection) = effective_config_args(cli);
    let overrides = config_args.to_overrides(&selection)?;
    let loaded = FileConfig::new(cli.config.clone())
        .load_bundle_with_cli(
            overrides,
            #[cfg(feature = "mcp")]
            config_args.to_mcp_servers()?,
        )
        .map_err(|error| CliError::config(human_message(&error)))?;
    Ok(HostConfig {
        config: loaded.config,
        #[cfg(feature = "mcp")]
        mcp_servers: loaded.mcp_servers,
    })
}

/// The mirror/selection flags for this invocation: the `start` subcommand's own args when it is a
/// subcommand, else the top-level `-p`/bare-prompt/`--start` path (D31).
fn effective_config_args(cli: &Cli) -> (ConfigArgs, SelectionArgs) {
    match &cli.command {
        Some(Command::Start(start)) => (start.config.clone(), start.selection.clone()),
        _ => (cli.config_args.clone(), cli.selection.clone()),
    }
}

/// D31: a mirror/selection flag must not be silently ignored. Mirror flags only apply where config
/// is loaded (`-p`, the `--start` alias, `start`'s own args, `config validate`); the `--model`/
/// `--provider`/`--effort` selection is per-run on the bare prompt and a config mirror on `-p`/
/// `start`. A flag in the wrong place is a usage error (exit 2) naming the flag.
fn reject_misplaced_config_flags(cli: &Cli) -> Result<(), CliError> {
    if cli.config_args.has_any() {
        let no_subcommand = cli.command.is_none();
        let loads_config = cli.oneshot.is_some() || cli.start_flag;
        if !(no_subcommand && loads_config) {
            let flag = cli
                .config_args
                .first_flag()
                .unwrap_or_else(|| "--config".to_string());
            return Err(CliError::usage(format!(
                "{flag} is a config mirror and only applies to `start`, `-p` and `config validate`"
            )));
        }
    }
    if cli.selection.has_any() && cli.command.is_some() {
        let flag = cli
            .selection
            .first_flag()
            .unwrap_or_else(|| "--model".to_string());
        return Err(CliError::usage(format!(
            "{flag} before a subcommand is not allowed; put it after the subcommand"
        )));
    }
    Ok(())
}

/// Whether this invocation serves the daemon (`start` or the hidden `--start` alias).
fn is_daemon_start(cli: &Cli) -> bool {
    cli.start_flag || matches!(cli.command, Some(Command::Start(_)))
}

/// Whether this invocation is the in-process one-shot (`-p`, D25).
fn is_oneshot(cli: &Cli) -> bool {
    cli.oneshot.is_some()
}

/// Whether this invocation is `replay` (the client-side file-log reader, R26).
fn is_replay(cli: &Cli) -> bool {
    matches!(cli.command, Some(Command::Replay { .. }))
}

/// Commands that read the host config file (`start`, `-p`, `mcp serve`, `replay`).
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
