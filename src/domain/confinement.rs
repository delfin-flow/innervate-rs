//! Kernel confinement (R15): the policy-shaped rules handed to the OS boundary.
//!
//! **Pure.** This module names *what* a confinement backend must enforce — the roots the daemon
//! and the tools may read or modify, the executables a run may spawn, and the system paths the
//! dynamic loader needs — and it names the states the backend may report. It never calls the
//! kernel: `facades/confinement.rs` turns these rules into a Landlock ruleset, and only the facade
//! knows the syscalls exist (R7/R15).
//!
//! The rules start from the host-owned snapshot (R13): `allowed_roots` is the boundary, and
//! `read_only` decides whether those roots are granted read-only or read-write. Two paths are
//! always added because the daemon itself cannot work without them — the runtime directory (socket
//! and lock file, R3/R4) and the run-scoped temp root (`fs.write_tmp`, R12). The loader paths are
//! opportunistic: a missing one is skipped, never an error, because a host without `/lib64` is not
//! a policy failure.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::json;

use super::error::{Error, ErrorCode};
use super::policy::PolicySnapshot;

/// The configured confinement backend (R15).
///
/// `Off` is the default for this milestone: confinement is an explicit host decision, never a
/// silently assumed capability (R20).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ConfinementMode {
    /// No kernel confinement: the in-process pipeline is the only boundary.
    #[default]
    Off,
    /// Landlock (the Linux LSM), enforced by the kernel.
    Landlock,
}

/// The state the daemon actually reached, as reported to the host.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConfinementState {
    /// Confinement was not requested (`ConfinementMode::Off`).
    Off,
    /// The kernel is enforcing the ruleset.
    Confined,
    /// Enforced, but the kernel's ABI downgraded some requested rights: the layer exists, a
    /// subset of the rights is controlled (the crate reports exactly what it applied).
    Partial,
    /// Requested, but the running kernel does not support Landlock. The daemon serves
    /// **unconfined**, and says so — the report is the honest part. A policy that requires
    /// confinement never reaches this state: it fails closed at start (R20).
    Unavailable,
}

/// What the host sees about the kernel boundary (`runtime.status`, `tools.list`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfinementStatus {
    /// The configured backend.
    pub mode: ConfinementMode,
    /// What the kernel is actually enforcing.
    pub state: ConfinementState,
    /// The Landlock ABI the kernel negotiated, when the backend could read it.
    pub abi: Option<u32>,
    /// The human reason for a non-`Confined` state, never a silent one.
    pub detail: Option<String>,
}

impl Default for ConfinementStatus {
    fn default() -> Self {
        Self {
            mode: ConfinementMode::Off,
            state: ConfinementState::Off,
            abi: None,
            detail: None,
        }
    }
}

impl ConfinementStatus {
    /// The status before anything was applied: unconfined, and not pretending otherwise.
    pub fn off() -> Self {
        Self::default()
    }

    /// The status of a successful application.
    pub fn confined(abi: Option<u32>) -> Self {
        Self {
            mode: ConfinementMode::Landlock,
            state: ConfinementState::Confined,
            abi,
            detail: None,
        }
    }
}

/// The path boundary a confinement backend enforces, derived from the host-owned snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfinementRules {
    /// Whether the snapshot *demands* confinement. When true, a backend that cannot enforce it
    /// must fail the run of the daemon rather than report an unconfined start (R20).
    pub required: bool,
    /// Roots the daemon and the tools may read. These must exist: a missing root is a start
    /// failure, not a quietly narrower sandbox.
    pub read: Vec<PathBuf>,
    /// Roots the daemon and the tools may modify (read access is implied by the backend).
    pub read_write: Vec<PathBuf>,
    /// Read-only system files a child needs (`/etc/ld.so.cache`, `/dev/urandom`). Skipped when
    /// absent.
    pub system_read: Vec<PathBuf>,
    /// The dynamic loader's library directories. Granted read **and execute**: the kernel checks
    /// `Execute` on the interpreter of a dynamically-linked program, and `ReadFile` is required to
    /// open an executable at all (both are the kernel's own conditions, not ours). Skipped when
    /// absent.
    pub loader: Vec<PathBuf>,
    /// Device paths the spawn machinery opens read-write (`Stdio::null()` opens `/dev/null`
    /// `O_RDWR`); missing ones are skipped.
    pub system_write: Vec<PathBuf>,
    /// Executables a run may spawn — bare names are resolved against `PATH` by the backend.
    pub executables: Vec<String>,
}

/// Read-only system files any dynamically-linked executable needs. Skipped when absent.
const SYSTEM_READ: &[&str] = &["/etc/ld.so.cache", "/dev/urandom"];

/// The dynamic loader's library directories: read **and execute**, because the kernel checks
/// `Execute` on the interpreter of every dynamically-linked program.
const LOADER: &[&str] = &["/usr/lib", "/usr/lib64", "/lib", "/lib64"];

/// Device paths the daemon opens read-write. `Stdio::null()` — the supervisor's stdin default —
/// opens `/dev/null` `O_RDWR`, which Landlock denies unless the write right is granted to it.
const SYSTEM_WRITE: &[&str] = &["/dev/null"];

impl ConfinementRules {
    /// Derive the boundary from the run's host-owned snapshot (R13/R15).
    ///
    /// `allowed_roots` is mandatory: without it there is nothing to confine to, so requesting
    /// confinement is refused rather than turned into "confine to everything". `runtime_dir` must
    /// already exist (the socket and lock live there); `temp_root` is the facade's run-scoped temp
    /// directory (`fs.write_tmp`).
    pub fn from_policy(
        policy: &PolicySnapshot,
        runtime_dir: &Path,
        temp_root: &Path,
        required: bool,
    ) -> Result<Self, Error> {
        let roots: Vec<PathBuf> = policy
            .allowed_roots
            .as_ref()
            .filter(|roots| !roots.is_empty())
            .ok_or_else(|| {
                confinement_error(
                    "confinement_without_roots",
                    "kernel confinement needs `allowed_roots` in the policy profile: without \
                     them there is no boundary to confine the daemon to",
                )
            })?
            .iter()
            .map(PathBuf::from)
            .collect();

        if let Some(relative) = roots.iter().find(|root| !root.is_absolute()) {
            return Err(confinement_error(
                "confinement_relative_root",
                format!(
                    "the policy root `{}` is not absolute; a relative root never matches a \
                     canonical resource and cannot be granted to the kernel",
                    relative.display()
                ),
            ));
        }

        let mut read = Vec::new();
        let mut read_write = vec![runtime_dir.to_path_buf(), temp_root.to_path_buf()];
        for root in roots {
            if policy.read_only {
                read.push(root);
            } else {
                read_write.push(root);
            }
        }

        Ok(Self {
            required,
            read,
            read_write,
            system_read: SYSTEM_READ.iter().map(PathBuf::from).collect(),
            loader: LOADER.iter().map(PathBuf::from).collect(),
            system_write: SYSTEM_WRITE.iter().map(PathBuf::from).collect(),
            executables: policy.allowed_executables.clone().unwrap_or_default(),
        })
    }

    /// Every path the daemon itself cannot start without: the granted roots plus the paths the
    /// daemon writes (the runtime directory and the temp root).
    pub fn required_paths(&self) -> impl Iterator<Item = &PathBuf> {
        self.read.iter().chain(self.read_write.iter())
    }
}

/// The effective backend for a daemon start (R13/R15/R20).
///
/// A policy that requires confinement wins over the configured default: `require_confinement =
/// true` is a demand, so it cannot be satisfied by an `off` setting. Everything else follows the
/// host's setting with the documented precedence (config file > default, `INNERVATE_CONFINEMENT`
/// > config file).
pub fn effective_mode(configured: ConfinementMode, required: bool) -> ConfinementMode {
    if required {
        ConfinementMode::Landlock
    } else {
        configured
    }
}

/// A confinement failure as a typed error: `internal` with a `confinement` detail kind, so the
/// CLI can print the exact reason and the host can see it was a boundary decision.
pub fn confinement_error(kind: &str, message: impl Into<String>) -> Error {
    Error::with_detail(
        ErrorCode::Internal,
        json!({ "kind": kind, "message": message.into() }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn policy(roots: Option<&[&str]>, read_only: bool) -> PolicySnapshot {
        PolicySnapshot {
            read_only,
            allowed_roots: roots.map(|roots| roots.iter().map(|r| r.to_string()).collect()),
            ..PolicySnapshot::default()
        }
    }

    #[test]
    fn roots_are_read_write_unless_the_run_is_read_only() {
        let rules = ConfinementRules::from_policy(
            &policy(Some(&["/srv/work"]), false),
            Path::new("/run/innervate"),
            Path::new("/tmp/innervate-run-1"),
            false,
        )
        .expect("rules");

        assert!(rules.read.is_empty());
        assert!(rules.read_write.contains(&PathBuf::from("/srv/work")));
        assert!(rules.read_write.contains(&PathBuf::from("/run/innervate")));
        assert!(rules
            .read_write
            .contains(&PathBuf::from("/tmp/innervate-run-1")));
        assert!(!rules.required);
        assert!(rules
            .system_read
            .contains(&PathBuf::from("/etc/ld.so.cache")));
        assert!(rules.loader.contains(&PathBuf::from("/lib64")));
        assert!(rules.system_write.contains(&PathBuf::from("/dev/null")));
        assert!(rules.executables.is_empty(), "no allow-list, no executable");
    }

    #[test]
    fn a_read_only_run_grants_no_write_on_the_policy_roots() {
        let rules = ConfinementRules::from_policy(
            &policy(Some(&["/srv/work"]), true),
            Path::new("/run/innervate"),
            Path::new("/tmp/innervate-run-1"),
            true,
        )
        .expect("rules");

        assert_eq!(rules.read, vec![PathBuf::from("/srv/work")]);
        assert!(!rules.read_write.contains(&PathBuf::from("/srv/work")));
        assert!(
            rules.read_write.contains(&PathBuf::from("/run/innervate")),
            "the daemon still needs its own runtime directory"
        );
        assert!(rules.required);
    }

    #[test]
    fn confinement_without_roots_is_refused_not_widened() {
        let err = ConfinementRules::from_policy(
            &policy(None, false),
            Path::new("/run/innervate"),
            Path::new("/tmp/innervate-run-1"),
            true,
        )
        .expect_err("no roots, no boundary");
        assert_eq!(err.detail().unwrap()["kind"], "confinement_without_roots");

        let empty = ConfinementRules::from_policy(
            &policy(Some(&[]), false),
            Path::new("/run/innervate"),
            Path::new("/tmp/innervate-run-1"),
            false,
        );
        assert!(empty.is_err(), "an empty root list admits nothing");
    }

    #[test]
    fn a_relative_root_is_refused() {
        let err = ConfinementRules::from_policy(
            &policy(Some(&["work"]), false),
            Path::new("/run/innervate"),
            Path::new("/tmp/innervate-run-1"),
            false,
        )
        .expect_err("relative root");
        assert_eq!(err.detail().unwrap()["kind"], "confinement_relative_root");
    }

    #[test]
    fn a_policy_requirement_overrides_an_off_setting() {
        assert_eq!(
            effective_mode(ConfinementMode::Off, true),
            ConfinementMode::Landlock
        );
        assert_eq!(
            effective_mode(ConfinementMode::Off, false),
            ConfinementMode::Off
        );
        assert_eq!(
            effective_mode(ConfinementMode::Landlock, false),
            ConfinementMode::Landlock
        );
    }

    #[test]
    fn the_status_serialises_the_truth_for_the_host() {
        let off = ConfinementStatus::off();
        let value = serde_json::to_value(&off).expect("serialise");
        assert_eq!(value["mode"], "off");
        assert_eq!(value["state"], "off");

        let confined = ConfinementStatus::confined(Some(6));
        let value = serde_json::to_value(&confined).expect("serialise");
        assert_eq!(value["mode"], "landlock");
        assert_eq!(value["state"], "confined");
        assert_eq!(value["abi"], 6);
    }
}
