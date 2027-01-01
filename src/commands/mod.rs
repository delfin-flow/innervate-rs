//! The CLI surface (R1): one module per subcommand, thin handlers.
//!
//! Argument parsing lives here and nowhere else; every command is a thin resolver that
//! either serves the runtime (start) or connects as a client. No socket calls happen from
//! argument parsing.

pub mod banner;
pub mod client;
pub mod config;
pub mod dispatch;
pub mod error;
#[cfg(feature = "mcp")]
pub mod mcp;
pub mod oneshot;
pub mod start;

use std::path::PathBuf;

use clap::{Parser, Subcommand};
use serde::Deserialize;

use crate::commands::error::{human_message, CliError};
use crate::domain::config::{ConfigOverrides, ProviderSelection, SessionStoreKind};
use crate::domain::confinement::ConfinementMode;
use crate::domain::context::{ContextPolicyMode, ContextWindowTable};
use crate::domain::effort::Effort;
use crate::domain::expert::ExpertProfile;
use crate::domain::pricing::{PriceRates, PricingTable};
use crate::domain::request::ModelSelection;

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

    /// Per-run system prompt for `-p`/the bare prompt (D40): placed at the front of the
    /// provider request and never written to the stored conversation transcript.
    #[arg(long = "system-prompt", value_name = "TEXT")]
    pub system_prompt: Option<String>,

    /// Config mirrors (D31): every config option as a CLI flag, the highest config layer on
    /// `start`, `-p` and `config validate`.
    #[command(flatten)]
    pub config_args: ConfigArgs,

    /// Per-run model/provider/effort overrides (D29; config mirrors on `start`/`-p`).
    #[command(flatten)]
    pub selection: SelectionArgs,

    #[command(subcommand)]
    pub command: Option<Command>,
}

/// Shared per-run selection flags (D29). Flattened into the top-level CLI (so `-p` and the
/// bare-prompt form accept them), into `start` (as config mirrors, D31) and into `run` (as
/// per-run overrides).
#[derive(clap::Args, Clone, Debug, Default)]
pub struct SelectionArgs {
    /// Override the model for this run.
    #[arg(long, value_name = "MODEL")]
    pub model: Option<String>,

    /// Override the provider for this run (requires --model on `run`).
    #[arg(long, value_name = "PROVIDER")]
    pub provider: Option<String>,

    /// Override the reasoning effort for this run (off|minimal|low|medium|high|xhigh|max).
    #[arg(long, value_name = "EFFORT", value_parser = parse_effort)]
    pub effort: Option<Effort>,
}

impl SelectionArgs {
    /// The first set selection flag, for a usage diagnostic.
    pub fn first_flag(&self) -> Option<String> {
        if self.model.is_some() {
            return Some("--model".to_string());
        }
        if self.provider.is_some() {
            return Some("--provider".to_string());
        }
        if self.effort.is_some() {
            return Some("--effort".to_string());
        }
        None
    }

    /// Whether any selection flag is set.
    pub fn has_any(&self) -> bool {
        self.first_flag().is_some()
    }
}

/// The CLI mirror of every config option (D31). Flattened into the top-level `Cli` (for `-p`/
/// the bare prompt) and into `StartArgs`/`config validate`. A repeated structured flag replaces
/// the file's whole block for that option.
#[derive(clap::Args, Clone, Debug, Default)]
pub struct ConfigArgs {
    /// The ordered model fallback chain (`provider_fallback_models`, D33). Repeated flags
    /// replace the file's whole list.
    #[arg(long = "fallback-model", value_name = "MODEL")]
    pub fallback_model: Vec<String>,

    /// A local model server base URL (`provider_base_url`).
    #[arg(long = "provider-base-url", value_name = "URL")]
    pub provider_base_url: Option<String>,

    /// Path to a host-owned policy profile (`policy_profile_path`).
    #[arg(long = "policy-profile", value_name = "PATH")]
    pub policy_profile: Option<PathBuf>,

    /// Where sessions are stored (`session_store`): memory or file.
    #[arg(long = "session-store", value_name = "KIND", value_parser = parse_session_store)]
    pub session_store: Option<SessionStoreKind>,

    /// Kernel confinement backend (`confinement`): off or landlock.
    #[arg(long = "confinement", value_name = "MODE", value_parser = parse_confinement)]
    pub confinement: Option<ConfinementMode>,

    /// Engine context policy (`context_policy`): prune or none (D38).
    #[arg(long = "context-policy", value_name = "MODE", value_parser = parse_context_policy)]
    pub context_policy: Option<ContextPolicyMode>,

    /// Maximum turns per run (`[limits] max_turns`).
    #[arg(long = "max-turns", value_name = "N")]
    pub max_turns: Option<u64>,
    /// Maximum tool calls per run (`[limits] max_tool_calls`).
    #[arg(long = "max-tool-calls", value_name = "N")]
    pub max_tool_calls: Option<u64>,
    /// Maximum tool calls in flight at once (`[limits] max_outstanding_calls`).
    #[arg(long = "max-outstanding-calls", value_name = "N")]
    pub max_outstanding_calls: Option<u64>,
    /// Bounded approval wait in milliseconds (`[limits] approval_wait_ms`).
    #[arg(long = "approval-wait-ms", value_name = "MS")]
    pub approval_wait_ms: Option<u64>,
    /// Whole-run wall deadline in milliseconds (`[limits] run_deadline_ms`).
    #[arg(long = "run-deadline-ms", value_name = "MS")]
    pub run_deadline_ms: Option<u64>,
    /// Per-tool wall deadline in milliseconds (`[limits] tool_deadline_ms`).
    #[arg(long = "tool-deadline-ms", value_name = "MS")]
    pub tool_deadline_ms: Option<u64>,
    /// Cumulative provider-limit wait budget (`[limits] provider_retry_budget_ms`).
    #[arg(long = "provider-retry-budget-ms", value_name = "MS")]
    pub provider_retry_budget_ms: Option<u64>,
    /// Cumulative token cap (`[limits] max_total_tokens`).
    #[arg(long = "max-total-tokens", value_name = "N")]
    pub max_total_tokens: Option<u64>,
    /// Cumulative cost cap in micro-units (`[limits] max_cost_micros`).
    #[arg(long = "max-cost-micros", value_name = "N")]
    pub max_cost_micros: Option<u64>,
    /// Cumulative provider input bytes (`[limits] max_bytes_in`).
    #[arg(long = "max-bytes-in", value_name = "N")]
    pub max_bytes_in: Option<u64>,
    /// Cumulative provider output bytes (`[limits] max_bytes_out`).
    #[arg(long = "max-bytes-out", value_name = "N")]
    pub max_bytes_out: Option<u64>,
    /// Per-subprocess CPU rlimit in milliseconds (`[limits] max_subprocess_cpu_ms`).
    #[arg(long = "max-subprocess-cpu-ms", value_name = "MS")]
    pub max_subprocess_cpu_ms: Option<u64>,
    /// Per-subprocess virtual-memory rlimit in bytes (`[limits] max_subprocess_memory_bytes`).
    #[arg(long = "max-subprocess-memory-bytes", value_name = "N")]
    pub max_subprocess_memory_bytes: Option<u64>,

    /// One `[pricing]` entry as JSON: `{provider, model, input?, output?, cache_read?,
    /// cache_write?}`. Replaces the file's whole `[pricing]` block.
    #[arg(long = "price", value_name = "JSON", value_parser = parse_price)]
    price: Vec<PriceJson>,

    /// One `[context_windows]` entry as JSON: `{provider, model, tokens}` (D38). Replaces the
    /// file's whole `context_windows` table.
    #[arg(long = "context-window", value_name = "JSON", value_parser = parse_context_window)]
    context_window: Vec<ContextWindowJson>,

    /// One `[[expert]]` profile as JSON. Replaces the file's whole `[[expert]]` block.
    #[arg(long = "expert", value_name = "JSON", value_parser = parse_expert)]
    expert: Vec<ExpertJson>,

    /// One `[[mcp_server]]` table as JSON: `{name, command, args?}` (only with the `mcp`
    /// feature). Replaces the file's whole `[[mcp_server]]` block.
    #[cfg(feature = "mcp")]
    #[arg(long = "mcp-server", value_name = "JSON", value_parser = parse_mcp_server)]
    mcp_server: Vec<McpServerJson>,
}

impl ConfigArgs {
    /// The first set mirror flag, for a usage diagnostic.
    pub fn first_flag(&self) -> Option<String> {
        if !self.fallback_model.is_empty() {
            return Some("--fallback-model".to_string());
        }
        if self.provider_base_url.is_some() {
            return Some("--provider-base-url".to_string());
        }
        if self.policy_profile.is_some() {
            return Some("--policy-profile".to_string());
        }
        if self.session_store.is_some() {
            return Some("--session-store".to_string());
        }
        if self.confinement.is_some() {
            return Some("--confinement".to_string());
        }
        if self.context_policy.is_some() {
            return Some("--context-policy".to_string());
        }
        if self.max_turns.is_some() {
            return Some("--max-turns".to_string());
        }
        if self.max_tool_calls.is_some() {
            return Some("--max-tool-calls".to_string());
        }
        if self.max_outstanding_calls.is_some() {
            return Some("--max-outstanding-calls".to_string());
        }
        if self.approval_wait_ms.is_some() {
            return Some("--approval-wait-ms".to_string());
        }
        if self.run_deadline_ms.is_some() {
            return Some("--run-deadline-ms".to_string());
        }
        if self.tool_deadline_ms.is_some() {
            return Some("--tool-deadline-ms".to_string());
        }
        if self.provider_retry_budget_ms.is_some() {
            return Some("--provider-retry-budget-ms".to_string());
        }
        if self.max_total_tokens.is_some() {
            return Some("--max-total-tokens".to_string());
        }
        if self.max_cost_micros.is_some() {
            return Some("--max-cost-micros".to_string());
        }
        if self.max_bytes_in.is_some() {
            return Some("--max-bytes-in".to_string());
        }
        if self.max_bytes_out.is_some() {
            return Some("--max-bytes-out".to_string());
        }
        if self.max_subprocess_cpu_ms.is_some() {
            return Some("--max-subprocess-cpu-ms".to_string());
        }
        if self.max_subprocess_memory_bytes.is_some() {
            return Some("--max-subprocess-memory-bytes".to_string());
        }
        if !self.price.is_empty() {
            return Some("--price".to_string());
        }
        if !self.context_window.is_empty() {
            return Some("--context-window".to_string());
        }
        if !self.expert.is_empty() {
            return Some("--expert".to_string());
        }
        #[cfg(feature = "mcp")]
        if !self.mcp_server.is_empty() {
            return Some("--mcp-server".to_string());
        }
        None
    }

    /// Whether any mirror flag is set.
    pub fn has_any(&self) -> bool {
        self.first_flag().is_some()
    }

    /// Fold the mirror flags (plus the shared `--provider`/`--model`/`--effort` selection) into
    /// the CLI config layer. Structured blocks replace the file's whole block; a duplicate key is
    /// a config error (exit 3); a malformed `--provider` is a usage error (exit 2).
    pub fn to_overrides(&self, selection: &SelectionArgs) -> Result<ConfigOverrides, CliError> {
        let provider = match selection.provider.as_deref() {
            Some("demo") => Some(ProviderSelection::Demo),
            Some("genai") => Some(ProviderSelection::Genai),
            Some(other) => {
                return Err(CliError::usage(format!(
                    "--provider must be `demo` or `genai`, not `{other}`"
                )))
            }
            None => None,
        };
        let pricing = if self.price.is_empty() {
            None
        } else {
            Some(build_pricing(&self.price)?)
        };
        let context_windows = if self.context_window.is_empty() {
            None
        } else {
            Some(build_context_windows(&self.context_window)?)
        };
        let experts = if self.expert.is_empty() {
            None
        } else {
            Some(build_experts(&self.expert)?)
        };
        let fallback_models = if self.fallback_model.is_empty() {
            None
        } else {
            Some(self.fallback_model.clone())
        };
        Ok(ConfigOverrides {
            provider_model_id: selection.model.clone(),
            fallback_models,
            provider_base_url: self.provider_base_url.clone(),
            provider,
            provider_effort: selection.effort,
            policy_profile_path: self
                .policy_profile
                .as_ref()
                .map(|path| path.to_string_lossy().into_owned()),
            session_store: self.session_store,
            max_turns: self.max_turns,
            max_tool_calls: self.max_tool_calls,
            max_outstanding_calls: self.max_outstanding_calls,
            approval_wait_ms: self.approval_wait_ms,
            run_deadline_ms: self.run_deadline_ms,
            tool_deadline_ms: self.tool_deadline_ms,
            provider_retry_budget_ms: self.provider_retry_budget_ms,
            max_total_tokens: self.max_total_tokens,
            max_cost_micros: self.max_cost_micros,
            max_bytes_in: self.max_bytes_in,
            max_bytes_out: self.max_bytes_out,
            max_subprocess_cpu_ms: self.max_subprocess_cpu_ms,
            max_subprocess_memory_bytes: self.max_subprocess_memory_bytes,
            pricing,
            confinement: self.confinement,
            context_policy: self.context_policy,
            context_windows,
            experts,
        })
    }

    /// Build and validate the CLI `[[mcp_server]]` block (D28/D31). A malformed name or a
    /// duplicate name is a config error (exit 3).
    #[cfg(feature = "mcp")]
    pub fn to_mcp_servers(
        &self,
    ) -> Result<Vec<crate::contracts::config::McpServerConfig>, CliError> {
        let mut servers: Vec<crate::contracts::config::McpServerConfig> = Vec::new();
        for entry in &self.mcp_server {
            let server = crate::contracts::config::McpServerConfig {
                name: entry.name.clone(),
                command: entry.command.clone(),
                args: entry.args.clone(),
            };
            server
                .validate()
                .map_err(|e| CliError::config(human_message(&e)))?;
            if servers.iter().any(|other| other.name == server.name) {
                return Err(CliError::config(format!(
                    "invalid mcp_server `{}`: name is configured twice",
                    server.name
                )));
            }
            servers.push(server);
        }
        Ok(servers)
    }
}

/// Parse an effort word for clap, naming the valid words on failure (usage error, exit 2).
fn parse_effort(value: &str) -> Result<Effort, String> {
    value.parse()
}

fn parse_session_store(value: &str) -> Result<SessionStoreKind, String> {
    match value {
        "memory" => Ok(SessionStoreKind::Memory),
        "file" => Ok(SessionStoreKind::File),
        other => Err(format!("must be `memory` or `file`, not `{other}`")),
    }
}

fn parse_confinement(value: &str) -> Result<ConfinementMode, String> {
    match value {
        "off" => Ok(ConfinementMode::Off),
        "landlock" => Ok(ConfinementMode::Landlock),
        other => Err(format!("must be `off` or `landlock`, not `{other}`")),
    }
}

fn parse_context_policy(value: &str) -> Result<ContextPolicyMode, String> {
    ContextPolicyMode::parse(value)
        .ok_or_else(|| format!("must be `prune` or `none`, not `{value}`"))
}

/// One `--price` JSON object (D31): the same keys as a `[pricing]` table.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PriceJson {
    provider: String,
    model: String,
    #[serde(default)]
    input: Option<u64>,
    #[serde(default)]
    output: Option<u64>,
    #[serde(default)]
    cache_read: Option<u64>,
    #[serde(default)]
    cache_write: Option<u64>,
}

/// One `--context-window` JSON object (D38): provider, model and window in tokens.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ContextWindowJson {
    provider: String,
    model: String,
    tokens: u64,
}

/// One `--expert` JSON object (D31): one `[[expert]]` table's keys.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ExpertJson {
    name: String,
    charter: String,
    not_for: String,
    system_prompt: String,
    provider: String,
    model: String,
    #[serde(default = "default_max_material_bytes")]
    max_material_bytes: usize,
    #[serde(default = "default_max_output_bytes")]
    max_output_bytes: usize,
    #[serde(default = "default_expert_timeout_ms")]
    timeout_ms: u64,
}

/// One `--mcp-server` JSON object (D31): `{name, command, args?}`.
#[cfg(feature = "mcp")]
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct McpServerJson {
    name: String,
    command: String,
    #[serde(default)]
    args: Vec<String>,
}

fn default_max_material_bytes() -> usize {
    32 * 1024
}

fn default_max_output_bytes() -> usize {
    4 * 1024
}

fn default_expert_timeout_ms() -> u64 {
    60_000
}

fn parse_price(value: &str) -> Result<PriceJson, String> {
    serde_json::from_str(value).map_err(|e| e.to_string())
}

fn parse_context_window(value: &str) -> Result<ContextWindowJson, String> {
    serde_json::from_str(value).map_err(|e| e.to_string())
}

fn parse_expert(value: &str) -> Result<ExpertJson, String> {
    serde_json::from_str(value).map_err(|e| e.to_string())
}

#[cfg(feature = "mcp")]
fn parse_mcp_server(value: &str) -> Result<McpServerJson, String> {
    serde_json::from_str(value).map_err(|e| e.to_string())
}

/// Build the CLI `[pricing]` block; a repeated provider+model is a config error (exit 3).
fn build_pricing(entries: &[PriceJson]) -> Result<PricingTable, CliError> {
    let mut table = PricingTable::default();
    for entry in entries {
        if table.rates(&entry.provider, &entry.model).is_some() {
            return Err(CliError::config(format!(
                "pricing: duplicate price entry for provider `{}` model `{}`",
                entry.provider, entry.model
            )));
        }
        table.insert(
            &entry.provider,
            &entry.model,
            PriceRates {
                input: entry.input.unwrap_or(0),
                output: entry.output.unwrap_or(0),
                cache_read: entry.cache_read.unwrap_or(0),
                cache_write: entry.cache_write.unwrap_or(0),
            },
        );
    }
    Ok(table)
}

/// Build the CLI `context_windows` table (D38); a duplicate provider+model is a config error
/// (exit 3) and a zero window is refused there too.
fn build_context_windows(entries: &[ContextWindowJson]) -> Result<ContextWindowTable, CliError> {
    let mut table = ContextWindowTable::default();
    for entry in entries {
        if table.tokens(&entry.provider, &entry.model).is_some() {
            return Err(CliError::config(format!(
                "context_windows: duplicate entry for provider `{}` model `{}`",
                entry.provider, entry.model
            )));
        }
        if entry.provider.trim().is_empty() || entry.model.trim().is_empty() {
            return Err(CliError::config(
                "context_windows: provider and model keys must be non-empty".to_string(),
            ));
        }
        if entry.tokens == 0 {
            return Err(CliError::config(format!(
                "context_windows: `{}` / `{}` must declare at least 1 token",
                entry.provider, entry.model
            )));
        }
        table.insert(&entry.provider, &entry.model, entry.tokens);
    }
    Ok(table)
}

/// Build and validate the CLI `[[expert]]` block; a bad profile or a duplicate name is a config
/// error (exit 3).
fn build_experts(entries: &[ExpertJson]) -> Result<Vec<ExpertProfile>, CliError> {
    let mut profiles: Vec<ExpertProfile> = Vec::new();
    for entry in entries {
        let profile = ExpertProfile {
            name: entry.name.clone(),
            charter: entry.charter.clone(),
            not_for: entry.not_for.clone(),
            system_prompt: entry.system_prompt.clone(),
            selection: ModelSelection::new(entry.provider.clone(), entry.model.clone()),
            max_material_bytes: entry.max_material_bytes,
            max_output_bytes: entry.max_output_bytes,
            timeout_ms: entry.timeout_ms,
        };
        profile
            .validate()
            .map_err(|e| CliError::config(human_message(&e)))?;
        if profiles.iter().any(|other| other.name == profile.name) {
            return Err(CliError::config(format!(
                "invalid expert `{}`: name is configured twice",
                profile.name
            )));
        }
        profiles.push(profile);
    }
    Ok(profiles)
}

#[derive(Subcommand)]
pub enum Command {
    /// Run a prompt (the primary command; also the default when no subcommand is given).
    Run(RunArgs),
    /// Run the runtime in the foreground (the daemon; bind the control socket and serve).
    Start(Box<StartArgs>),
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
    /// Create or check the configuration file (D31).
    Config(ConfigCommand),
    /// MCP edge adapter (D28): serve the registered tool catalogue over stdio.
    #[cfg(feature = "mcp")]
    Mcp(McpArgs),
}

/// The `start` subcommand accepts the same config mirrors as the top-level `-p`/bare-prompt path.
#[derive(clap::Args)]
pub struct StartArgs {
    #[command(flatten)]
    pub config: ConfigArgs,
    #[command(flatten)]
    pub selection: SelectionArgs,
}

/// The `config` subcommand (D31): `init` writes a valid commented example, `validate` checks the
/// resolved config strictly.
#[derive(clap::Args)]
pub struct ConfigCommand {
    #[command(subcommand)]
    pub action: ConfigAction,
}

#[derive(Subcommand)]
pub enum ConfigAction {
    /// Write a valid, fully commented example config (refuses to overwrite without --force).
    Init(ConfigInitArgs),
    /// Load and validate the resolved config (file + env + CLI mirrors), exit 0/3.
    Validate(Box<ConfigValidateArgs>),
}

#[derive(clap::Args)]
pub struct ConfigInitArgs {
    /// Target path (default: $XDG_CONFIG_HOME/innervate/config.toml).
    #[arg(long, value_name = "PATH")]
    pub path: Option<PathBuf>,
    /// Overwrite an existing file.
    #[arg(long)]
    pub force: bool,
}

#[derive(clap::Args)]
pub struct ConfigValidateArgs {
    /// Config mirrors join the validation's CLI layer.
    #[command(flatten)]
    pub config: ConfigArgs,
    /// `--provider`/`--model`/`--effort` join the validation's CLI layer.
    #[command(flatten)]
    pub selection: SelectionArgs,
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

    /// The model fallback chain for this run (per-run override, D33; forwarded as
    /// `runs.start.fallback_models`).
    #[arg(long = "fallback-model", value_name = "MODEL")]
    pub fallback_model: Vec<String>,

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

    /// Per-run system prompt (D40): placed at the front of each provider request and never
    /// written to the stored conversation transcript.
    #[arg(long = "system-prompt", value_name = "TEXT")]
    pub system_prompt: Option<String>,

    /// Per-run model/provider/effort overrides (D29).
    #[command(flatten)]
    pub selection: SelectionArgs,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn selection(model: Option<&str>, provider: Option<&str>) -> SelectionArgs {
        SelectionArgs {
            model: model.map(str::to_string),
            provider: provider.map(str::to_string),
            effort: None,
        }
    }

    #[test]
    fn mirror_flags_build_the_cli_layer() {
        let args = ConfigArgs {
            max_turns: Some(1),
            session_store: Some(SessionStoreKind::File),
            ..ConfigArgs::default()
        };
        let overrides = args
            .to_overrides(&selection(Some("openai::x"), Some("genai")))
            .expect("overrides");
        assert_eq!(overrides.provider, Some(ProviderSelection::Genai));
        assert_eq!(overrides.provider_model_id.as_deref(), Some("openai::x"));
        assert_eq!(overrides.max_turns, Some(1));
        assert_eq!(overrides.session_store, Some(SessionStoreKind::File));
        assert!(overrides.pricing.is_none());
        assert!(overrides.experts.is_none());
    }

    #[test]
    fn a_non_enum_provider_is_a_usage_error() {
        let args = ConfigArgs::default();
        let err = args
            .to_overrides(&selection(None, Some("bogus")))
            .unwrap_err();
        assert_eq!(err.exit, crate::domain::exit::Exit::Usage);
    }

    #[test]
    fn price_flags_replace_the_whole_block_and_refuse_duplicates() {
        let args = ConfigArgs {
            price: vec![
                PriceJson {
                    provider: "genai".into(),
                    model: "openai::x".into(),
                    input: Some(100),
                    output: None,
                    cache_read: None,
                    cache_write: None,
                },
                PriceJson {
                    provider: "genai".into(),
                    model: "openai::y".into(),
                    input: None,
                    output: Some(200),
                    cache_read: None,
                    cache_write: None,
                },
            ],
            ..ConfigArgs::default()
        };
        let overrides = args.to_overrides(&selection(None, None)).expect("pricing");
        let table = overrides.pricing.expect("a pricing block");
        assert!(table.rates("genai", "openai::x").is_some());
        assert!(table.rates("genai", "openai::y").is_some());

        let dup = ConfigArgs {
            price: vec![
                PriceJson {
                    provider: "genai".into(),
                    model: "openai::x".into(),
                    input: None,
                    output: None,
                    cache_read: None,
                    cache_write: None,
                },
                PriceJson {
                    provider: "genai".into(),
                    model: "openai::x".into(),
                    input: None,
                    output: None,
                    cache_read: None,
                    cache_write: None,
                },
            ],
            ..ConfigArgs::default()
        };
        let err = dup.to_overrides(&selection(None, None)).unwrap_err();
        assert_eq!(err.exit, crate::domain::exit::Exit::Config);
    }

    #[test]
    fn expert_flags_replace_the_whole_block_and_validate() {
        let args = ConfigArgs {
            expert: vec![ExpertJson {
                name: "review".into(),
                charter: "review".into(),
                not_for: "retrieval".into(),
                system_prompt: "prompt".into(),
                provider: "demo".into(),
                model: "demo-model".into(),
                max_material_bytes: 1024,
                max_output_bytes: 512,
                timeout_ms: 1000,
            }],
            ..ConfigArgs::default()
        };
        let overrides = args.to_overrides(&selection(None, None)).expect("expert");
        assert_eq!(overrides.experts.as_ref().map(Vec::len), Some(1));

        let bad = ConfigArgs {
            expert: vec![ExpertJson {
                name: "Bad_Name".into(),
                charter: "review".into(),
                not_for: "retrieval".into(),
                system_prompt: "prompt".into(),
                provider: "demo".into(),
                model: "demo-model".into(),
                max_material_bytes: 1024,
                max_output_bytes: 512,
                timeout_ms: 1000,
            }],
            ..ConfigArgs::default()
        };
        let err = bad.to_overrides(&selection(None, None)).unwrap_err();
        assert_eq!(err.exit, crate::domain::exit::Exit::Config);
    }

    #[test]
    fn structured_json_parsing_rejects_unknown_and_missing_fields() {
        assert!(parse_price("{\"provider\":\"genai\",\"model\":\"x\",\"bogus\":1}").is_err());
        assert!(
            parse_price("{\"provider\":\"genai\"}").is_err(),
            "model is required"
        );
        assert!(
            parse_expert("{\"name\":\"x\"}").is_err(),
            "expert fields are required"
        );
        #[cfg(feature = "mcp")]
        assert!(
            parse_mcp_server("{\"name\":\"x\",\"command\":\"/bin/true\",\"bogus\":1}").is_err()
        );
    }
    #[test]
    fn context_mirrors_build_the_cli_layer_and_refuse_bad_entries() {
        use crate::domain::context::ContextPolicyMode;

        let args = ConfigArgs {
            context_policy: Some(ContextPolicyMode::None),
            context_window: vec![ContextWindowJson {
                provider: "genai".into(),
                model: "openai::x".into(),
                tokens: 4096,
            }],
            ..ConfigArgs::default()
        };
        let overrides = args
            .to_overrides(&selection(None, None))
            .expect("overrides");
        assert_eq!(overrides.context_policy, Some(ContextPolicyMode::None));
        let windows = overrides.context_windows.expect("windows");
        assert_eq!(windows.tokens("genai", "openai::x"), Some(4096));

        let dup = ConfigArgs {
            context_window: vec![
                ContextWindowJson {
                    provider: "genai".into(),
                    model: "openai::x".into(),
                    tokens: 1,
                },
                ContextWindowJson {
                    provider: "genai".into(),
                    model: "openai::x".into(),
                    tokens: 2,
                },
            ],
            ..ConfigArgs::default()
        };
        let err = dup.to_overrides(&selection(None, None)).unwrap_err();
        assert_eq!(err.exit, crate::domain::exit::Exit::Config);

        let zero = ConfigArgs {
            context_window: vec![ContextWindowJson {
                provider: "genai".into(),
                model: "openai::x".into(),
                tokens: 0,
            }],
            ..ConfigArgs::default()
        };
        let err = zero.to_overrides(&selection(None, None)).unwrap_err();
        assert_eq!(err.exit, crate::domain::exit::Exit::Config);
        assert!(parse_context_window("{\"provider\":\"genai\"}").is_err());
        assert!(parse_context_policy("bogus").is_err());
    }
}
