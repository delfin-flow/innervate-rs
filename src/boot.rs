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
//! (`components/containment.rs`), and the guarded instance is what the registry and every
//! component receive. What boot could not build is named in the [`BootReport`].

use std::path::PathBuf;
use std::sync::Arc;

use serde_json::json;

use crate::components::approval_bridge::ApprovalBridge;
use crate::components::containment::{Guarded, ModuleHealth, ModuleStatus};
use crate::components::guarded::{
    GuardedApprovalRegistry, GuardedApprovalSource, GuardedClock, GuardedConfinement, GuardedFs,
    GuardedNetwork, GuardedPolicy, GuardedProcess, GuardedProvider, GuardedRunService,
    GuardedSessionStore, GuardedTransform,
};
use crate::components::null::{
    NullApprovalRegistry, NullApprovalSource, NullClock, NullConfinement, NullFs, NullNetwork,
    NullPolicy, NullProcess, NullProvider, NullRunService, NullSessionStore, NullTransform,
};
use crate::components::provider_map::ProviderMap;
use crate::components::run_loop::RunLoop;
use crate::components::runtime::Runtime;
use crate::components::session::MemorySession;
use crate::components::tools::expert::expert_tools;
use crate::components::tools::fs::fs_tools;
use crate::components::tools::http::http_tools;
use crate::components::tools::process_tools;
use crate::contracts::approval::{ApprovalRegistry, ApprovalSource};
use crate::contracts::clock::Clock;
use crate::contracts::config::Config;
use crate::contracts::confinement::Confinement;
use crate::contracts::diagnostics::{Diagnostic, Diagnostics};
use crate::contracts::fs::Fs;
use crate::contracts::network::Network;
use crate::contracts::policy::Policy;
use crate::contracts::process::Process;
use crate::contracts::provider::Provider;
use crate::contracts::run_service::RunService;
use crate::contracts::session::SessionStore;
use crate::contracts::transform::Transform;
use crate::domain::config::{AppConfig, SessionStoreKind};
use crate::domain::error::Error;
use crate::facades::clock::SystemClock;
use crate::facades::config::FileConfig;
use crate::facades::confinement::LandlockConfinement;
use crate::facades::demo::{demo_catalog, DemoProvider, DemoTransform, SnapshotPolicy};
use crate::facades::diagnostics::StderrDiagnostics;
use crate::facades::fs::RealFs;
use crate::facades::network::RealNetwork;
use crate::facades::process::RealProcess;
use crate::facades::session_file::FileSessionStore;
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
    let config = FileConfig::new(config_path).load()?;
    bootstrap_with_config(&config)
}

/// Build one module's guard, reporting a construction failure instead of returning it.
///
/// The failure is not silent and it is not fatal: the operator reads it, `runtime.status` names
/// the module, and the null object answers every call as `capability_missing`.
fn build_guard<C: ?Sized + Send + Sync + 'static>(
    module: &'static str,
    built: Result<Arc<C>, Error>,
    null: Arc<C>,
    diagnostics: &Arc<dyn Diagnostics>,
    status: &Arc<ModuleStatus>,
) -> Arc<Guarded<C>> {
    status.declare(module);
    match built {
        Ok(live) => Arc::new(Guarded::new(
            module,
            live,
            null,
            Arc::clone(diagnostics),
            Arc::clone(status),
        )),
        Err(error) => {
            diagnostics.report(
                Diagnostic::error(
                    module,
                    "module failed to construct; its null object is serving instead",
                )
                .with_detail(json!({ "error": error })),
            );
            status.retire(module);
            Arc::new(Guarded::new(
                module,
                Arc::clone(&null),
                null,
                Arc::clone(diagnostics),
                Arc::clone(status),
            ))
        }
    }
}

/// Declare one module: register its null object first (D17 clause 2), build the real one, guard
/// whatever was built, register the guarded instance, and hand it back for the components.
macro_rules! module {
    ($wiring:ident, $module:literal, $adapter:ident, $contract:ty, $null:ident, $built:expr) => {{
        let null: Arc<$contract> = Arc::new($null::default());
        // The registry default: never absent, never a presence check at a call site.
        app::register(Arc::clone(&null));
        let guard = build_guard($module, $built, null, &$wiring.diagnostics, &$wiring.status);
        let live: Arc<$contract> = Arc::new($adapter::from_guard(guard));
        app::register(Arc::clone(&live));
        live
    }};
}

/// The two reporting collaborators every module step needs, in one place.
struct Wiring {
    diagnostics: Arc<dyn Diagnostics>,
    status: Arc<ModuleStatus>,
}

/// The real wiring point: every collaborator is constructed once, here (JigsawFlow §0).
///
/// Construction is side-effect free (see the module docs): each `built` expression below resolves
/// what it needs in memory, and the side-effecting preparation happens on the component's first
/// access.
pub fn bootstrap_with_config(config: &AppConfig) -> Result<(), Error> {
    let diagnostics: Arc<dyn Diagnostics> = Arc::new(StderrDiagnostics);
    app::register(Arc::clone(&diagnostics));
    let status = Arc::new(ModuleStatus::new());
    app::register(Arc::clone(&status));
    let wiring = Wiring {
        diagnostics,
        status: Arc::clone(&status),
    };

    // --- the modules -------------------------------------------------------
    //
    // Each `module!` call has the same three steps: null object registered first, the real
    // implementation constructed (or its failure reported), and the guarded instance
    // registered. A `built` expression returning `Err` is not a startup failure.

    let clock = module!(
        wiring,
        "clock",
        GuardedClock,
        dyn Clock,
        NullClock,
        Ok(Arc::new(SystemClock) as Arc<dyn Clock>)
    );

    // R26: memory is the default store; `session_store = "file"` swaps in the append-only
    // NDJSON log under the XDG state dir. Construction only resolves the path: the directory is
    // verified and created `0700` on the first append (lazy init), before a single record is
    // written (R21), so boot performs no file-system work here.
    let session_store = module!(
        wiring,
        "session_store",
        GuardedSessionStore,
        dyn SessionStore,
        NullSessionStore,
        match config.session_store {
            SessionStoreKind::Memory =>
                Ok(Arc::new(MemorySession::default()) as Arc<dyn SessionStore>),
            SessionStoreKind::File => FileSessionStore::from_state_dir()
                .map(|store| Arc::new(store) as Arc<dyn SessionStore>),
        }
    );

    // R15: the fs facade is the only place the file system is touched; the tools execute through
    // the contract, and the loop canonicalises and authorises every resource before them. The
    // facade is configured only: its run-scoped temp root is created on its first call.
    let temp_root = RealFs::default_temp_root();
    let fs = module!(
        wiring,
        "fs",
        GuardedFs,
        dyn Fs,
        NullFs,
        Ok(Arc::new(RealFs::new(temp_root.clone())) as Arc<dyn Fs>)
    );

    // R16: the process supervisor is the only place a child is spawned; the process-backed tools
    // build argv from validated arguments and execute through this contract.
    let process = module!(
        wiring,
        "process",
        GuardedProcess,
        dyn Process,
        NullProcess,
        Ok(Arc::new(RealProcess::new()) as Arc<dyn Process>)
    );

    // R18: the network facade is the only place an outbound connection is opened. The shipped
    // default is https only, public addresses only, no proxies — the run's snapshot then decides
    // whether `http.get` may be used at all and which hosts it may reach.
    let network = module!(
        wiring,
        "network",
        GuardedNetwork,
        dyn Network,
        NullNetwork,
        Ok(Arc::new(RealNetwork::new()) as Arc<dyn Network>)
    );

    // R15: the kernel boundary capability. It is constructed unconfined and applied by the daemon
    // start before the async runtime exists (the facade documents why the application point is the
    // daemon's own thread); the runtime only ever *reports* what the kernel enforces.
    let confinement = module!(
        wiring,
        "confinement",
        GuardedConfinement,
        dyn Confinement,
        NullConfinement,
        Ok(Arc::new(LandlockConfinement::new()) as Arc<dyn Confinement>)
    );

    // R6/D10: one provider seam for the whole process. The run loop streams from it, and every
    // configured expert issues its single request through the same map — the map routes by the
    // request's typed selection, so no second locator or global model exists (R8).
    let provider = module!(
        wiring,
        "provider",
        GuardedProvider,
        dyn Provider,
        NullProvider,
        build_provider(config)
    );

    // R13/R14: the two pure in-process decisions the loop makes per call.
    let policy = module!(
        wiring,
        "policy",
        GuardedPolicy,
        dyn Policy,
        NullPolicy,
        Ok(Arc::new(SnapshotPolicy) as Arc<dyn Policy>)
    );
    let transform = module!(
        wiring,
        "transform",
        GuardedTransform,
        dyn Transform,
        NullTransform,
        Ok(Arc::new(DemoTransform) as Arc<dyn Transform>)
    );

    // R20: the approval bridge is one instance behind two contract faces (the loop's question,
    // the runtime's response routing). Each face gets its own guard: a panic in one is contained
    // to it, and the status report names both.
    let bridge = Arc::new(ApprovalBridge::new());
    let approval = module!(
        wiring,
        "approval",
        GuardedApprovalSource,
        dyn ApprovalSource,
        NullApprovalSource,
        Ok(Arc::clone(&bridge) as Arc<dyn ApprovalSource>)
    );
    let approvals = module!(
        wiring,
        "approval_registry",
        GuardedApprovalRegistry,
        dyn ApprovalRegistry,
        NullApprovalRegistry,
        Ok(bridge as Arc<dyn ApprovalRegistry>)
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
        Arc::clone(&fs),
    );
    let run_service = module!(
        wiring,
        "run_service",
        GuardedRunService,
        dyn RunService,
        NullRunService,
        Ok(Arc::new(run_loop) as Arc<dyn RunService>)
    );

    // --- the published tool catalogue -------------------------------------

    // The demo stand-ins stay registered (the black-box suite asserts them) beside the real
    // narrow `fs.*` family and the process-backed pair (R12).
    let mut tools = demo_catalog();
    for tool in fs_tools(Arc::clone(&fs), temp_root) {
        tools = tools.with(tool);
    }
    for tool in process_tools(Arc::clone(&process)) {
        tools = tools.with(tool);
    }
    for tool in http_tools(Arc::clone(&network)) {
        tools = tools.with(tool);
    }
    // D10/R31: every configured `[[expert]]` profile becomes one `expert.<name>` tool in the
    // published catalogue. The host authored its charter, model and caps; the tool itself has no
    // authority beyond the single provider request.
    for tool in expert_tools(&config.experts, Arc::clone(&provider)) {
        tools = tools.with(tool);
    }

    let runtime = Runtime::new(
        Arc::clone(&run_service),
        Arc::clone(&approvals),
        tools,
        crate::facades::random::hex(8),
        Arc::clone(&confinement),
        Arc::clone(&session_store),
        Arc::clone(&status),
    );
    app::register(runtime);

    // The construction record, for the daemon's start to log. `runtime.status` reports the live
    // roster (`ModuleStatus`), which also reflects later retirements.
    app::register(BootReport {
        modules: status.modules(),
    });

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
        key, model,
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
        assert!(app::get::<Arc<dyn RunService>>().is_ok());
        assert!(app::get::<Arc<dyn ApprovalSource>>().is_ok());
        assert!(app::get::<Arc<dyn ApprovalRegistry>>().is_ok());
        assert!(app::get::<Runtime>().is_ok());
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
    fn a_module_that_cannot_construct_leaves_its_null_object_serving() {
        use crate::components::containment::ModuleStatus;
        use crate::facades::diagnostics::NullDiagnostics;

        let status = Arc::new(ModuleStatus::new());
        let diagnostics: Arc<dyn Diagnostics> = Arc::new(NullDiagnostics);
        let guard = build_guard::<dyn Fs>(
            "fs",
            Err(Error::internal("fixture: the facade refused its root")),
            Arc::new(NullFs::default()) as Arc<dyn Fs>,
            &diagnostics,
            &status,
        );
        // The daemon is still serving: the module answers, as its null object.
        assert!(guard.is_retired());
        assert!(!status.is_healthy("fs"));
        let call = guard.call(|_live| Ok(()));
        assert!(call.is_ok(), "the null object still fills the contract");
    }

    #[test]
    fn tools_list_publishes_an_experts_charter_and_not_for_clause() {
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
        let tools = expert_tools(&[profile], provider)
            .into_iter()
            .fold(crate::domain::tool::ToolCatalog::new(), |catalog, tool| {
                catalog.with(tool)
            });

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
