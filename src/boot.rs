//! The single wiring point (JigsawFlow §0): constructs and registers capabilities.
//!
//! This is the only place that constructs and registers. Note 03 registers the run loop
//! (over the deterministic demo provider + tools — the note-03 stand-in for the `genai`
//! adapter and the concrete tool set), the approval bridge (both halves), and the socket
//! runtime. Note 04 replaces the demo provider/tools with the real facades.

use std::path::PathBuf;
use std::sync::Arc;

use crate::components::approval_bridge::ApprovalBridge;
use crate::components::provider_map::ProviderMap;
use crate::components::run_loop::RunLoop;
use crate::components::runtime::Runtime;
use crate::components::session::MemorySession;
use crate::components::tools::fs::fs_tools;
use crate::components::tools::http::http_tools;
use crate::components::tools::process_tools;
use crate::contracts::approval::{ApprovalRegistry, ApprovalSource};
use crate::contracts::clock::Clock;
use crate::contracts::config::Config;
use crate::contracts::confinement::Confinement;
use crate::contracts::fs::Fs;
use crate::contracts::network::Network;
use crate::contracts::process::Process;
use crate::contracts::provider::Provider;
use crate::contracts::run_service::RunService;
use crate::contracts::session::SessionStore;
use crate::domain::config::{AppConfig, SessionStoreKind};
use crate::domain::error::Error;
use crate::facades::clock::SystemClock;
use crate::facades::config::FileConfig;
use crate::facades::confinement::LandlockConfinement;
use crate::facades::demo::{demo_catalog, DemoProvider, DemoTransform, SnapshotPolicy};
use crate::facades::fs::RealFs;
use crate::facades::network::RealNetwork;
use crate::facades::process::RealProcess;
use crate::facades::session_file::FileSessionStore;
use crate::registry::app;

/// Register the foundation capabilities with the shipped defaults (the demo provider).
///
/// `main` uses [`bootstrap_with_config_path`] so a daemon honours the host's provider
/// selection; this entry point stays configuration-free so a library embedder and the test
/// suites never depend on a file in the user's home.
pub fn bootstrap() -> Result<(), Error> {
    bootstrap_with_config(&AppConfig::default())
}

/// Bootstrap with the host's config resolved from the same path `start` uses (`--config`,
/// else the XDG default). The file is read here for the provider selection and again by
/// `start::prepare` for the rest; both reads happen before confinement is applied.
pub fn bootstrap_with_config_path(config_path: Option<PathBuf>) -> Result<(), Error> {
    let config = FileConfig::new(config_path).load()?;
    bootstrap_with_config(&config)
}

/// The real wiring point: every collaborator is constructed once, here (JigsawFlow §0).
fn bootstrap_with_config(config: &AppConfig) -> Result<(), Error> {
    let clock = Arc::new(SystemClock) as Arc<dyn Clock>;
    // R26: memory is the default store; `session_store = "file"` swaps in the append-only
    // NDJSON log under the XDG state dir. The file store verifies its directory is private
    // (`0700`, owned by us) here, before the daemon binds a socket (R21).
    let session_store: Arc<dyn SessionStore> = match config.session_store {
        SessionStoreKind::Memory => Arc::new(MemorySession::default()),
        SessionStoreKind::File => {
            let store = FileSessionStore::from_state_dir()?;
            store.prepare()?;
            Arc::new(store)
        }
    };
    let bridge = Arc::new(ApprovalBridge::new());

    // R15: the fs facade is the only place the file system is touched; the tools execute through
    // the contract, and the loop canonicalises and authorises every resource before them.
    let fs_impl = RealFs::new(RealFs::default_temp_root())?;
    let temp_root = fs_impl.temp_root().to_path_buf();
    let fs: Arc<dyn Fs> = Arc::new(fs_impl);

    // R16: the process supervisor is the only place a child is spawned; the process-backed tools
    // build argv from validated arguments and execute through this contract.
    let process: Arc<dyn Process> = Arc::new(RealProcess::new());

    // R18: the network facade is the only place an outbound connection is opened. The shipped
    // default is https only, public addresses only, no proxies — the run's snapshot then decides
    // whether `http.get` may be used at all and which hosts it may reach.
    let network: Arc<dyn Network> = Arc::new(RealNetwork::new());

    // R15: the kernel boundary capability. It is constructed unconfined and applied by the daemon
    // start before the async runtime exists (the facade documents why the application point is the
    // daemon's own thread); the runtime only ever *reports* what the kernel enforces.
    let confinement: Arc<dyn Confinement> = Arc::new(LandlockConfinement::new());

    let run_service: Arc<dyn RunService> = Arc::new(RunLoop::new(
        build_provider(config)?,
        Arc::new(SnapshotPolicy),
        Arc::new(DemoTransform),
        bridge.clone() as Arc<dyn ApprovalSource>,
        clock.clone(),
        session_store.clone(),
        fs.clone(),
    ));

    // The published catalogue: the demo stand-ins stay registered (the black-box suite asserts
    // them) beside the real narrow `fs.*` family and the process-backed pair (R12).
    let mut tools = demo_catalog();
    for tool in fs_tools(fs.clone(), temp_root) {
        tools = tools.with(tool);
    }
    for tool in process_tools(process.clone()) {
        tools = tools.with(tool);
    }
    for tool in http_tools(network.clone()) {
        tools = tools.with(tool);
    }

    let runtime = Runtime::new(
        run_service.clone(),
        bridge.clone() as Arc<dyn ApprovalRegistry>,
        tools,
        crate::facades::random::hex(8),
        confinement.clone(),
        session_store.clone(),
    );

    app::register(clock.clone());
    app::register(session_store);
    app::register(fs);
    app::register(process);
    app::register(network);
    app::register(confinement);
    app::register(bridge.clone() as Arc<dyn ApprovalSource>);
    app::register(bridge as Arc<dyn ApprovalRegistry>);
    app::register(run_service);
    app::register(runtime);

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
    Ok(Arc::new(ProviderMap::new(
        Arc::new(DemoProvider) as Arc<dyn Provider>
    )))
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
        // `start::prepare` already refuses a configured real model without its credential;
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
    }
}
