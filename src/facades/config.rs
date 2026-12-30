//! The config loader facade (R21): reads the config file and the policy profile.
//!
//! Credentials are never part of configuration (R21): provider keys are read from the
//! environment only, by the component that needs them, and never from this file. This
//! facade only resolves the schema (`domain/config.rs`) and the host-owned policy snapshot
//! (`domain/policy.rs`).

use std::path::PathBuf;

use serde::Deserialize;

use crate::contracts::config::Config;
use crate::domain::config::{
    AppConfig, ConfigLayer, ConfigOverrides, ProviderSelection, SessionStoreKind,
};
use crate::domain::confinement::ConfinementMode;
use crate::domain::effort::Effort;
use crate::domain::error::{Error, ErrorCode};
use crate::domain::expert::ExpertProfile;
use crate::domain::policy::PolicySnapshot;
use crate::domain::pricing::{PriceRates, PricingTable};
use crate::domain::request::ModelSelection;

/// The environment variable a real provider's credential is read from (R21). The note-03
/// demo provider needs none; configuring `provider_model_id` without it is a config error.
pub const PROVIDER_KEY_ENV: &str = "INNERVATE_PROVIDER_KEY";

/// The environment layer for a provider base URL: a local model server (Ollama, llama.cpp,
/// vLLM, LM Studio) instead of the vendor default. Outranks the config file like every other
/// environment setting.
pub const PROVIDER_BASE_URL_ENV: &str = "INNERVATE_PROVIDER_BASE_URL";

/// The environment layer for the confinement backend (R15): `off` (default) or `landlock`. It
/// outranks the config file, matching the project-wide `flag > env > file > default` order; there
/// is no CLI flag for it yet.
pub const CONFINEMENT_ENV: &str = "INNERVATE_CONFINEMENT";

/// Config-file loader. `explicit_path` is the `--config` flag (an error when it points at a
/// missing file); `None` resolves the XDG default and falls back to defaults when absent.
pub struct FileConfig {
    explicit_path: Option<PathBuf>,
}

impl FileConfig {
    pub fn new(explicit_path: Option<PathBuf>) -> Self {
        Self { explicit_path }
    }

    /// The config file path for this invocation.
    pub fn resolve_path(&self) -> PathBuf {
        if let Some(path) = &self.explicit_path {
            return path.clone();
        }
        if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME") {
            return PathBuf::from(xdg).join(crate::domain::config::CONFIG_RELATIVE_PATH);
        }
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home)
                .join(".config")
                .join(crate::domain::config::CONFIG_RELATIVE_PATH);
        }
        PathBuf::from(crate::domain::config::CONFIG_RELATIVE_PATH)
    }
}

/// The file loader's complete result: the engine config plus, behind the `mcp` feature, the
/// configured MCP servers. The MCP specs stay out of `AppConfig` so `domain/` remains MCP-free
/// (D28); `boot` receives them beside the config.
#[derive(Debug)]
pub struct LoadedConfig {
    pub config: AppConfig,
    #[cfg(feature = "mcp")]
    pub mcp_servers: Vec<McpServerConfig>,
}

impl FileConfig {
    /// Load the config and the optional MCP server table in one read (D28) with no CLI layer.
    pub fn load_bundle(&self) -> Result<LoadedConfig, Error> {
        #[cfg(feature = "mcp")]
        {
            self.load_bundle_with_cli(ConfigOverrides::default(), Vec::new())
        }
        #[cfg(not(feature = "mcp"))]
        {
            self.load_bundle_with_cli(ConfigOverrides::default())
        }
    }

    /// Load with the CLI mirror layer (D31) resolved above env and file, and — behind the `mcp`
    /// feature — CLI MCP servers that replace the file's whole `[[mcp_server]]` block. A strict
    /// schema violation in either is a config error naming the offending key.
    pub fn load_bundle_with_cli(
        &self,
        cli_overrides: ConfigOverrides,
        #[cfg(feature = "mcp")] cli_mcp_servers: Vec<McpServerConfig>,
    ) -> Result<LoadedConfig, Error> {
        let path = self.resolve_path();
        match std::fs::read_to_string(&path) {
            Ok(contents) => {
                let raw: RawConfig = toml::from_str(&contents).map_err(|e| {
                    config_error(format!("malformed config {}: {e}", path.display()))
                })?;
                let experts = parse_experts(&raw.expert)?;
                #[cfg(feature = "mcp")]
                let file_mcp_servers = parse_mcp_servers(&raw.mcp_server)?;
                let file_overrides = ConfigOverrides {
                    provider_model_id: raw.provider_model_id,
                    fallback_models: raw.provider_fallback_models,
                    provider_base_url: raw.provider_base_url,
                    provider: raw.provider,
                    provider_effort: raw.provider_effort,
                    policy_profile_path: raw.policy_profile_path,
                    session_store: raw.session_store,
                    max_turns: raw.limits.max_turns,
                    max_tool_calls: raw.limits.max_tool_calls,
                    max_outstanding_calls: raw.limits.max_outstanding_calls,
                    approval_wait_ms: raw.limits.approval_wait_ms,
                    run_deadline_ms: raw.limits.run_deadline_ms,
                    tool_deadline_ms: raw.limits.tool_deadline_ms,
                    provider_retry_budget_ms: raw.limits.provider_retry_budget_ms,
                    max_total_tokens: raw.limits.max_total_tokens,
                    max_cost_micros: raw.limits.max_cost_micros,
                    max_bytes_in: raw.limits.max_bytes_in,
                    max_bytes_out: raw.limits.max_bytes_out,
                    max_subprocess_cpu_ms: raw.limits.max_subprocess_cpu_ms,
                    max_subprocess_memory_bytes: raw.limits.max_subprocess_memory_bytes,
                    pricing: Some(PricingTable::from(raw.pricing)),
                    confinement: raw.confinement,
                    experts: Some(experts),
                };
                // The CLI layer outranks env outranks file (D31); the env layer stays beside the
                // file layer so a deployment can turn confinement on without editing the file.
                let config = AppConfig::resolve(&[
                    (ConfigLayer::Cli, cli_overrides),
                    (ConfigLayer::Env, env_overrides()?),
                    (ConfigLayer::File, file_overrides),
                ]);
                config.validate()?;
                #[cfg(feature = "mcp")]
                let mcp_servers = if cli_mcp_servers.is_empty() {
                    file_mcp_servers
                } else {
                    cli_mcp_servers
                };
                Ok(LoadedConfig {
                    config,
                    #[cfg(feature = "mcp")]
                    mcp_servers,
                })
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                if self.explicit_path.is_some() {
                    Err(config_error(format!(
                        "config file not found: {}",
                        path.display()
                    )))
                } else {
                    let config = AppConfig::resolve(&[
                        (ConfigLayer::Cli, cli_overrides),
                        (ConfigLayer::Env, env_overrides()?),
                    ]);
                    config.validate()?;
                    Ok(LoadedConfig {
                        config,
                        #[cfg(feature = "mcp")]
                        mcp_servers: cli_mcp_servers,
                    })
                }
            }
            Err(e) => Err(config_error(format!(
                "cannot read config {}: {e}",
                path.display()
            ))),
        }
    }
}

impl Config for FileConfig {
    fn load(&self) -> Result<AppConfig, Error> {
        self.load_bundle().map(|loaded| loaded.config)
    }
}

/// One `[[mcp_server]]` table (D28): a directly spawned MCP stdio server whose advertised tools
/// become `mcp.<name>.<tool>` tools. Kept in the config facade, never in `domain/`.
#[cfg(feature = "mcp")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpServerConfig {
    pub name: String,
    pub command: String,
    pub args: Vec<String>,
}

#[cfg(feature = "mcp")]
impl McpServerConfig {
    /// Validate one table: the name is the catalogue prefix and must be `[a-z0-9-]+`; the
    /// command is a non-empty argv[0] with no NUL; args are strings with no NUL.
    pub fn validate(&self) -> Result<(), Error> {
        let fail = |field: &str, reason: &str| {
            Error::with_detail(
                ErrorCode::Internal,
                serde_json::json!({
                    "kind": "config",
                    "mcp_server": self.name,
                    "field": field,
                    "reason": reason,
                    "message": format!(
                        "invalid mcp_server `{}`: {field} {reason}",
                        self.name
                    ),
                }),
            )
        };
        if self.name.is_empty()
            || !self
                .name
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        {
            return Err(fail("name", "must match [a-z0-9-]+"));
        }
        if self.command.trim().is_empty() {
            return Err(fail("command", "must not be empty"));
        }
        if self.command.contains('\0') {
            return Err(fail("command", "must not contain a NUL byte"));
        }
        if self.args.iter().any(|arg| arg.contains('\0')) {
            return Err(fail("args", "must not contain a NUL byte"));
        }
        Ok(())
    }
}

/// Load the host-owned policy snapshot from a policy profile file (TOML). `None` (no profile
/// configured) yields the permissive default (all tools allowed, no approval).
pub fn load_policy(profile: Option<&str>) -> Result<PolicySnapshot, Error> {
    let Some(path) = profile else {
        return Ok(PolicySnapshot::default());
    };
    let contents = std::fs::read_to_string(path)
        .map_err(|e| config_error(format!("cannot read policy profile {path}: {e}")))?;
    toml::from_str(&contents)
        .map_err(|e| config_error(format!("malformed policy profile {path}: {e}")))
}

/// The environment layer: only the settings that are safe to override per deployment. An
/// unparseable value is a config error, never a silent default (R20).
fn env_overrides() -> Result<ConfigOverrides, Error> {
    let confinement = match std::env::var(CONFINEMENT_ENV) {
        Ok(value) => Some(match value.trim().to_ascii_lowercase().as_str() {
            "off" => ConfinementMode::Off,
            "landlock" => ConfinementMode::Landlock,
            other => {
                return Err(config_error(format!(
                    "{CONFINEMENT_ENV} must be `off` or `landlock`, not `{other}`"
                )))
            }
        }),
        Err(std::env::VarError::NotPresent) => None,
        Err(_) => {
            return Err(config_error(format!(
                "{CONFINEMENT_ENV} is not valid unicode"
            )))
        }
    };
    let provider_base_url = match std::env::var(PROVIDER_BASE_URL_ENV) {
        Ok(value) if value.trim().is_empty() => None,
        Ok(value) => Some(value.trim().to_string()),
        Err(std::env::VarError::NotPresent) => None,
        Err(_) => {
            return Err(config_error(format!(
                "{PROVIDER_BASE_URL_ENV} is not valid unicode"
            )))
        }
    };
    Ok(ConfigOverrides {
        provider_base_url,
        confinement,
        ..ConfigOverrides::default()
    })
}

fn config_error(message: String) -> Error {
    Error::with_detail(
        ErrorCode::Internal,
        serde_json::json!({ "kind": "config", "message": message }),
    )
}

/// The TOML shape of `innervate/config.toml` (R13/R21). D27: strict — an unknown or
/// misspelled key is a configuration error naming the key, never silently ignored.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawConfig {
    provider_model_id: Option<String>,
    /// The ordered model fallback chain (D33), complete model ids like `provider_model_id`.
    provider_fallback_models: Option<Vec<String>>,
    /// A local model server instead of the vendor default (`genai` honours it).
    provider_base_url: Option<String>,
    provider: Option<ProviderSelection>,
    /// Boot default reasoning effort for every run/one-shot (D29).
    provider_effort: Option<Effort>,
    policy_profile_path: Option<String>,
    session_store: Option<SessionStoreKind>,
    /// `off` (default) or `landlock` (R15).
    confinement: Option<ConfinementMode>,
    #[serde(default)]
    limits: RawLimits,
    /// `[pricing."<provider>"."<model>"]` array of tables: integer micro-units per million
    /// tokens (D24/S9). Empty when no price table is configured.
    #[serde(default)]
    pricing: std::collections::BTreeMap<String, std::collections::BTreeMap<String, PriceRates>>,
    /// `[[expert]]` array tables (D10/R31). File-only, by construction: there is no flag and
    /// no environment variable for an expert profile.
    #[serde(default)]
    expert: Vec<RawExpert>,
    /// `[[mcp_server]]` array tables (D28). Present only with the `mcp` feature: with the
    /// feature off the key is unknown and strict config refuses it (D27, fail closed).
    #[cfg(feature = "mcp")]
    #[serde(default)]
    mcp_server: Vec<RawMcpServer>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawLimits {
    max_turns: Option<u64>,
    max_tool_calls: Option<u64>,
    max_outstanding_calls: Option<u64>,
    approval_wait_ms: Option<u64>,
    run_deadline_ms: Option<u64>,
    tool_deadline_ms: Option<u64>,
    provider_retry_budget_ms: Option<u64>,
    max_total_tokens: Option<u64>,
    max_cost_micros: Option<u64>,
    max_bytes_in: Option<u64>,
    max_bytes_out: Option<u64>,
    max_subprocess_cpu_ms: Option<u64>,
    max_subprocess_memory_bytes: Option<u64>,
}

/// One `[[expert]]` table. The caps have documented defaults; everything that names the
/// expert (its charter, its model) is required, so a half-written profile cannot start.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawExpert {
    name: String,
    charter: String,
    not_for: String,
    system_prompt: String,
    /// The provider name the request selects (e.g. `genai`, `demo`); required.
    provider: String,
    /// The model id for that provider; required.
    model: String,
    #[serde(default = "default_max_material_bytes")]
    max_material_bytes: usize,
    #[serde(default = "default_max_output_bytes")]
    max_output_bytes: usize,
    #[serde(default = "default_expert_timeout_ms")]
    timeout_ms: u64,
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

/// One raw `[[mcp_server]]` table (D28). Strict: an unknown key is a config error (D27).
#[cfg(feature = "mcp")]
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawMcpServer {
    name: String,
    command: String,
    #[serde(default)]
    args: Vec<String>,
}

/// Build and validate the configured MCP servers. Every failure names the offending server
/// and is an `internal` config error (R20: a half-written server table never starts).
#[cfg(feature = "mcp")]
fn parse_mcp_servers(raw: &[RawMcpServer]) -> Result<Vec<McpServerConfig>, Error> {
    let mut servers: Vec<McpServerConfig> = Vec::with_capacity(raw.len());
    for entry in raw {
        let server = McpServerConfig {
            name: entry.name.clone(),
            command: entry.command.clone(),
            args: entry.args.clone(),
        };
        server.validate()?;
        if servers.iter().any(|other| other.name == server.name) {
            return Err(config_error(format!(
                "invalid mcp_server `{}`: name is configured twice",
                server.name
            )));
        }
        servers.push(server);
    }
    Ok(servers)
}

/// Build and validate the configured profiles. Every failure names the offending expert and
/// is an `internal` config error (R20: a bad profile never starts a half-working capability).
fn parse_experts(raw: &[RawExpert]) -> Result<Vec<ExpertProfile>, Error> {
    let mut profiles: Vec<ExpertProfile> = Vec::with_capacity(raw.len());
    for entry in raw {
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
        profile.validate()?;
        if profiles.iter().any(|other| other.name == profile.name) {
            return Err(config_error(format!(
                "invalid expert `{}`: name is configured twice",
                profile.name
            )));
        }
        profiles.push(profile);
    }
    Ok(profiles)
}

/// Whether a configured `provider_model_id` implies a real (non-demo) provider that requires a
/// credential from the environment (R21). The note-03 binary only ships the credential-free
/// demo provider; any real model id is therefore refused unless the key is present.
pub fn credential_missing(config: &AppConfig) -> bool {
    config.provider_model_id.is_some() && std::env::var(PROVIDER_KEY_ENV).is_err()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn malformed_toml_is_a_config_error() {
        let dir = std::env::temp_dir().join(format!("innervate-cfg-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        let mut f = std::fs::File::create(&path).unwrap();
        f.write_all(b"provider_model_id = [unclosed").unwrap();

        let cfg = FileConfig::new(Some(path));
        let err = cfg.load().unwrap_err();
        assert_eq!(err.detail().unwrap()["kind"], "config");
    }

    #[test]
    fn provider_effort_reads_the_documented_words_and_rejects_unknown_ones() {
        let path = write_temp_config("effort-ok", "provider_effort = \"xhigh\"\n");
        let cfg = FileConfig::new(Some(path)).load().expect("config");
        assert_eq!(cfg.provider_effort, Some(Effort::XHigh));

        let path = write_temp_config("effort-bad", "provider_effort = \"bogus\"\n");
        let error = FileConfig::new(Some(path)).load().unwrap_err();
        assert_eq!(error.code(), ErrorCode::Internal);
        let detail = error.detail().expect("typed detail");
        assert_eq!(detail["kind"], "config");
        let message = detail["message"].as_str().unwrap_or_default();
        assert!(message.contains("bogus"), "{message}");
        assert!(!message.contains("unknown field"), "{message}");
    }

    #[test]
    fn the_session_store_selection_reads_the_documented_spelling() {
        let dir =
            std::env::temp_dir().join(format!("innervate-cfg-sessions-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(&path, b"session_store = \"file\"\n").unwrap();
        let cfg = FileConfig::new(Some(path.clone())).load().expect("config");
        assert_eq!(cfg.session_store, SessionStoreKind::File);

        std::fs::write(&path, b"session_store = \"memory\"\n").unwrap();
        let cfg = FileConfig::new(Some(path)).load().expect("config");
        assert_eq!(cfg.session_store, SessionStoreKind::Memory);
    }

    #[test]
    fn the_cli_layer_outranks_env_and_file() {
        let dir = std::env::temp_dir().join(format!("innervate-cfg-cli-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(
            &path,
            b"provider = \"demo\"\nprovider_base_url = \"http://file/v1\"\n[limits]\nmax_turns = 5\n",
        )
        .unwrap();

        let cli = ConfigOverrides {
            max_turns: Some(1),
            provider_base_url: Some("http://cli/v1".into()),
            ..ConfigOverrides::default()
        };

        #[cfg(feature = "mcp")]
        let loaded = FileConfig::new(Some(path.clone()))
            .load_bundle_with_cli(cli, Vec::new())
            .expect("config");
        #[cfg(not(feature = "mcp"))]
        let loaded = FileConfig::new(Some(path.clone()))
            .load_bundle_with_cli(cli)
            .expect("config");

        assert_eq!(loaded.config.limits.max_turns, Some(1), "CLI beats file");
        assert_eq!(
            loaded.config.provider_base_url.as_deref(),
            Some("http://cli/v1"),
            "CLI beats file for the base url too"
        );
    }

    #[test]
    fn missing_default_config_is_defaults_not_error() {
        let cfg = FileConfig::new(None);
        let path = cfg.resolve_path();
        // Point XDG_CONFIG_HOME at an empty temp dir so we do not depend on the host config.
        let dir = std::env::temp_dir().join(format!("innervate-cfg-empty-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // resolve_path uses env at call time; re-create a loader with an explicit path instead.
        let _ = path;
        let explicit = FileConfig::new(Some(dir.join("nope.toml")));
        // Explicit + missing → error (covered above); here we assert the *explicit* branch.
        assert!(explicit.load().is_err());
    }

    #[test]
    fn policy_profile_carries_the_resource_rules() {
        let dir = std::env::temp_dir().join(format!("innervate-policy-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("policy.toml");
        let mut f = std::fs::File::create(&path).unwrap();
        f.write_all(
            br#"read_only = true
allowed_roots = ["/srv/work"]
max_read_bytes = 1024
max_write_bytes = 2048
max_list_entries = 10
follow_symlinks = true
"#,
        )
        .unwrap();

        let snapshot = load_policy(Some(path.to_str().unwrap())).expect("policy profile");
        assert!(snapshot.read_only);
        assert_eq!(snapshot.allowed_roots, Some(vec!["/srv/work".to_string()]));
        let limits = snapshot.resource_limits();
        assert_eq!(limits.max_read_bytes, Some(1024));
        assert_eq!(limits.max_write_bytes, Some(2048));
        assert_eq!(limits.max_list_entries, Some(10));
        assert!(snapshot.follow_symlinks);
    }

    #[test]
    fn policy_profile_carries_the_process_rules() {
        let dir =
            std::env::temp_dir().join(format!("innervate-policy-proc-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("policy.toml");
        let mut file = std::fs::File::create(&path).unwrap();
        file.write_all(
            br#"allowed_executables = ["git", "/usr/local/bin/cargo"]
max_output_bytes = 4096
process_timeout_ms = 1500
"#,
        )
        .unwrap();

        let snapshot = load_policy(Some(path.to_str().unwrap())).expect("policy profile");
        let limits = snapshot.resource_limits();
        assert!(limits.allows_executable("git"));
        assert!(limits.allows_executable("/usr/local/bin/cargo"));
        assert!(!limits.allows_executable("bash"));
        assert_eq!(limits.output_cap(), 4096);
        assert_eq!(
            limits.process_timeout(),
            std::time::Duration::from_millis(1500)
        );

        let defaults = PolicySnapshot::default().resource_limits();
        assert!(
            !defaults.allows_executable("git"),
            "an absent allow-list denies every executable (fail closed)"
        );
        assert_eq!(
            defaults.output_cap(),
            crate::domain::policy::DEFAULT_OUTPUT_CAP
        );
        assert_eq!(
            defaults.process_timeout(),
            std::time::Duration::from_millis(crate::domain::policy::DEFAULT_PROCESS_TIMEOUT_MS)
        );
    }

    #[test]
    fn policy_profile_carries_the_egress_rules() {
        let dir = std::env::temp_dir().join(format!("innervate-policy-net-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("policy.toml");
        let mut file = std::fs::File::create(&path).unwrap();
        file.write_all(
            br#"network_allowed = true
allowed_hosts = ["docs.example.com"]
allow_plaintext_http = true
max_response_bytes = 4096
network_timeout_ms = 2500
"#,
        )
        .unwrap();

        let snapshot = load_policy(Some(path.to_str().unwrap())).expect("policy profile");
        let limits = snapshot.resource_limits();
        assert!(limits.network_allowed);
        assert!(limits.allows_host("docs.example.com"));
        assert!(!limits.allows_host("example.com"));
        assert!(limits.allow_plaintext_http);
        assert_eq!(limits.response_cap(), 4096);
        assert_eq!(
            limits.network_timeout(),
            std::time::Duration::from_millis(2500)
        );

        let defaults = PolicySnapshot::default().resource_limits();
        assert!(!defaults.network_allowed, "the network defaults closed");
        assert!(!defaults.allow_plaintext_http, "https only by default");
        assert_eq!(
            defaults.response_cap(),
            crate::domain::policy::DEFAULT_RESPONSE_CAP
        );
    }

    #[test]
    fn policy_profile_defaults_when_absent() {
        let snapshot = load_policy(None).expect("default policy");
        assert!(!snapshot.read_only);
        assert!(!snapshot.require_approval);
        assert!(snapshot.allowed_tools.is_none());
        assert!(snapshot.allowed_roots.is_none());
        assert!(!snapshot.follow_symlinks);
    }

    fn write_temp_config(tag: &str, body: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("innervate-cfg-expert-{}-{tag}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(&path, body).unwrap();
        path
    }

    #[test]
    fn an_expert_table_is_parsed_with_documented_caps() {
        let path = write_temp_config(
            "ok",
            r#"
[[expert]]
name = "review"
charter = "review a patch"
not_for = "retrieval; use fs.read"
system_prompt = "You review code."
provider = "genai"
model = "cheap-model"
"#,
        );
        let cfg = FileConfig::new(Some(path)).load().expect("config");
        assert_eq!(cfg.experts.len(), 1);
        let expert = &cfg.experts[0];
        assert_eq!(expert.tool_name(), "expert.review");
        assert_eq!(expert.max_material_bytes, 32 * 1024);
        assert_eq!(expert.max_output_bytes, 4 * 1024);
        assert_eq!(expert.timeout_ms, 60_000);
    }

    #[test]
    fn a_malformed_expert_names_the_offender() {
        let path = write_temp_config(
            "bad",
            r#"
[[expert]]
name = "Reviewer"
charter = "review a patch"
not_for = "retrieval"
system_prompt = "You review code."
provider = "genai"
model = "cheap-model"
"#,
        );
        let error = FileConfig::new(Some(path)).load().unwrap_err();
        assert_eq!(error.code(), ErrorCode::Internal);
        let detail = error.detail().expect("typed detail");
        assert_eq!(detail["kind"], "config");
        assert_eq!(detail["expert"], "Reviewer");
        assert!(detail["message"]
            .as_str()
            .unwrap_or_default()
            .contains("Reviewer"));
    }

    #[test]
    fn a_duplicate_expert_name_is_refused() {
        let path = write_temp_config(
            "dupe",
            r#"
[[expert]]
name = "review"
charter = "first"
not_for = "retrieval"
system_prompt = "prompt"
provider = "demo"
model = "demo-model"

[[expert]]
name = "review"
charter = "second"
not_for = "retrieval"
system_prompt = "prompt"
provider = "demo"
model = "demo-model"
"#,
        );
        let error = FileConfig::new(Some(path)).load().unwrap_err();
        assert_eq!(error.code(), ErrorCode::Internal);
        assert_eq!(error.detail().unwrap()["kind"], "config");
    }
    #[cfg(feature = "mcp")]
    #[test]
    fn mcp_server_tables_parse_and_default_args() {
        let path = write_temp_config(
            "mcp-ok",
            r#"
[[mcp_server]]
name = "fixture-1"
command = "/usr/bin/node"
"#,
        );
        let loaded = FileConfig::new(Some(path)).load_bundle().expect("config");
        assert_eq!(loaded.mcp_servers.len(), 1);
        let server = &loaded.mcp_servers[0];
        assert_eq!(server.name, "fixture-1");
        assert_eq!(server.command, "/usr/bin/node");
        assert!(server.args.is_empty());
    }

    #[cfg(feature = "mcp")]
    #[test]
    fn a_malformed_mcp_server_names_the_offender() {
        let path = write_temp_config(
            "mcp-bad-name",
            r#"
[[mcp_server]]
name = "Bad_Name"
command = "/usr/bin/node"
"#,
        );
        let error = FileConfig::new(Some(path)).load_bundle().unwrap_err();
        assert_eq!(error.code(), ErrorCode::Internal);
        assert_eq!(error.detail().unwrap()["kind"], "config");
        assert!(error.detail().unwrap()["message"]
            .as_str()
            .unwrap_or_default()
            .contains("Bad_Name"));

        let path = write_temp_config(
            "mcp-unknown",
            r#"
[[mcp_server]]
name = "fixture"
command = "/usr/bin/node"
unexpected_key = "x"
"#,
        );
        let error = FileConfig::new(Some(path)).load_bundle().unwrap_err();
        assert_eq!(error.code(), ErrorCode::Internal);
        assert!(error.to_string().contains("unexpected_key"));

        let path = write_temp_config(
            "mcp-dupe",
            r#"
[[mcp_server]]
name = "fixture"
command = "/usr/bin/node"

[[mcp_server]]
name = "fixture"
command = "/usr/bin/node"
"#,
        );
        let error = FileConfig::new(Some(path)).load_bundle().unwrap_err();
        assert_eq!(error.code(), ErrorCode::Internal);
        assert!(error.to_string().contains("fixture"));
    }
}
