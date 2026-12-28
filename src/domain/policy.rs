//! Policy snapshot (R13) and the decision sum type (never booleans).
//!
//! The snapshot is the host-owned data that decides a run: which tools are allowed, whether the
//! run is read-only, which filesystem roots a resource may live in, and the byte/entry caps a
//! resource operation may consume. It is fixed at run start and only the host changes it (R13).

use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use super::effect::{Effect, EffectClass};
use super::tool::ToolCall;

/// The outcome of authorising one tool call. A sum type, not a boolean: the three
/// non-allow outcomes carry distinct meaning (R5's five states).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum PolicyDecision {
    Allow,
    Deny { reason: String },
    RequireApproval { reason: String },
}

/// How many entries a directory listing may return when the host sets no cap. An unbounded
/// listing is never published to the model, so this is always present in [`ResourceLimits`].
pub const DEFAULT_LIST_CAP: u64 = 1_000;

/// How many bytes each of a supervised process's stdout/stderr may return when the host sets no
/// cap. Process output is never unbounded (R16), so this is always present in [`ResourceLimits`].
pub const DEFAULT_OUTPUT_CAP: u64 = 64 * 1024;

/// How long one supervised process may run when the host sets no deadline (R23).
pub const DEFAULT_PROCESS_TIMEOUT_MS: u64 = 30_000;

/// How many body bytes one `http.get` may return when the host sets no cap (R18). A response
/// body is never unbounded, so this is always present in [`ResourceLimits`].
pub const DEFAULT_RESPONSE_CAP: u64 = 64 * 1024;

/// How long one `http.get` may take when the host sets no deadline (R18/R23). The loop's
/// `tool_deadline_ms` still bounds the whole tool call; this is the transfer's own budget.
pub const DEFAULT_NETWORK_TIMEOUT_MS: u64 = 15_000;

/// The per-run byte/entry caps a resource operation may consume (R13), handed to a tool at
/// execution so the limit comes from the host-owned snapshot rather than the tool's own guess.
///
/// It also carries the process-execution rules, because a tool is the only component that sees
/// the snapshot at execution time: the executable allow-list (R16), the per-stream output cap and
/// the per-process deadline (R23).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ResourceLimits {
    pub max_read_bytes: Option<u64>,
    pub max_write_bytes: Option<u64>,
    pub max_list_entries: Option<u64>,
    /// Cap on each of stdout/stderr of one supervised process (R16).
    pub max_output_bytes: Option<u64>,
    /// The deadline handed to the process supervisor (R23).
    pub process_timeout_ms: Option<u64>,
    /// Executables this run may spawn — bare names or absolute paths. `None` denies every
    /// executable: process execution is the escape hatch, so it defaults closed (R16/R20).
    pub allowed_executables: Option<Vec<String>>,
    /// Whether `http.get` may reach the network at all (R18). Defaults closed.
    pub network_allowed: bool,
    /// Hosts `http.get` may reach (exact, case-insensitive matches; no wildcards). `None` places
    /// no host rule on public addresses; `Some(list)` restricts to exactly that list and an empty
    /// list admits nothing (R18/R20).
    pub allowed_hosts: Option<Vec<String>>,
    /// Whether `http.get` may use cleartext `http://`. Defaults closed: https only (R18).
    pub allow_plaintext_http: bool,
    /// Cap on the body bytes one `http.get` returns (R18). Defaults to [`DEFAULT_RESPONSE_CAP`].
    pub max_response_bytes: Option<u64>,
    /// Deadline for one `http.get` in ms (R18/R23). Defaults to [`DEFAULT_NETWORK_TIMEOUT_MS`].
    pub network_timeout_ms: Option<u64>,
    /// Per-subprocess CPU rlimit in milliseconds (R25/S11), from the run's budget.
    pub max_subprocess_cpu_ms: Option<u64>,
    /// Per-subprocess virtual-memory rlimit in bytes (R25/S11), from the run's budget.
    pub max_subprocess_memory_bytes: Option<u64>,
}

impl ResourceLimits {
    /// Whether this run may spawn `executable` (R16). An unset allow-list denies everything.
    pub fn allows_executable(&self, executable: &str) -> bool {
        self.allowed_executables
            .as_ref()
            .is_some_and(|list| list.iter().any(|allowed| allowed == executable))
    }

    /// The per-stream output cap, defaulted because process output is never unbounded.
    pub fn output_cap(&self) -> u64 {
        self.max_output_bytes.unwrap_or(DEFAULT_OUTPUT_CAP)
    }

    /// The per-process deadline, defaulted so no run can spawn an unbounded process.
    pub fn process_timeout(&self) -> Duration {
        Duration::from_millis(
            self.process_timeout_ms
                .unwrap_or(DEFAULT_PROCESS_TIMEOUT_MS),
        )
    }

    /// Whether `host` (already lowercase, no port) is on the run's host allow-list (R18). An
    /// unset list places no host rule; a set list matches exactly, so `example.com` never admits
    /// `evil.example.com` and an empty list admits nothing (R20).
    pub fn allows_host(&self, host: &str) -> bool {
        match &self.allowed_hosts {
            None => true,
            Some(list) => list.iter().any(|allowed| {
                let allowed = allowed.trim().trim_end_matches('.').to_ascii_lowercase();
                !allowed.is_empty() && allowed == host
            }),
        }
    }

    /// The response-body cap, defaulted because a body is never unbounded (R18).
    pub fn response_cap(&self) -> u64 {
        self.max_response_bytes.unwrap_or(DEFAULT_RESPONSE_CAP)
    }

    /// The transfer deadline, defaulted so no fetch runs unbounded (R18/R23).
    pub fn network_timeout(&self) -> Duration {
        Duration::from_millis(
            self.network_timeout_ms
                .unwrap_or(DEFAULT_NETWORK_TIMEOUT_MS),
        )
    }
}

/// Host-owned, immutable-for-the-run policy data (R13).
///
/// The model can never raise its own permissions: this snapshot is fixed at run start
/// and only the host changes it. `allowed_tools: None` means "all registered tools
/// allowed, subject to the other rules"; a `Some(list)` restricts to that list.
/// `allowed_roots: None` means "no resource rules"; a `Some(list)` confines every
/// filesystem resource to those roots (absolute paths; a relative root never matches a
/// canonical resource, so it denies — fail closed).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PolicySnapshot {
    #[serde(default)]
    pub read_only: bool,
    #[serde(default)]
    pub allowed_tools: Option<Vec<String>>,
    #[serde(default)]
    pub require_approval: bool,
    #[serde(default)]
    pub network_allowed: bool,
    #[serde(default)]
    pub credentials_allowed: bool,
    /// Absolute filesystem roots a resource may live in (R13/R15).
    #[serde(default)]
    pub allowed_roots: Option<Vec<String>>,
    /// Cap on the bytes one `fs.read` may return (R13).
    #[serde(default)]
    pub max_read_bytes: Option<u64>,
    /// Cap on the bytes one `fs.write` may store (R13).
    #[serde(default)]
    pub max_write_bytes: Option<u64>,
    /// Cap on the entries one `fs.list` may return (R13).
    #[serde(default)]
    pub max_list_entries: Option<u64>,
    /// Whether canonicalisation follows symlinks; the default refuses them (R15).
    #[serde(default)]
    pub follow_symlinks: bool,
    /// Executables the `process.run`/`git.read` tools may spawn (R16). `None` = none: process
    /// execution is a controlled escape hatch and defaults closed.
    #[serde(default)]
    pub allowed_executables: Option<Vec<String>>,
    /// Cap on each of stdout/stderr of one supervised process (R16). Defaults to
    /// [`DEFAULT_OUTPUT_CAP`] when unset.
    #[serde(default)]
    pub max_output_bytes: Option<u64>,
    /// Deadline for one supervised process in ms (R23). Defaults to
    /// [`DEFAULT_PROCESS_TIMEOUT_MS`] when unset. The loop's `tool_deadline_ms` still bounds the
    /// whole tool call, so this is the supervisor's own guarantee, not a replacement for it.
    #[serde(default)]
    pub process_timeout_ms: Option<u64>,
    /// Hosts `http.get` may reach (R18). `None` places no host rule on public addresses;
    /// `Some(list)` restricts to exactly that list. Exact, case-insensitive, no wildcards.
    #[serde(default)]
    pub allowed_hosts: Option<Vec<String>>,
    /// Whether `http.get` may use cleartext `http://` (R18). Defaults closed: https only.
    #[serde(default)]
    pub allow_plaintext_http: bool,
    /// Cap on the body bytes one `http.get` returns (R18). Defaults to
    /// [`DEFAULT_RESPONSE_CAP`] when unset.
    #[serde(default)]
    pub max_response_bytes: Option<u64>,
    /// Deadline for one `http.get` in ms (R18/R23). Defaults to
    /// [`DEFAULT_NETWORK_TIMEOUT_MS`] when unset.
    #[serde(default)]
    pub network_timeout_ms: Option<u64>,
    /// Whether the run must be kernel-confined (R15/R20). Defaults closed: a host that needs the
    /// boundary opts in, and when the kernel cannot provide it the daemon refuses to start rather
    /// than serving unbounded. Requires `allowed_roots` — confinement without a boundary is
    /// refused, never silently widened.
    #[serde(default)]
    pub require_confinement: bool,
}

impl PolicySnapshot {
    /// Whether a named tool is permitted by the `allowed_tools` allow-list.
    pub fn allows(&self, tool_name: &str) -> bool {
        self.allowed_tools
            .as_ref()
            .is_none_or(|list| list.iter().any(|t| t == tool_name))
    }

    /// The byte/entry caps and process rules this run grants an operation.
    pub fn resource_limits(&self) -> ResourceLimits {
        ResourceLimits {
            max_read_bytes: self.max_read_bytes,
            max_write_bytes: self.max_write_bytes,
            max_list_entries: Some(self.max_list_entries.unwrap_or(DEFAULT_LIST_CAP)),
            max_output_bytes: Some(self.max_output_bytes.unwrap_or(DEFAULT_OUTPUT_CAP)),
            process_timeout_ms: Some(
                self.process_timeout_ms
                    .unwrap_or(DEFAULT_PROCESS_TIMEOUT_MS),
            ),
            allowed_executables: self.allowed_executables.clone(),
            network_allowed: self.network_allowed,
            allowed_hosts: self.allowed_hosts.clone(),
            allow_plaintext_http: self.allow_plaintext_http,
            max_response_bytes: Some(self.max_response_bytes.unwrap_or(DEFAULT_RESPONSE_CAP)),
            network_timeout_ms: Some(
                self.network_timeout_ms
                    .unwrap_or(DEFAULT_NETWORK_TIMEOUT_MS),
            ),
            max_subprocess_cpu_ms: None,
            max_subprocess_memory_bytes: None,
        }
    }

    /// Whether an already-canonical, absolute resource may be used (R15). Pure: no I/O, so it
    /// is unit-testable without the loop or a filesystem.
    pub fn resource_allowed(&self, resource: &str) -> bool {
        match &self.allowed_roots {
            None => true,
            Some(roots) => roots.iter().any(|root| root_contains(root, resource)),
        }
    }
}

impl PolicyDecision {
    /// The decision a snapshot implies for a call before any tool-specific rule,
    /// useful for tests and simple hosts.
    pub fn from_snapshot(snapshot: &PolicySnapshot, call: &ToolCall) -> Self {
        if !snapshot.allows(&call.name) {
            return PolicyDecision::Deny {
                reason: format!("{} is not in the run's allowed tools", call.name),
            };
        }
        if snapshot.require_approval {
            return PolicyDecision::RequireApproval {
                reason: "the host requires approval for every tool call".to_string(),
            };
        }
        PolicyDecision::Allow
    }

    /// The full host-owned rule set for one call: allowed tools, read-only mode (R13), the
    /// canonical resource (R14/R15) and approval. Denials are decided before approval.
    pub fn authorize_call(
        snapshot: &PolicySnapshot,
        call: &ToolCall,
        effect: Effect,
        resource: Option<&str>,
    ) -> Self {
        if let PolicyDecision::Deny { reason } = PolicyDecision::from_snapshot(snapshot, call) {
            return PolicyDecision::Deny { reason };
        }
        if snapshot.read_only && effect.class != EffectClass::ReadOnly {
            return PolicyDecision::Deny {
                reason: format!("{} mutates state and the run is read-only", call.name),
            };
        }
        if let Some(resource) = resource {
            if !snapshot.resource_allowed(resource) {
                return PolicyDecision::Deny {
                    reason: "the resource is outside the run's allowed roots".to_string(),
                };
            }
        }
        PolicyDecision::from_snapshot(snapshot, call)
    }
}

/// Whether `root` contains `resource`, both already canonical and absolute. The comparison is
/// component-wise (so `/srv/rooted` is not inside `/srv/root`) and pure.
pub fn root_contains(root: &str, resource: &str) -> bool {
    let (Some(root), Some(resource)) = (normalise(Path::new(root)), normalise(Path::new(resource)))
    else {
        return false;
    };
    resource.starts_with(&root)
}

/// The host of an absolute URL as the host allow-list sees it (R18): lowercase, without userinfo,
/// port or IPv6 brackets. Pure and deliberately narrow — anything it cannot read unambiguously
/// returns `None`, and the caller refuses rather than guessing (R20). This is a *pre-flight* check
/// only; the egress decision is still made at connect time on the resolved address.
pub fn url_host(url: &str) -> Option<String> {
    let (scheme, rest) = url.split_once("://")?;
    if scheme.is_empty()
        || !scheme
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
    {
        return None;
    }
    let authority = rest.split(['/', '?', '#']).next()?;
    if authority.is_empty() {
        return None;
    }
    // Userinfo is refused at execution; the host still has to be read past it here.
    let authority = match authority.rsplit_once('@') {
        Some(("", _)) => return None,
        Some((_, host)) => host,
        None => authority,
    };
    let host = if let Some(stripped) = authority.strip_prefix('[') {
        let (host, tail) = stripped.split_once(']')?;
        if !(tail.is_empty() || tail.starts_with(':')) {
            return None;
        }
        host
    } else {
        match authority.rsplit_once(':') {
            Some((host, port)) if !port.is_empty() && port.chars().all(|c| c.is_ascii_digit()) => {
                host
            }
            Some(_) => return None,
            None => authority,
        }
    };
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    if host.is_empty() || host.contains('@') || host.chars().any(|c| c.is_whitespace() || c == '\0')
    {
        return None;
    }
    Some(host)
}

/// Whether a URL carries userinfo (`scheme://user:pass@host`). Credentials in a URL are how a
/// model smuggles a credential into a request log, so they are refused rather than stripped (R21).
pub fn url_has_userinfo(url: &str) -> bool {
    url.split_once("://")
        .and_then(|(_, rest)| rest.split(['/', '?', '#']).next())
        .is_some_and(|authority| authority.contains('@'))
}

/// Lexically normalise an absolute path: drop `.`, resolve `..` against earlier components.
/// Returns `None` for a relative path or a path that escapes above the filesystem root — both
/// are refused rather than guessed at (R20).
pub fn normalise(path: &Path) -> Option<PathBuf> {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::RootDir | Component::Prefix(_) => out.push(component.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() || out.as_os_str().is_empty() {
                    return None;
                }
            }
            Component::Normal(part) => out.push(part),
        }
    }
    if out.is_absolute() {
        Some(out)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::tool::{ToolArguments, ToolId};
    use serde_json::json;

    fn call(name: &str, args: serde_json::Value) -> ToolCall {
        ToolCall {
            id: ToolId::new("c1"),
            name: name.to_string(),
            arguments: ToolArguments::from_json(args),
        }
    }

    fn snapshot(roots: &[&str]) -> PolicySnapshot {
        PolicySnapshot {
            allowed_roots: Some(roots.iter().map(|r| r.to_string()).collect()),
            ..PolicySnapshot::default()
        }
    }

    #[test]
    fn defaults_keep_the_permissive_shape_and_deserialise_without_the_new_fields() {
        let parsed: PolicySnapshot = serde_json::from_value(json!({ "read_only": false })).unwrap();
        assert_eq!(parsed, PolicySnapshot::default());
        assert!(parsed.allowed_roots.is_none());
        assert!(!parsed.follow_symlinks);
        assert_eq!(parsed.resource_limits().max_read_bytes, None);
        assert_eq!(
            parsed.resource_limits().max_list_entries,
            Some(DEFAULT_LIST_CAP)
        );
    }

    #[test]
    fn roots_are_component_wise_not_string_prefixes() {
        let policy = snapshot(&["/srv/root"]);
        assert!(policy.resource_allowed("/srv/root/file.txt"));
        assert!(policy.resource_allowed("/srv/root"));
        assert!(!policy.resource_allowed("/srv/rooted/file.txt"));
        assert!(!policy.resource_allowed("/srv/other"));
        assert!(!policy.resource_allowed("/srv/root/../etc/passwd"));
        assert!(!policy.resource_allowed("relative/path"));
    }

    #[test]
    fn no_roots_means_no_resource_rule() {
        let policy = PolicySnapshot::default();
        assert!(policy.resource_allowed("/anywhere/at/all"));
    }

    #[test]
    fn read_only_denies_mutating_tools_and_allows_reads() {
        let policy = PolicySnapshot {
            read_only: true,
            ..PolicySnapshot::default()
        };
        let read = call("fs.read", json!({ "path": "/srv/root/a" }));
        let write = call(
            "fs.write",
            json!({ "path": "/srv/root/a", "contents": "x" }),
        );

        assert_eq!(
            PolicyDecision::authorize_call(
                &policy,
                &read,
                Effect::read_only(),
                Some("/srv/root/a")
            ),
            PolicyDecision::Allow
        );
        assert!(matches!(
            PolicyDecision::authorize_call(&policy, &write, Effect::write(), Some("/srv/root/a")),
            PolicyDecision::Deny { .. }
        ));
    }

    #[test]
    fn a_resource_outside_the_roots_is_denied_with_a_reason() {
        let policy = snapshot(&["/srv/root"]);
        let read = call("fs.read", json!({ "path": "/etc/passwd" }));
        match PolicyDecision::authorize_call(
            &policy,
            &read,
            Effect::read_only(),
            Some("/etc/passwd"),
        ) {
            PolicyDecision::Deny { reason } => assert!(reason.contains("allowed roots")),
            other => panic!("expected a denial, got {other:?}"),
        }
    }

    #[test]
    fn allowed_tools_is_checked_before_the_resource_rule() {
        let policy = PolicySnapshot {
            allowed_tools: Some(vec!["fs.list".to_string()]),
            allowed_roots: Some(vec!["/srv/root".to_string()]),
            ..PolicySnapshot::default()
        };
        let read = call("fs.read", json!({ "path": "/etc/passwd" }));
        match PolicyDecision::authorize_call(
            &policy,
            &read,
            Effect::read_only(),
            Some("/etc/passwd"),
        ) {
            PolicyDecision::Deny { reason } => assert!(reason.contains("allowed tools")),
            other => panic!("expected a denial, got {other:?}"),
        }
    }

    #[test]
    fn approval_is_only_returned_when_every_denial_rule_passed() {
        let policy = PolicySnapshot {
            require_approval: true,
            allowed_roots: Some(vec!["/srv/root".to_string()]),
            ..PolicySnapshot::default()
        };
        let read = call("fs.read", json!({ "path": "/srv/root/a" }));
        assert!(matches!(
            PolicyDecision::authorize_call(
                &policy,
                &read,
                Effect::read_only(),
                Some("/srv/root/a")
            ),
            PolicyDecision::RequireApproval { .. }
        ));
        assert!(matches!(
            PolicyDecision::authorize_call(
                &policy,
                &read,
                Effect::read_only(),
                Some("/etc/passwd")
            ),
            PolicyDecision::Deny { .. }
        ));
    }

    #[test]
    fn the_host_allow_list_matches_exactly_and_defaults_open_on_public_addresses() {
        let mut limits = ResourceLimits::default();
        assert!(limits.allows_host("example.com"), "no list, no host rule");

        limits.allowed_hosts = Some(vec!["Example.COM".to_string(), "api.test.".to_string()]);
        assert!(limits.allows_host("example.com"));
        assert!(limits.allows_host("api.test"));
        assert!(
            !limits.allows_host("evil.example.com"),
            "no subdomain match"
        );
        assert!(!limits.allows_host("example.com.evil.test"));

        limits.allowed_hosts = Some(Vec::new());
        assert!(
            !limits.allows_host("example.com"),
            "an empty list admits nothing"
        );
    }

    #[test]
    fn the_network_defaults_fail_closed_and_caps_are_always_present() {
        let defaults = PolicySnapshot::default().resource_limits();
        assert!(!defaults.network_allowed);
        assert!(!defaults.allow_plaintext_http);
        assert_eq!(defaults.response_cap(), DEFAULT_RESPONSE_CAP);
        assert_eq!(
            defaults.network_timeout(),
            Duration::from_millis(DEFAULT_NETWORK_TIMEOUT_MS)
        );
    }

    #[test]
    fn url_host_reads_the_authority_only() {
        assert_eq!(
            url_host("https://Example.COM:8443/a/b?c=d#e"),
            Some("example.com".to_string())
        );
        assert_eq!(
            url_host("http://example.com"),
            Some("example.com".to_string())
        );
        assert_eq!(url_host("https://[::1]:443/x"), Some("::1".to_string()));
        assert_eq!(
            url_host("https://user:pw@host.test/x"),
            Some("host.test".to_string())
        );
        assert!(url_has_userinfo("https://user:pw@host.test/x"));
        assert!(url_has_userinfo("https://user@host.test/x"));
        assert!(!url_has_userinfo("https://host.test/a@b"));
        for bad in [
            "example.com",
            "https://",
            "https://host:port/x",
            "https://@host/x",
            "https://[::1/x",
            "",
        ] {
            assert_eq!(url_host(bad), None, "{bad} must not parse");
        }
    }

    #[test]
    fn normalise_resolves_dot_and_parent_but_refuses_escapes() {
        assert_eq!(
            normalise(Path::new("/srv/./root/../root/a")),
            Some(PathBuf::from("/srv/root/a"))
        );
        assert_eq!(normalise(Path::new("/../etc")), None);
        assert_eq!(normalise(Path::new("relative")), None);
    }
}
