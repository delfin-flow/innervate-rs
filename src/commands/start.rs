//! The `start` command: run the runtime in the foreground (the daemon, R2/R4).
//!
//! The daemon is prepared **before** the async runtime exists ([`prepare`]) because the kernel
//! boundary has to be applied while the process still has a single thread (R15/D12). That is the
//! one explicit pre-run step in the lifecycle: it resolves the booted config capability, loads the
//! policy profile and applies confinement. [`serve`] then binds the control socket (single-instance
//! guard) through the [`Control`] capability and serves until `stop` or a signal. This is the only
//! command that touches the runtime directory, lock and socket.

use std::sync::Arc;

use crate::commands::error::{human_message, CliError};
use crate::contracts::config::Config;
use crate::contracts::confinement::Confinement;
#[cfg(feature = "cli")]
use crate::contracts::control::{BindOutcome, Control};
#[cfg(feature = "cli")]
use crate::contracts::daemon::Daemon;
use crate::contracts::diagnostics::{Diagnostic, Diagnostics};
use crate::contracts::fs::Fs;
use crate::domain::config::AppConfig;
use crate::domain::confinement::{effective_mode, ConfinementMode, ConfinementRules};
use crate::domain::policy::PolicySnapshot;
use crate::facades::config::{credential_missing, PROVIDER_KEY_ENV};
use crate::registry::app;

/// The daemon's resolved startup data: loaded and confined on the single startup thread, then
/// served unchanged. Handing it forward is what keeps the config from being read twice, and the
/// second read is exactly the one a confinement would deny.
pub struct DaemonSetup {
    config: AppConfig,
    policy: PolicySnapshot,
}

fn resolve_config() -> Result<Arc<dyn Config>, CliError> {
    app::get::<Arc<dyn Config>>()
        .map(|holder| (*holder).clone())
        .map_err(|e| CliError::internal(format!("config not registered: {e}")))
}

fn resolve_control() -> Result<Arc<dyn Control>, CliError> {
    app::get::<Arc<dyn Control>>()
        .map(|holder| (*holder).clone())
        .map_err(|e| CliError::internal(format!("control not registered: {e}")))
}

/// Resolve the booted config, load the policy profile and apply the kernel boundary (R15/D12).
///
/// This is the one **explicit pre-run step**: `landlock_restrict_self()` confines the calling
/// thread and every thread or child created after it, and the daemon becomes multi-threaded when
/// `main` builds the tokio runtime, so it must run before that. Everything else in the lifecycle is
/// lazy (JigsawFlow §5); startup ordering is the reason this step exists at all.
///
/// The config was **read once** by `main` before boot; this step resolves the same value from the
/// [`Config`] capability, so nothing is re-read after `restrict_self`.
///
/// Fails closed (R20): a policy that requires confinement and a kernel that cannot enforce it is
/// an error here, before the socket is bound and before any run is served.
pub fn prepare() -> Result<DaemonSetup, CliError> {
    let config_cap = resolve_config()?;
    let config = config_cap
        .app()
        .map_err(|e| CliError::config(human_message(&e)))?;
    config
        .validate()
        .map_err(|e| CliError::config(human_message(&e)))?;
    if credential_missing(&config) {
        return Err(CliError::config(format!(
            "a provider model is configured but {PROVIDER_KEY_ENV} is not set in the \
             environment; the note-03 runtime only ships the credential-free demo provider"
        )));
    }

    // Load the host-owned policy snapshot (R13).
    let policy = config_cap
        .policy(config.policy_profile_path.as_deref())
        .map_err(|e| CliError::config(human_message(&e)))?;

    apply_confinement(&config, &policy)?;
    Ok(DaemonSetup { config, policy })
}

/// Report, through the diagnostics contract, every module boot could not construct.
fn log_boot_report(diagnostics: &Arc<dyn Diagnostics>) -> Result<(), CliError> {
    let report = app::get::<crate::boot::BootReport>()
        .map_err(|e| CliError::internal(format!("boot report not registered: {e}")))?;
    for module in report.unavailable() {
        diagnostics.report(Diagnostic::warn(
            module.name,
            "module is unavailable at boot; its null object is serving",
        ));
    }
    Ok(())
}

/// Apply the kernel boundary named by the config and demanded by the policy.
fn apply_confinement(config: &AppConfig, policy: &PolicySnapshot) -> Result<(), CliError> {
    let mode = effective_mode(config.confinement, policy.require_confinement);
    if mode == ConfinementMode::Off {
        return Ok(());
    }

    // The backend can only grant paths that exist: the runtime directory (socket + lock) and the
    // run-scoped temp root are prepared through the registered capabilities. The temp root is
    // otherwise lazy (boot only configures the fs facade); this pre-run step is the one place
    // that must materialise it, because a rule that names a missing path is refused.
    let control = resolve_control()?;
    let dir = control
        .runtime_dir()
        .map_err(|e| CliError::internal(human_message(&e)))?;
    control
        .prepare_dir(&dir)
        .map_err(|e| CliError::internal(human_message(&e)))?;
    let fs = app::get::<Arc<dyn Fs>>()
        .map(|holder| (*holder).clone())
        .map_err(|e| CliError::internal(format!("fs not registered: {e}")))?;
    let temp_root = fs
        .prepare_temp_root()
        .map_err(|e| CliError::internal(human_message(&e)))?;
    // A ruleset that cannot be derived is a configuration problem (no boundary to confine to),
    // not an internal fault: exit 3, not 1 (R1).
    let rules = ConfinementRules::from_policy(policy, &dir, &temp_root, policy.require_confinement)
        .map_err(|e| CliError::config(human_message(&e)))?;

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
    let diagnostics = app::get::<Arc<dyn Diagnostics>>()
        .map_err(|e| CliError::internal(format!("diagnostics not registered: {e}")))?;
    log_boot_report(&diagnostics)?;

    // 1. Resolve the daemon capability (constructed once in boot, behind its guard).
    let runtime = app::get::<Arc<dyn Daemon>>()
        .map(|holder| (*holder).clone())
        .map_err(|e| CliError::internal(format!("daemon not registered: {e}")))?;
    let control = resolve_control()?;

    // 2. Prepare the runtime directory (0700, owned, not a symlink) and resolve the socket path
    //    (R3). Both are idempotent: `prepare` may already have created the directory so the
    //    confinement ruleset could grant it.
    let dir = control
        .runtime_dir()
        .map_err(|e| CliError::internal(human_message(&e)))?;
    control
        .prepare_dir(&dir)
        .map_err(|e| CliError::internal(human_message(&e)))?;
    let socket_path = control
        .control_socket_path(&dir)
        .map_err(|e| CliError::internal(human_message(&e)))?;

    // 3. Bind the control socket first (the single-instance guard, R4): a live listener → error;
    //    a stale socket → verified-then-reclaimed; clean exit unlinks it.
    let listener = match control
        .bind(&socket_path)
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
    //    file). The returned handle is dropped when the daemon exits, releasing the lock.
    let _lock = match control.acquire_lock(&dir) {
        Ok(lock) => lock,
        Err(e) => {
            // Roll the bound socket back on a lock failure so no stale socket is left.
            let _ = control.unlink(&socket_path);
            return Err(CliError::internal(human_message(&e)));
        }
    };

    // 5. Announce readiness, then serve until `stop` or a signal (the socket is unlinked on
    //    exit). The operator sees the instance id and the exact socket a client must reach
    //    (D19); `INNERVATE_LOG=off` silences it. The banner is a terminal affordance
    //    (`INNERVATE_BANNER`), so a piped or supervised start stays plain log lines.
    if crate::commands::banner::requested() {
        crate::commands::banner::print(
            &runtime.instance_id(),
            env!("CARGO_PKG_VERSION"),
            crate::facades::diagnostics::colour_requested(),
        );
    }
    diagnostics.report(Diagnostic::info(
        "start",
        format!(
            "listening on {} (instance {}, protocol v{})",
            socket_path.display(),
            runtime.instance_id(),
            crate::domain::protocol::PROTOCOL_VERSION
        ),
    ));
    let served = runtime
        .serve(
            listener,
            policy,
            config.limits,
            config.pricing,
            socket_path.clone(),
        )
        .await
        .map_err(|e| CliError::internal(human_message(&e)));
    diagnostics.report(Diagnostic::info(
        "start",
        format!("stopped serving {}", socket_path.display()),
    ));
    served
}
