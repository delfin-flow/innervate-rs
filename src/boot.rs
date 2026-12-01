//! The single wiring point (JigsawFlow §0): constructs and registers capabilities.
//!
//! This is the only place that constructs and registers. Note 03 registers the run loop
//! (over the deterministic demo provider + tools — the note-03 stand-in for the `genai`
//! adapter and the concrete tool set), the approval bridge (both halves), and the socket
//! runtime. Note 04 replaces the demo provider/tools with the real facades.

use std::sync::Arc;

use crate::components::approval_bridge::ApprovalBridge;
use crate::components::run_loop::RunLoop;
use crate::components::runtime::Runtime;
use crate::components::session::MemorySession;
use crate::components::tools::fs::fs_tools;
use crate::components::tools::http::http_tools;
use crate::components::tools::process_tools;
use crate::contracts::approval::{ApprovalRegistry, ApprovalSource};
use crate::contracts::clock::Clock;
use crate::contracts::confinement::Confinement;
use crate::contracts::fs::Fs;
use crate::contracts::network::Network;
use crate::contracts::process::Process;
use crate::contracts::run_service::RunService;
use crate::contracts::session::Session;
use crate::domain::error::Error;
use crate::facades::clock::SystemClock;
use crate::facades::confinement::LandlockConfinement;
use crate::facades::demo::{demo_catalog, DemoProvider, DemoTransform, SnapshotPolicy};
use crate::facades::fs::RealFs;
use crate::facades::network::RealNetwork;
use crate::facades::process::RealProcess;
use crate::registry::app;

/// Register the foundation capabilities available in this milestone.
pub fn bootstrap() -> Result<(), Error> {
    let clock = Arc::new(SystemClock) as Arc<dyn Clock>;
    let session = Arc::new(MemorySession::default()) as Arc<dyn Session>;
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
        Arc::new(DemoProvider),
        Arc::new(SnapshotPolicy),
        Arc::new(DemoTransform),
        bridge.clone() as Arc<dyn ApprovalSource>,
        clock.clone(),
        session.clone(),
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
    );

    app::register(clock.clone());
    app::register(session.clone());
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bootstrap_registers_the_foundation_contracts() {
        bootstrap().expect("bootstrap succeeds");
        assert!(app::get::<Arc<dyn Clock>>().is_ok());
        assert!(app::get::<Arc<dyn Session>>().is_ok());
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
