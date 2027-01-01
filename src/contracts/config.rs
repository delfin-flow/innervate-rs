//! Config contract (R21): the resolved host configuration and its policy profile.
//!
//! The file loader is the pre-boot composition seam (`main` reads the host's config once); this
//! capability is what the booted host exposes to its commands and components: the resolved
//! configuration plus the host-owned policy profile loaded from it.

use std::path::PathBuf;

use crate::domain::config::{AppConfig, ConfigOverrides};
use crate::domain::error::Error;
use crate::domain::error::ErrorCode;
use crate::domain::policy::PolicySnapshot;

/// The resolved host configuration capability.
pub trait Config: Send + Sync {
    /// The configuration the daemon was booted with.
    fn app(&self) -> Result<AppConfig, Error>;

    /// The host-owned policy snapshot (`None` = the permissive default). Loading it is a host
    /// operation: the profile path comes from the resolved configuration, never from the model.
    fn policy(&self, profile: Option<&str>) -> Result<PolicySnapshot, Error>;

    /// The default config file path for this invocation (XDG resolution).
    fn resolve_path(&self) -> Result<PathBuf, Error>;

    /// Load one candidate config file with CLI overrides (for `config validate`).
    fn load_candidate(
        &self,
        path: &std::path::Path,
        overrides: ConfigOverrides,
        mcp_servers: Vec<McpServerConfig>,
    ) -> Result<AppConfig, Error>;
}

/// One `[[mcp_server]]` table (D28): a directly spawned MCP stdio server whose advertised tools
/// become `mcp.<name>.<tool>` tools. Kept in the config facade, never in `domain/`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpServerConfig {
    pub name: String,
    pub command: String,
    pub args: Vec<String>,
}

impl McpServerConfig {
    /// Validate one table: the name is the catalogue prefix and must be `[a-z0-9-]+`; the
    /// command is a non-empty argv[0] with no NUL; args are strings with no NUL.
    pub fn validate(&self) -> Result<(), Error> {
        let fail = |field: &str, reason: &str| {
            Error::with_detail(
                ErrorCode::Internal,
                serde_json::json!({
                    "kind": "config",
                    "mcp_server": self.name,
                    "field": field,
                    "reason": reason,
                    "message": format!(
                        "invalid mcp_server `{}`: {field} {reason}",
                        self.name
                    ),
                }),
            )
        };
        if self.name.is_empty()
            || !self
                .name
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        {
            return Err(fail("name", "must match [a-z0-9-]+"));
        }
        if self.command.trim().is_empty() {
            return Err(fail("command", "must not be empty"));
        }
        if self.command.contains('\0') {
            return Err(fail("command", "must not contain a NUL byte"));
        }
        if self.args.iter().any(|arg| arg.contains('\0')) {
            return Err(fail("args", "must not contain a NUL byte"));
        }
        Ok(())
    }
}
