//! Business-logic components (JigsawFlow §5): the run loop, the fragment accumulator,
//! session storage, the approval bridge, the socket runtime and the client. Components
//! depend on contracts, never on concrete types. Containment/null machinery lives in `boot/`.

pub mod approval_bridge;
pub mod conversation;
#[cfg(feature = "mcp")]
pub mod mcp;
#[cfg(all(feature = "mcp", feature = "cli"))]
pub mod mcp_server;
pub mod provider_map;
pub mod run_loop;
#[cfg(feature = "cli")]
pub mod runtime;
pub mod session;
pub mod tool_registry;
pub mod tools;

#[cfg(all(test, feature = "test-support"))]
mod tests;
