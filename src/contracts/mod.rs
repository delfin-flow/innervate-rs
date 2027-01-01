//! Pure capability contracts (JigsawFlow §4). No implementations live here — only trait
//! definitions and their neutral vocabulary. The facades (note 03/04) implement these.

pub mod approval;
pub mod clock;
pub mod config;
pub mod confinement;
pub mod context;
#[cfg(feature = "cli")]
pub mod control;
pub mod conversation;
#[cfg(feature = "cli")]
pub mod daemon;
pub mod diagnostics;
pub mod fs;
pub mod network;
pub mod policy;
pub mod process;
pub mod provider;
pub mod run_service;
pub mod session;
pub mod tool;
pub mod transform;
#[cfg(feature = "cli")]
pub mod transport;
