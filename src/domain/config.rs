//! Configuration schema (R13/R21): precedence `CLI flag > env > config file > default`.
//!
//! **Credentials are never part of configuration** (R21): provider keys and host
//! credentials are read from the environment only, by the component that needs them —
//! never from this file, never logged, never in a tool description. This schema has no
//! credential field by design.

use serde::{Deserialize, Serialize};
use serde_json::json;

use super::confinement::ConfinementMode;
use super::context::{ContextPolicyMode, ContextWindowTable};
use super::effort::Effort;
use super::error::{Error, ErrorCode};
use super::expert::ExpertProfile;
use super::pricing::PricingTable;

/// The config file path relative to the XDG config dir (`$XDG_CONFIG_HOME`, falling back
/// to `~/.config`). Resolution of the base dir is the loader's job (note 03); domain
/// stays pure.
pub const CONFIG_RELATIVE_PATH: &str = "innervate/config.toml";

/// Which provider adapter backs a run. Only the `genai` adapter is planned (feature-gated,
/// S4e); this is the stable selection knob. The credential-free demo provider is the
/// default, so the shipped binary runs with no key, no network and no provider dependency.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderSelection {
    #[default]
    Demo,
    Genai,
}

/// Where a session's append-only event log is stored (R26). The TOML spelling is
/// `session_store = "memory" | "file"`. This is the *selection*; the contract it selects is
/// `contracts::session::SessionStore`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionStoreKind {
    #[default]
    Memory,
    File,
}

/// Deadlines and limits (R23). `approval_wait_ms` is the bounded approval wait (R20).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Limits {
    pub max_turns: Option<u64>,
    pub max_tool_calls: Option<u64>,
    /// Maximum tool calls in flight at once (R23). `None` = the default cap (4); `Some(1)` is
    /// serial execution; `Some(0)` is a configuration error.
    pub max_outstanding_calls: Option<u64>,
    pub approval_wait_ms: u64,
    pub run_deadline_ms: Option<u64>,
    pub tool_deadline_ms: Option<u64>,
    /// Cumulative provider-limit wait budget per run (D23/S8). Default 0: a limit is surfaced
    /// as `provider_limited` without sleeping unless the host grants wait.
    pub provider_retry_budget_ms: u64,
    /// Cumulative input + output + reasoning token cap per run (D24/S9).
    pub max_total_tokens: Option<u64>,
    /// Cumulative cost cap per run in integer micro-units (D24/S9).
    pub max_cost_micros: Option<u64>,
    /// Cumulative provider input bytes per run (R25/S11).
    pub max_bytes_in: Option<u64>,
    /// Cumulative provider output bytes per run (R25/S11).
    pub max_bytes_out: Option<u64>,
    /// Per-subprocess CPU rlimit in milliseconds (R25/S11).
    pub max_subprocess_cpu_ms: Option<u64>,
    /// Per-subprocess virtual-memory rlimit in bytes (R25/S11).
    pub max_subprocess_memory_bytes: Option<u64>,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_turns: None,
            max_tool_calls: None,
            max_outstanding_calls: None,
            approval_wait_ms: 60_000,
            run_deadline_ms: None,
            tool_deadline_ms: None,
            provider_retry_budget_ms: 0,
            max_total_tokens: None,
            max_cost_micros: None,
            max_bytes_in: None,
            max_bytes_out: None,
            max_subprocess_cpu_ms: None,
            max_subprocess_memory_bytes: None,
        }
    }
}

/// The fully resolved application configuration.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AppConfig {
    pub provider_model_id: Option<String>,
    /// The ordered model fallback chain (D33): when a provider turn fails before any neutral
    /// event, the loop advances to the next model here and retries the same turn. Complete
    /// genai model ids (namespace included), like `provider_model_id`; empty by default.
    #[serde(default)]
    pub provider_fallback_models: Vec<String>,
    /// The provider's base URL when it is not the vendor default (a local model server:
    /// Ollama, llama.cpp, vLLM, LM Studio). Honoured by the `genai` adapter; `None` = the
    /// adapter's own default endpoint.
    pub provider_base_url: Option<String>,
    pub provider: ProviderSelection,
    /// The boot default reasoning effort for every run/one-shot (D29).
    pub provider_effort: Option<Effort>,
    pub policy_profile_path: Option<String>,
    pub session_store: SessionStoreKind,
    pub limits: Limits,
    /// Host-owned per-model price table for `max_cost_micros` (D24/S9). Keyed by provider
    /// name then model string, integer micro-units per million tokens.
    pub pricing: PricingTable,
    /// The kernel confinement backend (R15). `Off` by default: confinement is an explicit
    /// host decision, and the policy's `require_confinement` overrides it upward.
    pub confinement: ConfinementMode,
    /// The engine context policy applied before each provider request (D38):
    /// `prune` (default) or `none`. A crate-level host hook wins over this selection.
    #[serde(default)]
    pub context_policy: ContextPolicyMode,
    /// Declared per-model context windows in tokens (D38). Empty = no window declared.
    #[serde(default)]
    pub context_windows: ContextWindowTable,
    /// The configured experts (D10/R31), each published as an `expert.<name>` tool.
    ///
    /// Expert profiles are **file-only**: `[[expert]]` array tables in `config.toml`, with no
    /// CLI flag or environment override (a reasoning budget belongs in the file the host
    /// reviews, not in whatever the shell happens to export).
    pub experts: Vec<ExpertProfile>,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            provider_model_id: None,
            provider_fallback_models: Vec::new(),
            provider_base_url: None,
            provider: ProviderSelection::Demo,
            provider_effort: None,
            policy_profile_path: None,
            session_store: SessionStoreKind::Memory,
            limits: Limits::default(),
            pricing: PricingTable::default(),
            confinement: ConfinementMode::Off,
            context_policy: ContextPolicyMode::default(),
            context_windows: ContextWindowTable::default(),
            experts: Vec::new(),
        }
    }
}

/// A source layer for configuration, in precedence order (highest first).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ConfigLayer {
    Cli,
    Env,
    File,
    Default,
}

/// A partial configuration from one layer. Every field is `Option`: `None` = "this layer
/// does not set it", so precedence can be applied field-by-field.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ConfigOverrides {
    pub provider_model_id: Option<String>,
    /// The model fallback chain (D33). `None` = "this layer does not set it"; `Some(list)`
    /// replaces the lower layer's whole chain.
    pub fallback_models: Option<Vec<String>>,
    pub provider_base_url: Option<String>,
    pub provider: Option<ProviderSelection>,
    pub provider_effort: Option<Effort>,
    pub policy_profile_path: Option<String>,
    pub session_store: Option<SessionStoreKind>,
    pub max_turns: Option<u64>,
    pub max_tool_calls: Option<u64>,
    pub max_outstanding_calls: Option<u64>,
    pub approval_wait_ms: Option<u64>,
    pub run_deadline_ms: Option<u64>,
    pub tool_deadline_ms: Option<u64>,
    pub provider_retry_budget_ms: Option<u64>,
    pub max_total_tokens: Option<u64>,
    pub max_cost_micros: Option<u64>,
    pub max_bytes_in: Option<u64>,
    pub max_bytes_out: Option<u64>,
    pub max_subprocess_cpu_ms: Option<u64>,
    pub max_subprocess_memory_bytes: Option<u64>,
    pub pricing: Option<PricingTable>,
    /// The confinement backend (R15); `INNERVATE_CONFINEMENT` is its env layer.
    pub confinement: Option<ConfinementMode>,
    /// The engine context policy selection (D38).
    pub context_policy: Option<ContextPolicyMode>,
    /// Declared per-model context windows (D38); replaces the lower layer's whole table.
    pub context_windows: Option<ContextWindowTable>,
    /// The expert profiles. Only the file layer sets this (no flag, no env); an empty list is
    /// a layer that sets "no experts", not "no opinion".
    pub experts: Option<Vec<ExpertProfile>>,
}

impl AppConfig {
    /// Resolve layers into one config. Precedence is `Cli > Env > File > Default`; the
    /// caller may pass layers in any order (they are sorted here). First `Some` wins per
    /// field, and any field no layer sets falls back to the default.
    pub fn resolve(layers: &[(ConfigLayer, ConfigOverrides)]) -> AppConfig {
        let mut ordered: Vec<&(ConfigLayer, ConfigOverrides)> = layers.iter().collect();
        ordered.sort_by_key(|(layer, _)| *layer);

        let mut provider_model_id = None;
        let mut fallback_models = None;
        let mut provider_base_url = None;
        let mut provider = None;
        let mut provider_effort = None;
        let mut policy_profile_path = None;
        let mut session_store = None;
        let mut max_turns = None;
        let mut max_tool_calls = None;
        let mut max_outstanding_calls = None;
        let mut approval_wait_ms = None;
        let mut run_deadline_ms = None;
        let mut tool_deadline_ms = None;
        let mut provider_retry_budget_ms = None;
        let mut max_total_tokens = None;
        let mut max_cost_micros = None;
        let mut max_bytes_in = None;
        let mut max_bytes_out = None;
        let mut max_subprocess_cpu_ms = None;
        let mut max_subprocess_memory_bytes = None;
        let mut pricing = None;
        let mut confinement = None;
        let mut context_policy = None;
        let mut context_windows = None;
        let mut experts = None;

        for (_, overrides) in ordered {
            if provider_model_id.is_none() {
                provider_model_id = overrides.provider_model_id.clone();
            }
            if fallback_models.is_none() {
                fallback_models = overrides.fallback_models.clone();
            }
            if provider_base_url.is_none() {
                provider_base_url = overrides.provider_base_url.clone();
            }
            if provider.is_none() {
                provider = overrides.provider;
            }
            if provider_effort.is_none() {
                provider_effort = overrides.provider_effort;
            }
            if policy_profile_path.is_none() {
                policy_profile_path = overrides.policy_profile_path.clone();
            }
            if session_store.is_none() {
                session_store = overrides.session_store;
            }
            if max_turns.is_none() {
                max_turns = overrides.max_turns;
            }
            if max_tool_calls.is_none() {
                max_tool_calls = overrides.max_tool_calls;
            }
            if max_outstanding_calls.is_none() {
                max_outstanding_calls = overrides.max_outstanding_calls;
            }
            if approval_wait_ms.is_none() {
                approval_wait_ms = overrides.approval_wait_ms;
            }
            if run_deadline_ms.is_none() {
                run_deadline_ms = overrides.run_deadline_ms;
            }
            if tool_deadline_ms.is_none() {
                tool_deadline_ms = overrides.tool_deadline_ms;
            }
            if provider_retry_budget_ms.is_none() {
                provider_retry_budget_ms = overrides.provider_retry_budget_ms;
            }
            if max_total_tokens.is_none() {
                max_total_tokens = overrides.max_total_tokens;
            }
            if max_cost_micros.is_none() {
                max_cost_micros = overrides.max_cost_micros;
            }
            if max_bytes_in.is_none() {
                max_bytes_in = overrides.max_bytes_in;
            }
            if max_bytes_out.is_none() {
                max_bytes_out = overrides.max_bytes_out;
            }
            if max_subprocess_cpu_ms.is_none() {
                max_subprocess_cpu_ms = overrides.max_subprocess_cpu_ms;
            }
            if max_subprocess_memory_bytes.is_none() {
                max_subprocess_memory_bytes = overrides.max_subprocess_memory_bytes;
            }
            if pricing.is_none() {
                pricing = overrides.pricing.clone();
            }
            if confinement.is_none() {
                confinement = overrides.confinement;
            }
            if context_policy.is_none() {
                context_policy = overrides.context_policy;
            }
            if context_windows.is_none() {
                context_windows = overrides.context_windows.clone();
            }
            if experts.is_none() {
                experts = overrides.experts.clone();
            }
        }

        let defaults = Limits::default();
        AppConfig {
            provider_model_id,
            provider_fallback_models: fallback_models.unwrap_or_default(),
            provider_base_url,
            provider: provider.unwrap_or_default(),
            provider_effort,
            policy_profile_path,
            session_store: session_store.unwrap_or_default(),
            limits: Limits {
                max_turns,
                max_tool_calls,
                max_outstanding_calls,
                approval_wait_ms: approval_wait_ms.unwrap_or(defaults.approval_wait_ms),
                run_deadline_ms,
                tool_deadline_ms,
                provider_retry_budget_ms: provider_retry_budget_ms
                    .unwrap_or(defaults.provider_retry_budget_ms),
                max_total_tokens,
                max_cost_micros,
                max_bytes_in,
                max_bytes_out,
                max_subprocess_cpu_ms,
                max_subprocess_memory_bytes,
            },
            pricing: pricing.unwrap_or_default(),
            confinement: confinement.unwrap_or_default(),
            context_policy: context_policy.unwrap_or_default(),
            context_windows: context_windows.unwrap_or_default(),
            experts: experts.unwrap_or_default(),
        }
    }

    /// D31/D34 consistency rules (boot and `config validate`): a present-but-empty string
    /// setting is an error, `provider = "genai"` must name both its model and its endpoint
    /// (no silent demo fallback, no implicit adapter endpoint), `provider = "demo"` refuses a
    /// model id (it would be ignored), the in-flight cap is at least one, and pricing
    /// completeness holds.
    pub fn validate(&self) -> Result<(), Error> {
        for (field, value) in [
            ("provider_base_url", self.provider_base_url.as_deref()),
            ("policy_profile_path", self.policy_profile_path.as_deref()),
        ] {
            if value.is_some_and(|text| text.trim().is_empty()) {
                return Err(config_error(format!("{field} must not be empty")));
            }
        }
        match self.provider {
            ProviderSelection::Genai => {
                let has_model = self
                    .provider_model_id
                    .as_deref()
                    .map(|model| !model.trim().is_empty())
                    .unwrap_or(false);
                if !has_model {
                    return Err(config_error(
                        "provider = \"genai\" requires provider_model_id".to_string(),
                    ));
                }
                let has_base_url = self
                    .provider_base_url
                    .as_deref()
                    .map(|url| !url.trim().is_empty())
                    .unwrap_or(false);
                if !has_base_url {
                    return Err(config_error(
                        "provider = \"genai\" requires provider_base_url (the endpoint is \
                         explicit host configuration; there is no implicit adapter default)"
                            .to_string(),
                    ));
                }
            }
            ProviderSelection::Demo => {
                if self.provider_model_id.is_some() {
                    return Err(config_error(
                        "provider = \"demo\" refuses provider_model_id (the demo provider \
                         ignores a model id)"
                            .to_string(),
                    ));
                }
            }
        }
        if self.limits.max_outstanding_calls == Some(0) {
            return Err(config_error(
                "max_outstanding_calls must be at least 1".to_string(),
            ));
        }
        self.validate_fallback_models()?;
        self.validate_pricing()?;
        self.validate_context()?;
        Ok(())
    }

    /// D33 chain consistency: entries are non-empty, unique, never the primary model, and a
    /// non-empty chain is refused with `provider = "demo"` (the demo provider ignores model ids).
    pub fn validate_fallback_models(&self) -> Result<(), Error> {
        if self.provider_fallback_models.is_empty() {
            return Ok(());
        }
        if self.provider == ProviderSelection::Demo {
            return Err(config_error(
                "provider = \"demo\" refuses provider_fallback_models (the demo provider \
                 ignores a model id)"
                    .to_string(),
            ));
        }
        let mut seen = std::collections::HashSet::new();
        for model in &self.provider_fallback_models {
            if model.trim().is_empty() {
                return Err(config_error(
                    "provider_fallback_models: entries must be non-empty".to_string(),
                ));
            }
            if !seen.insert(model) {
                return Err(config_error(format!(
                    "provider_fallback_models: duplicate entry `{model}`"
                )));
            }
            if Some(model.as_str()) == self.provider_model_id.as_deref() {
                return Err(config_error(format!(
                    "provider_fallback_models: `{model}` repeats the primary model"
                )));
            }
        }
        Ok(())
    }

    /// D38: a declared per-model context window must be a positive token count, and its
    /// provider/model keys must be non-empty.
    pub fn validate_context(&self) -> Result<(), Error> {
        for (provider, model, tokens) in self.context_windows.entries() {
            if provider.trim().is_empty() || model.trim().is_empty() {
                return Err(config_error(
                    "context_windows: provider and model keys must be non-empty".to_string(),
                ));
            }
            if tokens == 0 {
                return Err(config_error(format!(
                    "context_windows: `{provider}` / `{model}` must declare at least 1 token"
                )));
            }
        }
        Ok(())
    }

    /// D24/D33 startup completeness check: when `max_cost_micros` is set, every model the config
    /// can call (the boot model, each chain model and each configured expert) must have a
    /// pricing entry.
    pub fn validate_pricing(&self) -> Result<(), Error> {
        let Some(limit) = self.limits.max_cost_micros else {
            return Ok(());
        };
        let mut models: Vec<(String, String)> = Vec::new();
        let boot_provider = match self.provider {
            ProviderSelection::Demo => "demo",
            ProviderSelection::Genai => "genai",
        };
        if let Some(model) = &self.provider_model_id {
            models.push((boot_provider.to_string(), model.clone()));
        } else if self.provider == ProviderSelection::Demo {
            models.push(("demo".to_string(), "demo-model".to_string()));
        }
        for model in &self.provider_fallback_models {
            models.push((boot_provider.to_string(), model.clone()));
        }
        for expert in &self.experts {
            models.push((
                expert.selection.provider.clone(),
                expert.selection.model.clone(),
            ));
        }
        for (provider, model) in models {
            if self.pricing.rates(&provider, &model).is_none() {
                let message = format!(
                    "pricing: missing price entry for provider `{provider}` model `{model}` \
                     while max_cost_micros = {limit} is set"
                );
                return Err(Error::with_detail(
                    ErrorCode::Internal,
                    json!({
                        "kind": "config",
                        "provider": provider,
                        "model": model,
                        "message": message,
                    }),
                ));
            }
        }
        Ok(())
    }
}

fn config_error(message: String) -> Error {
    Error::with_detail(
        ErrorCode::Internal,
        json!({ "kind": "config", "message": message }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn precedence_is_cli_over_env_over_file_over_default() {
        let cli = ConfigOverrides {
            provider_model_id: Some("cli-model".into()),
            ..ConfigOverrides::default()
        };
        let env = ConfigOverrides {
            provider_model_id: Some("env-model".into()),
            max_turns: Some(7),
            ..ConfigOverrides::default()
        };
        let file = ConfigOverrides {
            provider_model_id: Some("file-model".into()),
            max_turns: Some(5),
            approval_wait_ms: Some(999),
            ..ConfigOverrides::default()
        };
        // Deliberately out of order to prove resolution sorts by precedence.
        let cfg = AppConfig::resolve(&[
            (ConfigLayer::File, file),
            (ConfigLayer::Cli, cli),
            (ConfigLayer::Env, env),
        ]);

        assert_eq!(cfg.provider_model_id.as_deref(), Some("cli-model"));
        assert_eq!(cfg.limits.max_turns, Some(7), "env beats file");
        assert_eq!(
            cfg.limits.approval_wait_ms, 999,
            "file sets what nothing else does"
        );
        assert_eq!(
            cfg.provider,
            ProviderSelection::Demo,
            "default when no layer sets it"
        );
        assert_eq!(cfg.session_store, SessionStoreKind::Memory);
    }

    #[test]
    fn the_provider_base_url_follows_the_same_precedence() {
        let env = ConfigOverrides {
            provider_base_url: Some("http://127.0.0.1:11434/v1".into()),
            ..ConfigOverrides::default()
        };
        let file = ConfigOverrides {
            provider_base_url: Some("http://file.example/v1".into()),
            ..ConfigOverrides::default()
        };
        let cfg = AppConfig::resolve(&[(ConfigLayer::File, file), (ConfigLayer::Env, env)]);
        assert_eq!(
            cfg.provider_base_url.as_deref(),
            Some("http://127.0.0.1:11434/v1"),
            "a local model server configured in the environment outranks the file"
        );
        assert_eq!(
            AppConfig::resolve(&[]).provider_base_url,
            None,
            "no endpoint override by default"
        );
    }

    #[test]
    fn provider_effort_follows_the_same_precedence() {
        use crate::domain::effort::Effort;

        let cli = ConfigOverrides {
            provider_effort: Some(Effort::High),
            ..ConfigOverrides::default()
        };
        let file = ConfigOverrides {
            provider_effort: Some(Effort::Low),
            ..ConfigOverrides::default()
        };
        let cfg = AppConfig::resolve(&[(ConfigLayer::File, file), (ConfigLayer::Cli, cli)]);
        assert_eq!(cfg.provider_effort, Some(Effort::High));
        assert_eq!(AppConfig::resolve(&[]).provider_effort, None);
    }

    #[test]
    fn no_layer_yields_defaults() {
        let cfg = AppConfig::resolve(&[]);
        assert_eq!(cfg, AppConfig::default());
        assert_eq!(cfg.limits.approval_wait_ms, 60_000);
        assert!(
            cfg.experts.is_empty(),
            "no experts unless the file names them"
        );
    }

    #[test]
    fn expert_profiles_ride_the_file_layer_and_a_silent_layer_does_not_erase_them() {
        let profile = crate::domain::expert::ExpertProfile {
            name: "review".into(),
            charter: "review a patch".into(),
            not_for: "retrieval".into(),
            system_prompt: "review code".into(),
            selection: crate::domain::request::ModelSelection::new("genai", "cheap"),
            max_material_bytes: 1024,
            max_output_bytes: 512,
            timeout_ms: 1000,
        };
        let file = ConfigOverrides {
            experts: Some(vec![profile.clone()]),
            ..ConfigOverrides::default()
        };
        let env = ConfigOverrides {
            max_turns: Some(3),
            ..ConfigOverrides::default()
        };
        let cfg = AppConfig::resolve(&[(ConfigLayer::File, file), (ConfigLayer::Env, env)]);
        assert_eq!(cfg.experts, vec![profile]);
    }

    const TEST_BASE_URL: &str = "https://example.test/v1/";

    #[test]
    fn validate_refuses_genai_without_a_model() {
        let cfg = AppConfig {
            provider: ProviderSelection::Genai,
            provider_model_id: None,
            provider_base_url: Some(TEST_BASE_URL.into()),
            ..AppConfig::default()
        };
        let err = cfg.validate().unwrap_err();
        assert_eq!(err.detail().unwrap()["kind"], "config");
        assert!(err.detail().unwrap()["message"]
            .as_str()
            .unwrap_or_default()
            .contains("provider_model_id"));

        let empty = AppConfig {
            provider: ProviderSelection::Genai,
            provider_model_id: Some("  ".into()),
            provider_base_url: Some(TEST_BASE_URL.into()),
            ..AppConfig::default()
        };
        assert!(
            empty.validate().is_err(),
            "a blank model id is still missing"
        );
    }

    #[test]
    fn validate_refuses_demo_with_a_model_id() {
        let cfg = AppConfig {
            provider: ProviderSelection::Demo,
            provider_model_id: Some("demo-alt".into()),
            ..AppConfig::default()
        };
        let err = cfg.validate().unwrap_err();
        assert_eq!(err.detail().unwrap()["kind"], "config");
    }

    #[test]
    fn validate_refuses_a_zero_in_flight_cap() {
        let cfg = AppConfig {
            limits: Limits {
                max_outstanding_calls: Some(0),
                ..Limits::default()
            },
            ..AppConfig::default()
        };
        let err = cfg.validate().unwrap_err();
        assert!(err.detail().unwrap()["message"]
            .as_str()
            .unwrap_or_default()
            .contains("max_outstanding_calls"));
    }

    #[test]
    fn validate_refuses_genai_without_a_base_url() {
        let cfg = AppConfig {
            provider: ProviderSelection::Genai,
            provider_model_id: Some("open_router::x/y:free".into()),
            ..AppConfig::default()
        };
        let err = cfg.validate().unwrap_err();
        assert_eq!(err.detail().unwrap()["kind"], "config");
        assert!(err.detail().unwrap()["message"]
            .as_str()
            .unwrap_or_default()
            .contains("provider_base_url"));
    }

    #[test]
    fn validate_refuses_present_but_empty_string_settings() {
        let empty_url = AppConfig {
            provider: ProviderSelection::Genai,
            provider_model_id: Some("open_router::x/y:free".into()),
            provider_base_url: Some("   ".into()),
            ..AppConfig::default()
        };
        let err = empty_url.validate().unwrap_err();
        assert!(err.detail().unwrap()["message"]
            .as_str()
            .unwrap_or_default()
            .contains("provider_base_url"));

        let empty_policy = AppConfig {
            policy_profile_path: Some("".into()),
            ..AppConfig::default()
        };
        let err = empty_policy.validate().unwrap_err();
        assert!(err.detail().unwrap()["message"]
            .as_str()
            .unwrap_or_default()
            .contains("policy_profile_path"));
    }

    #[test]
    fn a_valid_genai_config_passes_validate() {
        let cfg = AppConfig {
            provider: ProviderSelection::Genai,
            provider_model_id: Some("open_router::x/y:free".into()),
            provider_base_url: Some(TEST_BASE_URL.into()),
            ..AppConfig::default()
        };
        cfg.validate().expect("genai with a model is consistent");
    }

    #[test]
    fn a_valid_fallback_chain_passes_validate() {
        let cfg = AppConfig {
            provider: ProviderSelection::Genai,
            provider_model_id: Some("openai::x".into()),
            provider_fallback_models: vec!["openai::y".into(), "openai::z".into()],
            provider_base_url: Some(TEST_BASE_URL.into()),
            ..AppConfig::default()
        };
        cfg.validate()
            .expect("a distinct non-empty chain is consistent");
    }

    #[test]
    fn a_duplicate_fallback_entry_is_refused() {
        let cfg = AppConfig {
            provider: ProviderSelection::Genai,
            provider_model_id: Some("openai::x".into()),
            provider_fallback_models: vec!["openai::y".into(), "openai::y".into()],
            provider_base_url: Some(TEST_BASE_URL.into()),
            ..AppConfig::default()
        };
        let err = cfg.validate().unwrap_err();
        assert_eq!(err.detail().unwrap()["kind"], "config");
        assert!(err.detail().unwrap()["message"]
            .as_str()
            .unwrap_or_default()
            .contains("openai::y"));
    }

    #[test]
    fn a_fallback_entry_repeating_the_primary_is_refused() {
        let cfg = AppConfig {
            provider: ProviderSelection::Genai,
            provider_model_id: Some("openai::x".into()),
            provider_fallback_models: vec!["openai::x".into()],
            provider_base_url: Some(TEST_BASE_URL.into()),
            ..AppConfig::default()
        };
        let err = cfg.validate().unwrap_err();
        assert!(err.detail().unwrap()["message"]
            .as_str()
            .unwrap_or_default()
            .contains("openai::x"));
    }

    #[test]
    fn an_empty_fallback_entry_is_refused() {
        let cfg = AppConfig {
            provider: ProviderSelection::Genai,
            provider_model_id: Some("openai::x".into()),
            provider_fallback_models: vec!["".into()],
            provider_base_url: Some(TEST_BASE_URL.into()),
            ..AppConfig::default()
        };
        assert!(cfg.validate().is_err());
    }

    #[test]
    fn a_non_empty_chain_with_demo_is_refused() {
        let cfg = AppConfig {
            provider: ProviderSelection::Demo,
            provider_fallback_models: vec!["openai::y".into()],
            ..AppConfig::default()
        };
        let err = cfg.validate().unwrap_err();
        assert!(err.detail().unwrap()["message"]
            .as_str()
            .unwrap_or_default()
            .contains("fallback"));
    }

    #[test]
    fn pricing_requires_an_entry_for_every_fallback_model_under_a_cost_cap() {
        let mut cfg = AppConfig {
            provider: ProviderSelection::Genai,
            provider_model_id: Some("openai::x".into()),
            provider_fallback_models: vec!["openai::y".into()],
            limits: Limits {
                max_cost_micros: Some(100),
                ..Limits::default()
            },
            provider_base_url: Some(TEST_BASE_URL.into()),
            ..AppConfig::default()
        };
        cfg.pricing.insert(
            "genai",
            "openai::x",
            crate::domain::pricing::PriceRates {
                input: 1_000_000,
                output: 2_000_000,
                cache_read: 0,
                cache_write: 0,
            },
        );
        let err = cfg.validate().unwrap_err();
        assert!(err.detail().unwrap()["message"]
            .as_str()
            .unwrap_or_default()
            .contains("openai::y"));

        cfg.pricing.insert(
            "genai",
            "openai::y",
            crate::domain::pricing::PriceRates {
                input: 500_000,
                output: 1_000_000,
                cache_read: 0,
                cache_write: 0,
            },
        );
        cfg.validate().expect("a fully priced chain validates");
    }
    #[test]
    fn context_policy_and_windows_resolve_and_validate() {
        use crate::domain::context::{ContextPolicyMode, ContextWindowTable};

        let cli = ConfigOverrides {
            context_policy: Some(ContextPolicyMode::None),
            ..ConfigOverrides::default()
        };
        let mut windows = ContextWindowTable::default();
        windows.insert("genai", "openai::test-model", 128_000);
        let file = ConfigOverrides {
            context_windows: Some(windows.clone()),
            ..ConfigOverrides::default()
        };
        let cfg = AppConfig::resolve(&[(ConfigLayer::File, file), (ConfigLayer::Cli, cli)]);
        assert_eq!(cfg.context_policy, ContextPolicyMode::None);
        assert_eq!(
            cfg.context_windows.tokens("genai", "openai::test-model"),
            Some(128_000)
        );
        cfg.validate_context()
            .expect("a positive declared window validates");

        let mut zero = ContextWindowTable::default();
        zero.insert("genai", "openai::test-model", 0);
        let bad = AppConfig {
            context_windows: zero,
            ..AppConfig::default()
        };
        let err = bad.validate_context().unwrap_err();
        assert!(err.detail().unwrap()["message"]
            .as_str()
            .unwrap_or_default()
            .contains("at least 1 token"));
    }
}
