//! Config contract (R21): the loading seam for the configuration schema.

use crate::domain::config::AppConfig;
use crate::domain::error::Error;

/// Loads the resolved application configuration.
///
/// The facade reading env + file (`$XDG_CONFIG_HOME/innervate/config.toml`) is note 03;
/// this fixes the seam. Credentials never come from this path (R21).
pub trait Config: Send + Sync {
    fn load(&self) -> Result<AppConfig, Error>;
}
