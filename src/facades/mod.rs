//! OS facades (JigsawFlow §6): the only place the outside world is touched.
//!
//! Note 03 adds the socket transport, the config/policy loader, and the deterministic demo
//! provider + tool catalogue (the note-03 stand-in for the real `genai` adapter and the
//! concrete tool set, which land in note 04). The clock and the process supervisor remain the
//! loop's other OS seams.

pub mod clock;
pub mod config;
pub mod confinement;
pub mod conversation_file;
pub mod demo;
pub mod diagnostics;
pub mod fs;
pub mod network;
pub mod process;
#[cfg(feature = "provider-genai")]
pub mod provider_genai;
pub mod random;
pub mod session_file;
#[cfg(feature = "cli")]
pub mod socket;
