//! The single wiring point (JigsawFlow §0): constructs and registers capabilities.
//!
//! **Lifecycle — construct → register → run.** Construction builds each object in memory and does
//! nothing else: no `get`, no file system, no socket. Registration only adds to the pool. Every
//! side-effecting setup is lazy, on the component's own first access (Lightweight Initialization
//! Pattern, §5): the file session store verifies/creates its `0700` directory on the first append,
//! the fs facade creates its run-scoped temp root on its first call. Exactly one explicit pre-run
//! step remains where startup *ordering* is load-bearing — `commands::start::prepare_with_config`
//! applies confinement before the tokio runtime exists. The config file is read once, by `main`,
//! and handed to both boot and that step.
//!
//! This is the only place that constructs and registers. Two D17 rules shape it:
//!
//! 1. **Null objects first, always.** Every contract type has a null object registered before
//!    anything is constructed, so the registry never answers "absent": `get` always returns
//!    something that fills the contract, and a missing, failed or retired module *is* its null
//!    object (whose methods return `capability_missing`, naming the module).
//! 2. **A failing module does not stop the daemon.** Each real module is constructed in its own
//!    step; a failure is reported through the diagnostics contract and its null object keeps
//!    serving. Only a failure that makes serving impossible is a startup error (R1).
//!
//! Every module is then wrapped once, at construction, in its containment guard
//! (`boot/containment.rs`), and the guarded instance is what the registry and every
//! component receive. What boot could not build is named in the [`BootReport`].
//!
//! **Boot data is not a capability.** The live health roster ([`ModuleStatus`]), the boot
//! construction snapshot ([`BootReport`]), the MCP child-process owner, and the assembled
//! registry/daemon wiring are values boot registers for observability or cleanup, never
//! capabilities a caller resolves as a fallback: they have no null object, are registered
//! unconditionally, and their absence is an internal wiring error, not a degraded module.

pub mod containment;
pub mod guarded;
mod module_builder;
pub mod null;

use std::path::PathBuf;
use std::sync::Arc;

use crate::boot::containment::{ModuleHealth, ModuleStatus};
use crate::boot::guarded::{
    GuardedApprovalRegistry, GuardedApprovalSource, GuardedClock, GuardedConfig,
    GuardedConfinement, GuardedConversationStore, GuardedDiagnostics, GuardedFs, GuardedNetwork,
    GuardedPolicy, GuardedProcess, GuardedProvider, GuardedRunService, GuardedSessionStore,
    GuardedToolRegistry, GuardedTransform,
};
#[cfg(feature = "cli")]
use crate::boot::guarded::{GuardedControl, GuardedDaemon};
use crate::boot::module_builder::{build_module, Wiring};
use crate::boot::null::{
    NullApprovalRegistry, NullApprovalSource, NullClock, NullConfig, NullConfinement,
    NullConversationStore, NullDiagnostics, NullFs, NullNetwork, NullPolicy, NullProcess,
    NullProvider, NullRunService, NullSessionStore, NullToolRegistry, NullTransform,
};
#[cfg(feature = "cli")]
use crate::boot::null::{NullControl, NullDaemon};
use crate::components::approval_bridge::ApprovalBridge;
use crate::components::conversation::MemoryConversation;
use crate::components::provider_map::ProviderMap;
use crate::components::run_loop::RunLoop;
#[cfg(feature = "cli")]
use crate::components::runtime::{Runtime, RuntimeWiring};
use crate::components::session::MemorySession;
use crate::components::tool_registry::CatalogueRegistry;
#[cfg(feature = "cli")]
use crate::components::tools::expert::expert_tools;
#[cfg(feature = "cli")]
use crate::components::tools::fs::fs_tools;
#[cfg(feature = "cli")]
use crate::components::tools::http::http_tools;
#[cfg(feature = "cli")]
use crate::components::tools::process_tools;
use crate::contracts::approval::{ApprovalRegistry, ApprovalSource};
use crate::contracts::clock::Clock;
use crate::contracts::config::Config;
use crate::contracts::confinement::Confinement;
#[cfg(feature = "cli")]
use crate::contracts::control::Control;
use crate::contracts::conversation::ConversationStore;
#[cfg(feature = "cli")]
use crate::contracts::daemon::Daemon;
use crate::contracts::diagnostics::{Diagnostic, Diagnostics};
use crate::contracts::fs::Fs;
use crate::contracts::network::Network;
use crate::contracts::policy::Policy;
use crate::contracts::process::Process;
use crate::contracts::provider::Provider;
use crate::contracts::run_service::RunService;
use crate::contracts::session::SessionStore;
#[cfg(not(all(feature = "cli", feature = "demo")))]
use crate::contracts::tool::ToolCatalog;
use crate::contracts::tool::ToolRegistry;
use crate::contracts::transform::Transform;
use crate::domain::config::{AppConfig, SessionStoreKind};
use crate::domain::error::Error;
use crate::facades::clock::SystemClock;
use crate::facades::config::{FileConfig, ResolvedConfig};
use crate::facades::confinement::LandlockConfinement;
use crate::facades::conversation_file::FileConversationStore;
#[cfg(feature = "demo")]
use crate::facades::demo::demo_catalog;
use crate::facades::demo::{DemoProvider, DemoTransform, SnapshotPolicy};
use crate::facades::diagnostics::StderrDiagnostics;
use crate::facades::fs::RealFs;
use crate::facades::network::RealNetwork;
use crate::facades::process::RealProcess;
use crate::facades::session_file::FileSessionStore;
#[cfg(feature = "cli")]
use crate::facades::socket::UnixControl;
use crate::registry::app;

/// What boot built, and what it could not.
///
/// Registered as a value so the daemon's start can log it without threading a return type
/// through every command. The list is a snapshot of construction: a module retired *later* by
/// its guard turns unhealthy in [`ModuleStatus`], which `runtime.status` reports live.
#[derive(Debug, Clone, Default)]
pub struct BootReport {
    pub modules: Vec<ModuleHealth>,
}

impl BootReport {
    /// The modules serving as their null object at boot, in declaration order.
    pub fn unavailable(&self) -> impl Iterator<Item = &ModuleHealth> {
        self.modules.iter().filter(|module| !module.healthy)
    }
}

impl std::fmt::Display for BootReport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let unavailable: Vec<&str> = self.unavailable().map(|module| module.name).collect();
        write!(
            f,
            "{} module(s) registered, unavailable: {}",
            self.modules.len(),
            if unavailable.is_empty() {
                "none".to_string()
            } else {
                unavailable.join(", ")
            }
        )
    }
}

/// Register the foundation capabilities with the shipped defaults (the demo provider).
///
/// `main` uses [`bootstrap_with_config`] so a daemon honours the host's provider
/// selection; this entry point stays configuration-free so a library embedder and the test
/// suites never depend on a file in the user's home.
pub fn bootstrap() -> Result<(), Error> {
    bootstrap_with_config(&AppConfig::default())
}

/// Bootstrap with the host's config resolved from the same path `start` uses (`--config`,
/// else the XDG default). A convenience for embedders and tests that hold a path rather than a
/// loaded config; the daemon's `main` loads the file itself and calls [`bootstrap_with_config`],
/// so a daemon start reads it once.
pub fn bootstrap_with_config_path(config_path: Option<PathBuf>) -> Result<(), Error> {
    let loaded = FileConfig::new(config_path).load_bundle()?;
    #[cfg(feature = "mcp")]
    {
        bootstrap_with_config_and_mcp(&loaded.config, &loaded.mcp_servers)
    }
    #[cfg(not(feature = "mcp"))]
    {
        bootstrap_with_config(&loaded.config)
    }
}

/// Bootstrap with the host's config and its configured `[[mcp_server]]` tables (D28).
#[cfg(feature = "mcp")]
pub fn bootstrap_with_config_and_mcp(
    config: &AppConfig,
    mcp_servers: &[crate::contracts::config::McpServerConfig],
) -> Result<(), Error> {
    bootstrap_impl(config, mcp_servers)
}

/// The real wiring point: every collaborator is constructed once, here (JigsawFlow §0).
///
/// Construction is side-effect free (see the module docs): each `built` expression below resolves
/// what it needs in memory, and the side-effecting preparation happens on the component's first
/// access.
pub fn bootstrap_with_config(config: &AppConfig) -> Result<(), Error> {
    #[cfg(feature = "mcp")]
    {
        bootstrap_impl(config, &[])
    }
    #[cfg(not(feature = "mcp"))]
    {
        bootstrap_impl(config)
    }
}

fn bootstrap_impl(
    config: &AppConfig,
    #[cfg(feature = "mcp")] mcp_servers: &[crate::contracts::config::McpServerConfig],
) -> Result<(), Error> {
    config.validate()?;
    let status = Arc::new(ModuleStatus::new());
    app::register(Arc::clone(&status));
    // The report channel is itself a contained capability: its guard is built over a raw stderr
    // sink (a module cannot report its own retirement through itself), and the registry holds
    // the guarded sink after the null object.
    let raw_diagnostics: Arc<dyn Diagnostics> = Arc::new(StderrDiagnostics::for_process());
    let raw_wiring = Wiring::new(Arc::clone(&raw_diagnostics), Arc::clone(&status));
    let diagnostics = build_module::<dyn Diagnostics, NullDiagnostics, GuardedDiagnostics>(
        &raw_wiring,
        "diagnostics",
        Ok(Arc::clone(&raw_diagnostics)),
    );
    let wiring = Wiring::new(Arc::clone(&diagnostics), Arc::clone(&status));

    // D19: the registry's optional trace callback (its own hook, no wrapper). `get`/`register`
    // become `trace` lines — off unless `INNERVATE_LOG=trace`. The callback never touches the
    // registry itself (that deadlocks: JigsawFlow §3.8).
    let registry_log = Arc::clone(&diagnostics);
    app::set_trace_callback(move |event| {
        let line = match event {
            singleton_registry::RegistryEvent::Register { type_name } => {
                Diagnostic::trace("registry", format!("register {type_name}"))
            }
            singleton_registry::RegistryEvent::RegisterCompleted { type_name } => {
                Diagnostic::trace("registry", format!("registered {type_name}"))
            }
            singleton_registry::RegistryEvent::Get { type_name, found } => {
                Diagnostic::trace("registry", format!("get {type_name} (found={found})"))
            }
            singleton_registry::RegistryEvent::Contains { type_name, found } => {
                Diagnostic::trace("registry", format!("contains {type_name} (found={found})"))
            }
            _ => return,
        };
        registry_log.report(line);
    });
    diagnostics.report(Diagnostic::info("boot", "wiring modules"));

    let config_cap = build_module::<dyn Config, NullConfig, GuardedConfig>(
        &wiring,
        "config",
        Ok(Arc::new(ResolvedConfig::new(config.clone())) as Arc<dyn Config>),
    );

    // --- the modules -------------------------------------------------------
    //
    // Each `build_module` call has the same three steps: null object registered first, the real
    // implementation constructed (or its failure reported), and the guarded instance
    // registered. A `built` expression returning `Err` is not a startup failure.

    let clock = build_module::<dyn Clock, NullClock, GuardedClock>(
        &wiring,
        "clock",
        Ok(Arc::new(SystemClock) as Arc<dyn Clock>),
    );

    // R26: memory is the default store; `session_store = "file"` swaps in the append-only
    // NDJSON log under the XDG state dir. Construction only resolves the path: the directory is
    // verified and created `0700` on the first append (lazy init), before a single record is
    // written (R21), so boot performs no file-system work here.
    let session_store = build_module::<dyn SessionStore, NullSessionStore, GuardedSessionStore>(
        &wiring,
        "session_store",
        match config.session_store {
            SessionStoreKind::Memory => {
                Ok(Arc::new(MemorySession::default()) as Arc<dyn SessionStore>)
            }
            SessionStoreKind::File => FileSessionStore::from_state_dir()
                .map(|store| Arc::new(store) as Arc<dyn SessionStore>),
        },
    );

    // D30: conversation transcripts follow the same durability selection. Memory lasts for
    // the daemon's lifetime; the file store keeps one NDJSON transcript per session id under
    // the XDG state dir, lazily prepared on the first save (like the run log).
    let conversation_store =
        build_module::<dyn ConversationStore, NullConversationStore, GuardedConversationStore>(
            &wiring,
            "conversation_store",
            match config.session_store {
                SessionStoreKind::Memory => {
                    Ok(Arc::new(MemoryConversation::new()) as Arc<dyn ConversationStore>)
                }
                SessionStoreKind::File => FileConversationStore::from_state_dir()
                    .map(|store| Arc::new(store) as Arc<dyn ConversationStore>),
            },
        );

    // R15: the fs facade is the only place the file system is touched; the tools execute through
    // the contract, and the loop canonicalises and authorises every resource before them. The
    // facade is configured only: its run-scoped temp root is created on its first call.
    let temp_root = RealFs::default_temp_root();
    let fs = build_module::<dyn Fs, NullFs, GuardedFs>(
        &wiring,
        "fs",
        Ok(Arc::new(RealFs::new(temp_root.clone())) as Arc<dyn Fs>),
    );

    // R16: the process supervisor is the only place a child is spawned; the process-backed tools
    // build argv from validated arguments and execute through this contract.
    let process = build_module::<dyn Process, NullProcess, GuardedProcess>(
        &wiring,
        "process",
        Ok(Arc::new(RealProcess::new()) as Arc<dyn Process>),
    );

    // R18: the network facade is the only place an outbound connection is opened. The shipped
    // default is https only, public addresses only, no proxies — the run's snapshot then decides
    // whether `http.get` may be used at all and which hosts it may reach.
    let network = build_module::<dyn Network, NullNetwork, GuardedNetwork>(
        &wiring,
        "network",
        Ok(Arc::new(RealNetwork::new()) as Arc<dyn Network>),
    );

    // R15: the kernel boundary capability. It is constructed unconfined and applied by the daemon
    // start before the async runtime exists (the facade documents why the application point is the
    // daemon's own thread); the runtime only ever *reports* what the kernel enforces.
    let confinement = build_module::<dyn Confinement, NullConfinement, GuardedConfinement>(
        &wiring,
        "confinement",
        Ok(Arc::new(LandlockConfinement::new()) as Arc<dyn Confinement>),
    );

    // R6/D10: one provider seam for the whole process. The run loop streams from it, and every
    // configured expert issues its single request through the same map — the map routes by the
    // request's typed selection, so no second locator or global model exists (R8).
    let provider = build_module::<dyn Provider, NullProvider, GuardedProvider>(
        &wiring,
        "provider",
        build_provider(config),
    );

    // R13/R14: the two pure in-process decisions the loop makes per call.
    let policy = build_module::<dyn Policy, NullPolicy, GuardedPolicy>(
        &wiring,
        "policy",
        Ok(Arc::new(SnapshotPolicy) as Arc<dyn Policy>),
    );
    let transform = build_module::<dyn Transform, NullTransform, GuardedTransform>(
        &wiring,
        "transform",
        Ok(Arc::new(DemoTransform) as Arc<dyn Transform>),
    );

    // R20: the approval bridge is one instance behind two contract faces (the loop's question,
    // the runtime's response routing). Each face gets its own guard: a panic in one is contained
    // to it, and the status report names both.
    let bridge = Arc::new(ApprovalBridge::new());
    let approval = build_module::<dyn ApprovalSource, NullApprovalSource, GuardedApprovalSource>(
        &wiring,
        "approval",
        Ok(Arc::clone(&bridge) as Arc<dyn ApprovalSource>),
    );
    let approvals =
        build_module::<dyn ApprovalRegistry, NullApprovalRegistry, GuardedApprovalRegistry>(
            &wiring,
            "approval_registry",
            Ok(bridge as Arc<dyn ApprovalRegistry>),
        );

    // R2: the single run loop both paths reach, over the guarded collaborators (so a call site
    // already holds the slot the guard retires).
    let run_loop = RunLoop::new(
        Arc::clone(&provider),
        Arc::clone(&policy),
        Arc::clone(&transform),
        Arc::clone(&approval),
        Arc::clone(&clock),
        Arc::clone(&session_store),
        Arc::clone(&conversation_store),
        Arc::clone(&fs),
    );
    let run_service = build_module::<dyn RunService, NullRunService, GuardedRunService>(
        &wiring,
        "run_service",
        Ok(Arc::new(run_loop) as Arc<dyn RunService>),
    );

    #[cfg(feature = "cli")]
    let control = build_module::<dyn Control, NullControl, GuardedControl>(
        &wiring,
        "control",
        Ok(Arc::new(UnixControl) as Arc<dyn Control>),
    );

    // --- the published tool catalogue -------------------------------------
    //
    // D25: only the CLI host surface exposes a daemon tool catalogue; the engine build stops at
    // the contracts. D26: the demo stand-ins are compiled in only with the `demo` feature.

    #[cfg(feature = "cli")]
    let catalogue = {
        let mut catalogue = {
            #[cfg(feature = "demo")]
            {
                demo_catalog()
            }
            #[cfg(not(feature = "demo"))]
            {
                ToolCatalog::new()
            }
        };
        for tool in fs_tools(Arc::clone(&fs), temp_root) {
            catalogue = catalogue.with(tool);
        }
        for tool in process_tools(Arc::clone(&process)) {
            catalogue = catalogue.with(tool);
        }
        for tool in http_tools(Arc::clone(&network)) {
            catalogue = catalogue.with(tool);
        }
        // D10/R31: every configured `[[expert]]` profile becomes one `expert.<name>` tool in the
        // published catalogue. The host authored its charter, model and caps; the tool itself has
        // no authority beyond the single provider request.
        for tool in expert_tools(&config.experts, Arc::clone(&provider)) {
            catalogue = catalogue.with(tool);
        }

        // D28/R19: import every configured MCP server's advertised tools as ordinary `Tool`s.
        // A server that fails to start/list is logged and contributes no tools (D17).
        #[cfg(feature = "mcp")]
        {
            let (mcp_tools, mcp_runtime) =
                crate::components::mcp::spawn_servers(mcp_servers, &diagnostics);
            for tool in mcp_tools {
                catalogue = catalogue.with(tool);
            }
            app::register(mcp_runtime);
        }
        catalogue
    };
    #[cfg(not(feature = "cli"))]
    let catalogue = ToolCatalog::new();

    let tool_registry = build_module::<dyn ToolRegistry, NullToolRegistry, GuardedToolRegistry>(
        &wiring,
        "tool_registry",
        Ok(Arc::new(CatalogueRegistry::new(catalogue)) as Arc<dyn ToolRegistry>),
    );

    #[cfg(feature = "cli")]
    {
        let runtime = Runtime::new(RuntimeWiring {
            run_service: Arc::clone(&run_service),
            approvals: Arc::clone(&approvals),
            tools: Arc::clone(&tool_registry),
            instance_id: crate::facades::random::hex(8),
            confinement: Arc::clone(&confinement),
            sessions: Arc::clone(&session_store),
            modules: Arc::clone(&status),
            diagnostics: Arc::clone(&diagnostics),
            config: Arc::clone(&config_cap),
            control: Arc::clone(&control),
            provider_effort: config.provider_effort,
            provider_fallback_models: config.provider_fallback_models.clone(),
            context_policy: config.context_policy,
            context_windows: config.context_windows.clone(),
        });
        let _daemon = build_module::<dyn Daemon, NullDaemon, GuardedDaemon>(
            &wiring,
            "daemon",
            Ok(Arc::new(runtime) as Arc<dyn Daemon>),
        );
    }
    #[cfg(not(feature = "cli"))]
    let _ = &config_cap;

    // D25: without the CLI host surface these modules are still constructed and registered as
    // engine contracts; they simply have no daemon runtime consuming them.
    #[cfg(not(feature = "cli"))]
    let _ = (
        &process,
        &network,
        &confinement,
        &approvals,
        &run_service,
        &tool_registry,
    );
    #[cfg(all(feature = "mcp", not(feature = "cli")))]
    let _ = mcp_servers;

    // The construction record, for the daemon's start to log. `runtime.status` reports the live
    // roster (`ModuleStatus`), which also reflects later retirements.
    app::register(BootReport {
        modules: status.modules(),
    });

    Ok(())
}

/// Shut down the MCP adapter's spawned child processes (D28/D17). Boot data, not a capability:
/// the adapter owns every child, and this is the clean-exit path that kills and reaps them.
#[cfg(feature = "mcp")]
pub fn shutdown_mcp() -> Result<(), Error> {
    let mcp = app::get::<Arc<crate::components::mcp::McpRuntime>>()
        .map_err(|error| Error::internal(format!("mcp runtime not registered: {error}")))?;
    mcp.shutdown();
    Ok(())
}

/// The provider the daemon streams from: the feature-gated `genai` adapter when it is
/// compiled *and* the config selects it, otherwise the deterministic demo provider (the
/// unchanged default). One adapter serves every model of its provider; a per-request
/// selection picks the model for that turn (D10/R31).
fn build_provider(config: &AppConfig) -> Result<Arc<dyn Provider>, Error> {
    #[cfg(feature = "provider-genai")]
    if let Some(provider) = genai_provider(config)? {
        return Ok(provider);
    }
    #[cfg(not(feature = "provider-genai"))]
    let _ = config;
    // The default provider is also registered under its own identity name, so a request that
    // explicitly selects `demo` resolves instead of failing closed as "unregistered". An
    // unknown name still fails closed (R20): only boot registers providers.
    let demo = Arc::new(DemoProvider) as Arc<dyn Provider>;
    Ok(Arc::new(ProviderMap::new(demo.clone()).with(demo)))
}

/// Build the `genai` adapter when the config selects a real model and the credential is
/// present. R21: the key is read from the environment **here**, moved into the adapter and
/// never into `AppConfig`, a tool description, an event or a log line.
#[cfg(feature = "provider-genai")]
fn genai_provider(config: &AppConfig) -> Result<Option<Arc<dyn Provider>>, Error> {
    if config.provider != crate::domain::config::ProviderSelection::Genai {
        return Ok(None);
    }
    let Some(model) = config.provider_model_id.clone() else {
        return Ok(None);
    };
    let Ok(key) = std::env::var(crate::facades::config::PROVIDER_KEY_ENV) else {
        // `start::prepare_with_config` already refuses a configured real model without its
        // credential;
        // the demo provider is the honest fallback for a library bootstrap that never starts.
        return Ok(None);
    };
    // A selected real provider that cannot be constructed must not silently degrade to the
    // demo provider: that would run the wrong model (R20).
    let adapter = Arc::new(crate::facades::provider_genai::GenaiProvider::new(
        key,
        model,
        config.provider_base_url.clone(),
    )?) as Arc<dyn Provider>;
    Ok(Some(Arc::new(
        ProviderMap::new(adapter.clone()).with(adapter),
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bootstrap_registers_the_foundation_contracts() {
        bootstrap().expect("bootstrap succeeds");
        assert!(app::get::<Arc<dyn Clock>>().is_ok());
        assert!(app::get::<Arc<dyn SessionStore>>().is_ok());
        assert!(app::get::<Arc<dyn ConversationStore>>().is_ok());
        assert!(app::get::<Arc<dyn RunService>>().is_ok());
        assert!(app::get::<Arc<dyn ApprovalSource>>().is_ok());
        assert!(app::get::<Arc<dyn ApprovalRegistry>>().is_ok());
        #[cfg(feature = "cli")]
        assert!(app::get::<Arc<dyn Daemon>>().is_ok());
        assert!(app::get::<Arc<dyn Diagnostics>>().is_ok());
        assert!(app::get::<Arc<ModuleStatus>>().is_ok());
        assert!(
            app::get::<Arc<dyn Fs>>().is_ok(),
            "the fs facade is registered"
        );
        assert!(
            app::get::<Arc<dyn Process>>().is_ok(),
            "the process supervisor is registered"
        );
        assert!(
            app::get::<Arc<dyn Network>>().is_ok(),
            "the network facade is registered"
        );
        assert!(
            app::get::<Arc<dyn Confinement>>().is_ok(),
            "the confinement capability is registered"
        );
        assert!(
            app::get::<Arc<dyn Provider>>().is_ok(),
            "the provider seam is registered"
        );
    }

    #[test]
    fn boot_constructs_the_file_store_without_creating_its_directory() {
        use crate::facades::session_file::state_sessions_dir;
        use std::sync::Mutex;

        // The store resolves its directory from the environment: hold the process env still while
        // this test runs and hands the same value to boot and to the assertion.
        static ENV: Mutex<()> = Mutex::new(());
        let root = std::env::temp_dir().join(format!("innervate-boot-{}-lazy", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("scratch dir");

        let _guard = ENV.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let previous = std::env::var_os("XDG_STATE_HOME");
        std::env::set_var("XDG_STATE_HOME", &root);

        let config = AppConfig {
            session_store: SessionStoreKind::File,
            ..AppConfig::default()
        };
        let started = bootstrap_with_config(&config);
        let sessions = state_sessions_dir();

        match previous {
            Some(value) => std::env::set_var("XDG_STATE_HOME", value),
            None => std::env::remove_var("XDG_STATE_HOME"),
        }

        started.expect("bootstrap succeeds");
        let sessions = sessions.expect("the state dir resolves");
        // Construct → register does no file-system work: the `0700` directory is created on the
        // first append (see the store's own laziness test), never during boot.
        assert!(
            !sessions.exists(),
            "boot must not create the state directory ({} exists)",
            sessions.display()
        );
    }

    #[test]
    fn the_boot_report_names_every_module_and_the_daemon_still_serves() {
        bootstrap().expect("bootstrap succeeds");
        let report = app::get::<BootReport>().expect("the boot report is registered");
        let named: Vec<&str> = report.modules.iter().map(|module| module.name).collect();
        for expected in [
            "clock",
            "session_store",
            "conversation_store",
            "fs",
            "process",
            "network",
            "confinement",
            "provider",
            "policy",
            "transform",
            "approval",
            "approval_registry",
            "run_service",
        ] {
            assert!(named.contains(&expected), "boot named {named:?}");
        }
        // Every registered contract type answers, whether or not its real module constructed.
        assert!(app::get::<Arc<dyn Fs>>().is_ok());
        assert!(app::get::<Arc<dyn SessionStore>>().is_ok());
    }

    #[test]
    fn tools_list_publishes_an_experts_charter_and_not_for_clause() {
        use crate::components::tools::expert::expert_tools;
        use crate::domain::expert::ExpertProfile;
        use crate::domain::request::ModelSelection;

        // The exact data path `tools.list` serialises: the published catalogue model value.
        let profile = ExpertProfile {
            name: "review".into(),
            charter: "Review a patch for correctness".into(),
            not_for: "fetching files; use fs.read".into(),
            system_prompt: "You review code.".into(),
            selection: ModelSelection::new("demo", "demo-model"),
            max_material_bytes: 1024,
            max_output_bytes: 512,
            timeout_ms: 1000,
        };
        let provider = Arc::new(DemoProvider) as Arc<dyn Provider>;
        let tools = expert_tools(&[profile], provider).into_iter().fold(
            crate::contracts::tool::ToolCatalog::new(),
            |catalog, tool| catalog.with(tool),
        );

        let published = tools.to_model_value();
        let expert = published
            .as_array()
            .and_then(|tools| tools.iter().find(|tool| tool["name"] == "expert.review"))
            .expect("the configured expert is published");
        let description = expert["description"].as_str().unwrap_or_default();
        assert!(description.contains("Review a patch for correctness"));
        assert!(description.contains("Not for: fetching files; use fs.read"));
        assert_eq!(expert["effect"]["class"], "read_only");
        assert_eq!(expert["effect"]["external_network"], true);
        assert_eq!(expert["effect"]["idempotent"], false);
    }
}
