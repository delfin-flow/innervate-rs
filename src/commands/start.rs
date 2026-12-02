//! The `start` command: run the runtime in the foreground (the daemon, R2/R4).
//!
//! The daemon is prepared **before** the async runtime exists ([`prepare`]) because the kernel
//! boundary has to be applied while the process still has a single thread (R15/D12). That same
//! preparation loads config and the policy profile once, so nothing is re-read after `restrict_self`
//! — a config file outside the confined roots would otherwise fail the start it configures.
//! [`serve`] then binds the control socket (single-instance guard) and serves until `stop` or a
//! signal. This is the only command that touches the runtime directory, lock and socket.

use std::path::PathBuf;
use std::sync::Arc;

use crate::commands::error::{human_message, CliError};
use crate::components::runtime::Runtime;
use crate::contracts::config::Config;
use crate::contracts::confinement::Confinement;
use crate::contracts::diagnostics::{Diagnostic, Diagnostics};
use crate::domain::config::AppConfig;
use crate::domain::confinement::{effective_mode, ConfinementMode, ConfinementRules};
use crate::domain::policy::PolicySnapshot;
use crate::facades::config::{credential_missing, load_policy, FileConfig, PROVIDER_KEY_ENV};
use crate::facades::fs::RealFs;
use crate::facades::socket::{
    acquire_lock, bind_control_socket, control_socket_path, runtime_dir, verify_or_create_dir,
    BindOutcome,
};
use crate::registry::app;

/// The daemon's resolved startup data: loaded and confined on the single startup thread, then
/// served unchanged. Handing it forward is what keeps the config from being read twice, and the
/// second read is exactly the one a confinement would deny.
pub struct DaemonSetup {
    config: AppConfig,
    policy: PolicySnapshot,
}

/// Load the daemon's config and policy, then apply the kernel boundary (R15/D12).
///
/// `landlock_restrict_self()` confines the calling thread and every thread or child created after
/// it; the daemon becomes multi-threaded when `main` builds the tokio runtime, so this must run
/// before that. Confinement is off by default: only a configured `landlock` mode or a policy that
/// requires it does any work here.
///
/// Fails closed (R20): a policy that requires confinement and a kernel that cannot enforce it is
/// an error here, before the socket is bound and before any run is served.
pub fn prepare(config_path: Option<PathBuf>) -> Result<DaemonSetup, CliError> {
    // 1. Load config (R21: credentials never come from the file).
    let config = FileConfig::new(config_path)
        .load()
        .map_err(|e| CliError::config(human_message(&e)))?;
    if credential_missing(&config) {
        return Err(CliError::config(format!(
            "a provider model is configured but {PROVIDER_KEY_ENV} is not set in the \
             environment; the note-03 runtime only ships the credential-free demo provider"
        )));
    }

    // 2. Load the host-owned policy snapshot (R13).
    let policy = load_policy(config.policy_profile_path.as_deref())
        .map_err(|e| CliError::config(human_message(&e)))?;

    apply_confinement(&config, &policy)?;
    Ok(DaemonSetup { config, policy })
}

/// Report, through the diagnostics contract, every module boot could not construct.
fn log_boot_report() {
    let Ok(report) = app::get::<crate::boot::BootReport>() else {
        return;
    };
    let diagnostics = app::get::<Arc<dyn Diagnostics>>().ok();
    for module in report.unavailable() {
        let message = "module is unavailable at boot; its null object is serving";
        match &diagnostics {
            Some(sink) => sink.report(Diagnostic::warn(module.name, message)),
            None => eprintln!("innervate: warn: {}: {message}", module.name),
        }
    }
}

/// Apply the kernel boundary named by the config and demanded by the policy.
fn apply_confinement(config: &AppConfig, policy: &PolicySnapshot) -> Result<(), CliError> {
    let mode = effective_mode(config.confinement, policy.require_confinement);
    if mode == ConfinementMode::Off {
        return Ok(());
    }

    // The backend can only grant paths that exist: the runtime directory (socket + lock) is
    // created here, the run-scoped temp root already exists (boot constructs the fs facade before
    // this point), and the policy roots are required by `ConfinementRules`.
    let dir = runtime_dir().map_err(|e| CliError::internal(human_message(&e)))?;
    verify_or_create_dir(&dir).map_err(|e| CliError::internal(human_message(&e)))?;
    let rules = ConfinementRules::from_policy(
        policy,
        &dir,
        &RealFs::default_temp_root(),
        policy.require_confinement,
    )
    .map_err(|e| CliError::internal(human_message(&e)))?;

    let confinement = app::get::<Arc<dyn Confinement>>()
        .map_err(|e| CliError::internal(format!("confinement not registered: {e}")))?;
    let status = confinement
        .apply(&rules)
        .map_err(|e| CliError::internal(human_message(&e)))?;
    if let Some(detail) = &status.detail {
        // Never a silent downgrade: the same state is also visible in `runtime.status`.
        eprintln!("innervate: confinement: {detail}");
    }
    Ok(())
}

/// Serve the daemon until `stop` or a signal.
pub async fn serve(setup: DaemonSetup) -> Result<(), CliError> {
    let DaemonSetup { config, policy } = setup;

    // 0. D17: say what boot could not construct. The daemon serves regardless — the module is
    //    its null object and `runtime.status` keeps naming it — but the operator learns it here
    //    rather than from a failing call later.
    log_boot_report();

    // 1. Resolve the runtime (constructed once in boot).
    let runtime = app::get::<Runtime>()
        .map_err(|e| CliError::internal(format!("runtime not registered: {e}")))?;

    // 2. Prepare the runtime directory (0700, owned, not a symlink) and resolve the socket path
    //    (R3). Both are idempotent: `prepare` may already have created the directory so the
    //    confinement ruleset could grant it.
    let dir = runtime_dir().map_err(|e| CliError::internal(human_message(&e)))?;
    verify_or_create_dir(&dir).map_err(|e| CliError::internal(human_message(&e)))?;
    let socket_path =
        control_socket_path(&dir).map_err(|e| CliError::internal(human_message(&e)))?;

    // 3. Bind the control socket first (the single-instance guard, R4): a live listener → error;
    //    a stale socket → verified-then-reclaimed; clean exit unlinks it.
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

    // 4. Hold the advisory lock for the daemon's lifetime (R3: flock on a lock file, never a PID
    //    file). The returned file is dropped when the daemon exits, releasing the lock.
    let _lock = match acquire_lock(&dir) {
        Ok(lock) => lock,
        Err(e) => {
            // Roll the bound socket back on a lock failure so no stale socket is left.
            let _ = std::fs::remove_file(&socket_path);
            return Err(CliError::internal(human_message(&e)));
        }
    };

    // 5. Serve until `stop` or a signal; `serve` unlinks the socket on exit.
    runtime
        .serve(listener, policy, config.limits, socket_path)
        .await
        .map_err(|e| CliError::internal(human_message(&e)))
}
