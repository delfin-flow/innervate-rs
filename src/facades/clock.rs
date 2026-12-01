//! System clock facade: the only direct OS time read in the crate.

use std::time::SystemTime;

use crate::contracts::clock::Clock;

#[derive(Debug, Default, Clone, Copy)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> SystemTime {
        SystemTime::now()
    }
}
