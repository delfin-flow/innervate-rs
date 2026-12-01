//! Concrete tool families (R12). One verb + one resource domain per tool, "when to use / when
//! not to use" descriptions, strict input schemas.
//!
//! Note 04 adds the narrow `fs.*` family. The demo tools live in the demo facade and stay
//! registered beside these until the real provider adapter lands.

pub mod fs;
