//! The `start` command: run the runtime in the foreground (the daemon, R2/R4).
//!
//! The daemon is prepared **before** the async runtime exists ([`prepare_with_config`]) because the
//! kernel boundary has to be applied while the process still has a single thread (R15/D12). That is
//! the one explicit pre-run step in the lifecycle: it takes the config `main` already loaded (the
//! file is read once, never re-read after `restrict_self` — a config outside the confined roots
//! would otherwise fail the start it configures), loads the policy profile and applies confinement.
//! [`serve`] then binds the control socket (single-instance guard) and serves until `stop` or a
//! signal. This is the only command that touches the runtime directory, lock and socket.

use std::sync::Arc;

use crate::commands::error::{human_message, CliError};
use crate::components::runtime::Runtime;
use crate::contracts::confinement::Confinement;
use crate::contracts::diagnostics::{Diagnostic, Diagnostics};
use crate::domain::config::AppConfig;
use crate::domain::confinement::{effective_mode, ConfinementMode, ConfinementRules};
use crate::domain::policy::PolicySnapshot;
use crate::facades::config::{credential_missing, load_policy, PROVIDER_KEY_ENV};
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

/// Hand the daemon its loaded config, load the policy profile and apply the kernel boundary
/// (R15/D12).
///
/// This is the one **explicit pre-run step**: `landlock_restrict_self()` confines the calling
/// thread and every thread or child created after it, and the daemon becomes multi-threaded when
/// `main` builds the tokio runtime, so it must run before that. Everything else in the lifecycle is
/// lazy (JigsawFlow §5); startup ordering is the reason this step exists at all.
///
/// The config is **not** read here: `main` loaded it once and booted from the same value. Nothing is
/// re-read after `restrict_self`, which a confined daemon could not do anyway.
///
/// Fails closed (R20): a policy that requires confinement and a kernel that cannot enforce it is
/// an error here, before the socket is bound and before any run is served.
pub fn prepare_with_config(config: &AppConfig) -> Result<DaemonSetup, CliError> {
    config
        .validate_pricing()
        .map_err(|e| CliError::config(human_message(&e)))?;
    if credential_missing(config) {
        return Err(CliError::config(format!(
            "a provider model is configured but {PROVIDER_KEY_ENV} is not set in the \
             environment; the note-03 runtime only ships the credential-free demo provider"
        )));
    }

    // Load the host-owned policy snapshot (R13).
    let policy = load_policy(config.policy_profile_path.as_deref())
        .map_err(|e| CliError::config(human_message(&e)))?;

    apply_confinement(config, &policy)?;
    Ok(DaemonSetup {
        config: config.clone(),
        policy,
    })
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

    // The backend can only grant paths that exist: the runtime directory (socket + lock) and the
    // run-scoped temp root are created here, and the policy roots are required by
    // `ConfinementRules`. The temp root is otherwise lazy (boot only configures the fs facade);
    // this pre-run step is the one place that must materialise it, because a rule that names a
    // missing path is refused.
    let dir = runtime_dir().map_err(|e| CliError::internal(human_message(&e)))?;
    verify_or_create_dir(&dir).map_err(|e| CliError::internal(human_message(&e)))?;
    let temp_root = RealFs::default_temp_root();
    std::fs::create_dir_all(&temp_root).map_err(|e| {
        CliError::internal(format!(
            "cannot create the run temp root {}: {e}",
            temp_root.display()
        ))
    })?;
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

    // 5. Announce readiness, then serve until `stop` or a signal (the socket is unlinked on
    //    exit). The operator sees the instance id and the exact socket a client must reach
    //    (D19); `INNERVATE_LOG=off` silences it. The banner is a terminal affordance
    //    (`INNERVATE_BANNER`), so a piped or supervised start stays plain log lines.
    if crate::commands::banner::requested() {
        crate::commands::banner::print(
            runtime.instance_id(),
            env!("CARGO_PKG_VERSION"),
            crate::facades::diagnostics::colour_requested(),
        );
    }
    let diagnostics = app::get::<Arc<dyn crate::contracts::diagnostics::Diagnostics>>()
        .map_err(|e| CliError::internal(format!("diagnostics not registered: {e}")))?;
    diagnostics.report(crate::contracts::diagnostics::Diagnostic::info(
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
    diagnostics.report(crate::contracts::diagnostics::Diagnostic::info(
        "start",
        format!("stopped serving {}", socket_path.display()),
    ));
    served
}
