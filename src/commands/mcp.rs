//! The `mcp serve` command (R19/D28): publish the registered tool catalogue over stdio MCP.
//!
//! No daemon, no socket and no run loop is started: the command resolves the already-booted
//! catalogue and the real contracts, narrows by policy, and lets the export component run each
//! call through validation, policy, execution and the transform.

use std::sync::Arc;

use crate::commands::error::{human_message, CliError};
use crate::commands::McpServeArgs;
use crate::components::mcp_server::{serve, ExportServer};
use crate::components::runtime::Runtime;
use crate::contracts::fs::Fs;
use crate::contracts::policy::Policy;
use crate::contracts::transform::Transform;
use crate::domain::config::AppConfig;
use crate::facades::config::load_policy;
use crate::registry::app;

pub async fn serve_command(config: &AppConfig, args: &McpServeArgs) -> Result<(), CliError> {
    let profile: Option<String> = args
        .policy_profile
        .as_ref()
        .map(|path| path.to_string_lossy().into_owned())
        .or_else(|| config.policy_profile_path.clone());
    let policy =
        load_policy(profile.as_deref()).map_err(|error| CliError::config(human_message(&error)))?;

    let runtime = app::get::<Runtime>()
        .map_err(|error| CliError::internal(format!("runtime not registered: {error}")))?;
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
        runtime.tools().clone(),
        policy,
        &config.limits,
        fs,
        policy_engine,
        transform,
    );
    serve(server).await.map_err(CliError::internal)
}
