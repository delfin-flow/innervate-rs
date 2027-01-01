//! The `mcp serve` command (R19/D28): publish the registered tool catalogue over stdio MCP.
//!
//! No daemon, no socket and no run loop is started: the command resolves the already-booted
//! catalogue and the real contracts, narrows by policy, and lets the export component run each
//! call through validation, policy, execution and the transform.

use std::sync::Arc;

use crate::commands::error::{human_message, CliError};
use crate::commands::McpServeArgs;
use crate::components::mcp_server::{serve, ExportServer};
use crate::contracts::config::Config;
use crate::contracts::fs::Fs;
use crate::contracts::policy::Policy;
use crate::contracts::tool::ToolRegistry;
use crate::contracts::transform::Transform;
use crate::registry::app;

pub async fn serve_command(args: &McpServeArgs) -> Result<(), CliError> {
    let config_cap = app::get::<Arc<dyn Config>>()
        .map_err(|error| CliError::internal(format!("config not registered: {error}")))?;
    let config = config_cap
        .app()
        .map_err(|error| CliError::config(human_message(&error)))?;
    let profile: Option<String> = args
        .policy_profile
        .as_ref()
        .map(|path| path.to_string_lossy().into_owned())
        .or_else(|| config.policy_profile_path.clone());
    let policy = config_cap
        .policy(profile.as_deref())
        .map_err(|error| CliError::config(human_message(&error)))?;

    let tool_registry = app::get::<Arc<dyn ToolRegistry>>()
        .map_err(|error| CliError::internal(format!("tool registry not registered: {error}")))?;
    let fs = app::get::<Arc<dyn Fs>>()
        .map(|holder| (*holder).clone())
        .map_err(|error| CliError::internal(format!("fs not registered: {error}")))?;
    let policy_engine = app::get::<Arc<dyn Policy>>()
        .map(|holder| (*holder).clone())
        .map_err(|error| CliError::internal(format!("policy not registered: {error}")))?;
    let transform = app::get::<Arc<dyn Transform>>()
        .map(|holder| (*holder).clone())
        .map_err(|error| CliError::internal(format!("transform not registered: {error}")))?;

    let server = ExportServer::new(
        tool_registry.catalogue(),
        policy,
        &config.limits,
        fs,
        policy_engine,
        transform,
    );
    serve(server).await.map_err(CliError::internal)
}
