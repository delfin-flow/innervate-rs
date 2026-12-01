//! The single wiring point (JigsawFlow §0): constructs and registers capabilities.
//!
//! This is the only place that constructs and registers. Note 03/04 register the
//! provider, tools, policy, transform, approval source and the `RunService` once their
//! implementations exist; an embedder may also register its own capabilities here.

use std::sync::Arc;

use crate::components::session::MemorySession;
use crate::contracts::clock::Clock;
use crate::contracts::session::Session;
use crate::domain::error::Error;
use crate::facades::clock::SystemClock;
use crate::registry::app;

/// Register the foundation capabilities available in this milestone.
pub fn bootstrap() -> Result<(), Error> {
    app::register(Arc::new(SystemClock) as Arc<dyn Clock>);
    app::register(Arc::new(MemorySession::default()) as Arc<dyn Session>);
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
    }
}
