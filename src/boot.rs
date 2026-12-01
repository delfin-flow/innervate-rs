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
use crate::contracts::approval::{ApprovalRegistry, ApprovalSource};
use crate::contracts::clock::Clock;
use crate::contracts::run_service::RunService;
use crate::contracts::session::Session;
use crate::domain::error::Error;
use crate::facades::clock::SystemClock;
use crate::facades::demo::{demo_catalog, DemoProvider, DemoTransform, SnapshotPolicy};
use crate::registry::app;

/// Register the foundation capabilities available in this milestone.
pub fn bootstrap() -> Result<(), Error> {
    let clock = Arc::new(SystemClock) as Arc<dyn Clock>;
    let session = Arc::new(MemorySession::default()) as Arc<dyn Session>;
    let bridge = Arc::new(ApprovalBridge::new());

    let run_service: Arc<dyn RunService> = Arc::new(RunLoop::new(
        Arc::new(DemoProvider),
        Arc::new(SnapshotPolicy),
        Arc::new(DemoTransform),
        bridge.clone() as Arc<dyn ApprovalSource>,
        clock.clone(),
        session.clone(),
    ));

    let runtime = Runtime::new(
        run_service.clone(),
        bridge.clone() as Arc<dyn ApprovalRegistry>,
        demo_catalog(),
        crate::facades::random::hex(8),
    );

    app::register(clock);
    app::register(session);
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
    }
}
