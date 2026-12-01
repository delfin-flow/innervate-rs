//! Clock contract: time is a facade (JigsawFlow §6) for testability and determinism.

use std::time::SystemTime;

pub trait Clock: Send + Sync {
    fn now(&self) -> SystemTime;
}
