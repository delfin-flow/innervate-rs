//! The `start` command: run the runtime in the foreground (the daemon, R2/R4).
//!
//! It loads config and the policy profile, then binds the control socket (single-instance
//! guard) and serves until `stop` or a signal. This is the only command that touches the
//! runtime directory, lock and socket.

use std::path::PathBuf;

use crate::commands::error::{human_message, CliError};
use crate::components::runtime::Runtime;
use crate::contracts::config::Config;
use crate::facades::config::{credential_missing, load_policy, FileConfig, PROVIDER_KEY_ENV};
use crate::facades::socket::{
    acquire_lock, bind_control_socket, control_socket_path, runtime_dir, verify_or_create_dir,
    BindOutcome,
};
use crate::registry::app;

pub async fn start(config_path: Option<PathBuf>) -> Result<(), CliError> {
    // 1. Load config (R21: credentials never come from the file).
    let loader = FileConfig::new(config_path);
    let app_config = loader
        .load()
        .map_err(|e| CliError::config(human_message(&e)))?;
    if credential_missing(&app_config) {
        return Err(CliError::config(format!(
            "a provider model is configured but {PROVIDER_KEY_ENV} is not set in the \
             environment; the note-03 runtime only ships the credential-free demo provider"
        )));
    }

    // 2. Load the host-owned policy snapshot (R13).
    let policy = load_policy(app_config.policy_profile_path.as_deref())
        .map_err(|e| CliError::config(human_message(&e)))?;

    // 3. Resolve the runtime (constructed once in boot).
    let runtime = app::get::<Runtime>()
        .map_err(|e| CliError::internal(format!("runtime not registered: {e}")))?;

    // 4. Prepare the runtime directory (0700, owned, not a symlink) and resolve the socket
    //    path (R3).
    let dir = runtime_dir().map_err(|e| CliError::internal(human_message(&e)))?;
    verify_or_create_dir(&dir).map_err(|e| CliError::internal(human_message(&e)))?;
    let socket_path =
        control_socket_path(&dir).map_err(|e| CliError::internal(human_message(&e)))?;

    // 5. Bind the control socket first (the single-instance guard, R4): a live listener
    //    → error; a stale socket → verified-then-reclaimed; clean exit unlinks it.
    let listener = match bind_control_socket(&socket_path)
        .await
        .map_err(|e| CliError::internal(human_message(&e)))?
    {
        BindOutcome::Bound(listener) | BindOutcome::Reclaimed(listener) => listener,
        BindOutcome::InUse => {
            return Err(CliError::internal(
                "another instance is already running (the control socket is live)",
            ));
        }
        BindOutcome::Refused(reason) => return Err(CliError::internal(reason)),
    };

    // 6. Hold the advisory lock for the daemon's lifetime (R3: flock on a lock file, never a
    //    PID file). The returned file is dropped when the daemon exits, releasing the lock.
    let _lock = match acquire_lock(&dir) {
        Ok(lock) => lock,
        Err(e) => {
            // Roll the bound socket back on a lock failure so no stale socket is left.
            let _ = std::fs::remove_file(&socket_path);
            return Err(CliError::internal(human_message(&e)));
        }
    };

    // 7. Serve until `stop` or a signal; `serve` unlinks the socket on exit.
    runtime
        .serve(listener, policy, app_config.limits, socket_path)
        .await
        .map_err(|e| CliError::internal(human_message(&e)))
}
