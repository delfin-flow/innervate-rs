//! The CLI surface (R1): one module per subcommand, thin handlers.
//!
//! Note 03 fills the full surface (`--start` runtime, the client command, the socket).
//! This milestone ships only the dispatch stub.

pub mod dispatch;
