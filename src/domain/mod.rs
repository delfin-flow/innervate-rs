//! Pure domain model: types, rules and deterministic logic (JigsawFlow §8.1).
//!
//! Everything here is serialisable data or pure functions — no I/O, no registry access,
//! no OS touch. Note 03 serialises these types onto the wire; they are the single
//! definition and must not be re-declared elsewhere.

pub mod accumulator;
pub mod approval;
pub mod budget;
pub mod concurrency;
pub mod config;
pub mod confinement;
pub mod context;
pub mod diagnostics;
pub mod effect;
pub mod effort;
pub mod error;
pub mod event;
pub mod exit;
pub mod expert;
pub mod message;
pub mod policy;
pub mod pricing;
#[cfg(feature = "cli")]
pub mod protocol;
pub mod provider;
pub mod provider_limit;
pub mod request;
pub mod session;
pub mod session_id;
pub mod tool;
pub mod tool_validation;
pub mod usage;
