//! OS facades (JigsawFlow §6): the only place the outside world is touched.
//!
//! Note 03 adds the socket transport, the config/policy loader, and the deterministic demo
//! provider + tool catalogue (the note-03 stand-in for the real `genai` adapter and the
//! concrete tool set, which land in note 04). The clock remains the loop's other OS seam.

pub mod clock;
pub mod config;
pub mod demo;
pub mod fs;
pub mod random;
pub mod socket;
