//! OS facades (JigsawFlow §6): the only place the outside world is touched.
//!
//! Note 04 adds the provider (`genai`), filesystem, process-supervisor and network
//! facades. This milestone ships only the clock — the one OS seam the run loop needs.

pub mod clock;
