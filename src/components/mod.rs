//! Business-logic components (JigsawFlow §5): the run loop, the fragment accumulator,
//! session storage, the approval bridge, the socket runtime and the client. Components
//! depend on contracts, never on concrete types.

pub mod accumulator;
pub mod approval_bridge;
#[cfg(feature = "cli")]
pub mod client;
pub mod containment;
pub mod conversation;
pub mod guarded;
#[cfg(feature = "mcp")]
pub mod mcp;
#[cfg(all(feature = "mcp", feature = "cli"))]
pub mod mcp_server;
pub mod module_builder;
pub mod null;
pub mod provider_map;
pub mod run_loop;
#[cfg(feature = "cli")]
pub mod runtime;
pub mod session;
pub mod tools;

#[cfg(test)]
mod tests;
