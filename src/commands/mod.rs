//! The CLI surface (R1): one module per subcommand, thin handlers.
//!
//! Argument parsing lives here and nowhere else; every command is a thin resolver that
//! either serves the runtime (start) or connects as a client. No socket calls happen from
//! argument parsing.

pub mod banner;
pub mod dispatch;
pub mod error;
#[cfg(feature = "mcp")]
pub mod mcp;
pub mod oneshot;
pub mod start;

use clap::{Parser, Subcommand};
use std::path::PathBuf;

use crate::domain::effort::Effort;

#[derive(Parser)]
#[command(
    name = "innervate",
    version,
    about = "Embedded model boundary: a provider-neutral tool/run loop over the host's typed capability registry.",
    arg_required_else_help = true
)]
pub struct Cli {
    /// Emit machine-readable output (NDJSON for `run`; a JSON result for read commands).
    #[arg(long, global = true)]
    pub json: bool,

    /// Explicit config file path (default: $XDG_CONFIG_HOME/innervate/config.toml).
    /// Honoured by `start` and `-p`; `run` and client commands use the daemon's config.
    #[arg(long, global = true, value_name = "PATH")]
    pub config: Option<PathBuf>,

    /// Start the runtime in the foreground (same as the `start` subcommand; the proposal's
    /// `--start` spelling, kept as a hidden alias — the canonical form is `start`).
    #[arg(short = 's', long = "start", hide = true)]
    pub start_flag: bool,

    /// Prompt to run (when no subcommand is given, this is a `run`).
    #[arg(value_name = "PROMPT")]
    pub prompt: Option<String>,

    /// Run one prompt in-process (one-shot), render, and exit — no daemon, no socket (D25).
    #[arg(short = 'p', long = "prompt", value_name = "TEXT")]
    pub oneshot: Option<String>,

    /// Continue a named conversation transcript (`-p`/bare prompt; D30). Requires
    /// `session_store = "file"` for a one-shot.
    #[arg(long, value_name = "ID")]
    pub session: Option<String>,

    /// Per-run model/provider/effort overrides (also accepted by `run`).
    #[command(flatten)]
    pub selection: SelectionArgs,

    #[command(subcommand)]
    pub command: Option<Command>,
}

/// Shared per-run selection flags (D29). Flattened into the top-level CLI (so `-p` and the
/// bare-prompt form accept them) and into `run`.
#[derive(clap::Args, Clone, Debug, Default)]
pub struct SelectionArgs {
    /// Override the model for this run.
    #[arg(long, value_name = "MODEL")]
    pub model: Option<String>,

    /// Override the provider for this run (requires --model).
    #[arg(long, value_name = "PROVIDER")]
    pub provider: Option<String>,

    /// Override the reasoning effort for this run (off|minimal|low|medium|high|xhigh|max).
    #[arg(long, value_name = "EFFORT", value_parser = parse_effort)]
    pub effort: Option<Effort>,
}

/// Parse an effort word for clap, naming the valid words on failure (usage error, exit 2).
fn parse_effort(value: &str) -> Result<Effort, String> {
    value.parse()
}

#[derive(Subcommand)]
pub enum Command {
    /// Run a prompt (the primary command; also the default when no subcommand is given).
    Run(RunArgs),
    /// Run the runtime in the foreground (the daemon; bind the control socket and serve).
    Start,
    /// Shut the runtime down, cancelling in-flight runs.
    Stop,
    /// Cancel one run (distinct from `stop`: same event, smaller blast radius).
    Cancel {
        #[arg(value_name = "RUN_ID")]
        run_id: String,
    },
    /// Show the runtime status.
    Status,
    /// List the tool catalogue for a policy profile.
    Tools {
        #[arg(long, value_name = "PATH")]
        policy_profile: Option<PathBuf>,
    },
    /// List the runs the daemon knows plus the ones its session store recorded.
    Sessions,
    /// Replay a recorded run's event stream from its session log: no provider, no tools, no
    /// clock — deterministic event order, not a reproduction of the original timing (R26).
    Replay {
        #[arg(value_name = "RUN_ID")]
        run_id: String,
    },
    /// MCP edge adapter (D28): serve the registered tool catalogue over stdio.
    #[cfg(feature = "mcp")]
    Mcp(McpArgs),
}

#[cfg(feature = "mcp")]
#[derive(clap::Args)]
pub struct McpArgs {
    #[command(subcommand)]
    pub action: McpAction,
}

#[cfg(feature = "mcp")]
#[derive(Subcommand)]
pub enum McpAction {
    /// Serve the registered innervate tools over stdio MCP (no daemon or socket).
    Serve(McpServeArgs),
}

#[cfg(feature = "mcp")]
#[derive(clap::Args)]
pub struct McpServeArgs {
    /// Policy profile overriding the config's `policy_profile_path`.
    #[arg(long, value_name = "PATH")]
    pub policy_profile: Option<PathBuf>,
}

#[derive(clap::Args)]
pub struct RunArgs {
    /// Prompt words, joined with spaces.
    #[arg(value_name = "PROMPT")]
    pub prompt: Vec<String>,

    /// Prompt as a single flag value.
    #[arg(long = "prompt", value_name = "TEXT")]
    pub prompt_text: Option<String>,

    /// Never prompt for an approval: a call the policy gates fails the run closed (exit 6).
    #[arg(long)]
    pub non_interactive: bool,

    /// Answer every approval with an explicit, audited allow — a host decision, not a
    /// default. The decision is recorded as `auto_approved` in the session log.
    #[arg(long, conflicts_with = "non_interactive")]
    pub auto_approve: bool,

    /// Continue a named conversation transcript across runs (D30).
    #[arg(long, value_name = "ID")]
    pub session: Option<String>,

    /// Per-run model/provider/effort overrides (D29).
    #[command(flatten)]
    pub selection: SelectionArgs,
}
