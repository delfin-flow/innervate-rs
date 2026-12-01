//! The confinement facade (R15): the only place the Landlock syscalls are reached.
//!
//! **Application point.** `landlock_restrict_self()` confines the calling thread; every thread and
//! child created *after* it inherits the domain. Landlock ABI v8 adds `all_threads()`, but that is
//! newer than the kernels this crate targets, so the honest point is the daemon's own start, before
//! the async runtime creates its worker threads (`main.rs` → `commands::start::confine`). A
//! per-child application is not an option: `std::process::Command::pre_exec` is `unsafe`, and the
//! crate denies `unsafe_code` outside the OS seam that needs it — and the daemon-side domain covers
//! the children anyway, because a forked child inherits its parent's Landlock domain.
//!
//! **What is granted.** The rules are derived from the host-owned snapshot
//! (`domain::confinement::ConfinementRules`): read on the policy roots, write only where the
//! snapshot allows it, write on the daemon's own runtime and temp directories, execute only on the
//! listed executables, plus read on the loader paths any dynamically-linked program needs. Access
//! rights are requested best-effort against the running ABI: an older kernel downgrades `Refer` and
//! `Truncate` and the status says `partial` instead of pretending full enforcement.
//!
//! **No unwrap on the kernel path.** Every failure is a typed [`Error`] with a `confinement`
//! detail kind, and a kernel without Landlock is a reported state (`unavailable`) — or a refusal to
//! start when the policy requires confinement (R20).

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use crate::contracts::confinement::Confinement;
use crate::domain::confinement::{
    confinement_error, ConfinementMode, ConfinementRules, ConfinementState, ConfinementStatus,
};
use crate::domain::error::Error;
use landlock::{
    path_beneath_rules, Access, AccessFs, BitFlags, LandlockStatus, Ruleset, RulesetAttr,
    RulesetCreated, RulesetCreatedAttr, RulesetStatus, ABI,
};

/// The Landlock backend. It keeps the state it reached, so the runtime can report the kernel's
/// view rather than the configured intent.
#[derive(Debug, Default)]
pub struct LandlockConfinement {
    status: Mutex<ConfinementStatus>,
}

impl LandlockConfinement {
    /// The backend, unconfined until [`Confinement::apply`] runs.
    pub fn new() -> Self {
        Self::default()
    }

    fn body(&self, rules: &ConfinementRules) -> Result<ConfinementStatus, Error> {
        for path in rules.required_paths() {
            if !path.exists() {
                return Err(confinement_error(
                    "confinement_path_missing",
                    format!(
                        "the confinement rule needs `{}`, which does not exist",
                        path.display()
                    ),
                ));
            }
        }

        let read = AccessFs::ReadFile | AccessFs::ReadDir;
        let write = read
            | AccessFs::WriteFile
            | AccessFs::MakeReg
            | AccessFs::MakeDir
            | AccessFs::MakeSym
            | AccessFs::MakeSock
            | AccessFs::MakeFifo
            | AccessFs::MakeChar
            | AccessFs::MakeBlock
            | AccessFs::RemoveFile
            | AccessFs::RemoveDir
            | AccessFs::Refer
            | AccessFs::Truncate;

        // Every filesystem right Landlock ABI v1 knew, plus the two later additions we want when
        // the kernel has them (best-effort: an older kernel drops them and reports `partial`).
        let handled = AccessFs::from_all(ABI::V1) | AccessFs::Refer | AccessFs::Truncate;

        let mut created = Ruleset::default()
            .handle_access(handled)
            .map_err(|e| confinement_error("landlock_handle_access", e.to_string()))?
            .create()
            .map_err(|e| confinement_error("landlock_create_ruleset", e.to_string()))?;

        for path in &rules.read {
            created = add_path(created, path, read)?;
        }
        for path in &rules.read_write {
            created = add_path(created, path, write)?;
        }
        for path in &rules.system_read {
            // Opportunistic: a host without `/lib64` is not a policy failure.
            created = add_path(created, path, read)?;
        }
        for path in &rules.loader {
            // `Execute` is the kernel's condition for the interpreter of a dynamic binary, and
            // `ReadFile` the condition for opening any executable at all.
            created = add_path(created, path, read | AccessFs::Execute)?;
        }
        for path in &rules.system_write {
            created = add_path(created, path, write)?;
        }
        for executable in &rules.executables {
            if let Some(path) = resolve_executable(executable) {
                // `Execute | ReadFile`: execve of an executable also opens it for reading.
                created = add_path(created, &path, read | AccessFs::Execute)?;
            }
        }

        let status = created
            .restrict_self()
            .map_err(|e| confinement_error("landlock_restrict_self", e.to_string()))?;

        let abi = match status.landlock {
            LandlockStatus::Available { effective_abi, .. } => Some(effective_abi as u32),
            LandlockStatus::NotEnabled | LandlockStatus::NotImplemented => None,
        };

        match status.ruleset {
            RulesetStatus::FullyEnforced => Ok(ConfinementStatus {
                mode: ConfinementMode::Landlock,
                state: ConfinementState::Confined,
                abi,
                detail: None,
            }),
            RulesetStatus::PartiallyEnforced => Ok(ConfinementStatus {
                mode: ConfinementMode::Landlock,
                state: ConfinementState::Partial,
                abi,
                detail: Some(
                    "the kernel's Landlock ABI enforces a subset of the requested rights; the \
                     layer exists, the newer rights are not controlled"
                        .to_string(),
                ),
            }),
            // Not enforced: the kernel has no Landlock (or it is disabled at boot). Never pretend
            // otherwise — refuse when the policy demands confinement (R20), report it when the
            // host merely asked for it.
            _ => {
                let detail =
                    "the running kernel does not support Landlock (CONFIG_SECURITY_LANDLOCK \
                              or the landlock LSM at boot); the daemon is NOT confined"
                        .to_string();
                if rules.required {
                    return Err(confinement_error(
                        "confinement_required_unavailable",
                        format!("the policy requires confinement, but {detail}"),
                    ));
                }
                Ok(ConfinementStatus {
                    mode: ConfinementMode::Landlock,
                    state: ConfinementState::Unavailable,
                    abi,
                    detail: Some(detail),
                })
            }
        }
    }
}

impl Confinement for LandlockConfinement {
    fn apply(&self, rules: &ConfinementRules) -> Result<ConfinementStatus, Error> {
        let status = self.body(rules)?;
        *self.status.lock().unwrap_or_else(|p| p.into_inner()) = status.clone();
        Ok(status)
    }

    fn status(&self) -> ConfinementStatus {
        self.status
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }
}

/// Add one path rule. `path_beneath_rules` stats the path and narrows the access set for a regular
/// file (a file cannot be made into a directory), and skips a path that disappeared between the
/// existence check and the rule build.
fn add_path(
    created: RulesetCreated,
    path: &Path,
    access: BitFlags<AccessFs>,
) -> Result<RulesetCreated, Error> {
    let mut next = created;
    for rule in path_beneath_rules(std::iter::once(path), access) {
        next = next
            .add_rule(rule.map_err(|e| {
                confinement_error("landlock_add_rule", format!("{}: {e}", path.display()))
            })?)
            .map_err(|e| {
                confinement_error("landlock_add_rule", format!("{}: {e}", path.display()))
            })?;
    }
    Ok(next)
}

/// Resolve an executable from the snapshot's allow-list. An absolute path is used as given; a bare
/// name is searched on `PATH`. An unresolvable entry grants nothing — it fails closed at execution,
/// which is the tool's own error, not a reason to refuse the daemon.
fn resolve_executable(executable: &str) -> Option<PathBuf> {
    let candidate = PathBuf::from(executable);
    if candidate.is_absolute() {
        return candidate.is_file().then_some(candidate);
    }
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|dir| dir.join(executable))
        .find(|candidate| candidate.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unapplied_backend_reports_off_never_confined() {
        let backend = LandlockConfinement::new();
        let status = backend.status();
        assert_eq!(status.state, ConfinementState::Off);
        assert_eq!(status.mode, ConfinementMode::Off);
        assert!(status.abi.is_none());
    }

    #[test]
    fn a_missing_required_path_is_a_typed_error_before_any_syscall() {
        let backend = LandlockConfinement::new();
        let rules = ConfinementRules {
            required: true,
            read: Vec::new(),
            read_write: vec![PathBuf::from("/definitely/not/here/innervate")],
            system_read: Vec::new(),
            loader: Vec::new(),
            system_write: Vec::new(),
            executables: Vec::new(),
        };
        let err = backend.apply(&rules).expect_err("missing path");
        assert_eq!(err.detail().unwrap()["kind"], "confinement_path_missing");
        assert_eq!(
            backend.status().state,
            ConfinementState::Off,
            "a failed application leaves the reported state honest"
        );
    }
}
