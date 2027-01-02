# Review — Codex sandbox, approval policy and execution security: what the two-layer split and the command-rule language teach innervate

**Date:** 2027-01-02
**Scope:** read-only analysis of the Codex CLI Rust workspace at `/development3/codex/codex-rs`
(Apache-2.0, cloned 2027-01-02), second of two Codex handoffs. This half covers the **sandbox**,
the **approval-policy system** and the **execution-security model** (Linux sandbox mechanics,
execpolicy rules, network controls, the attended/unattended split). The core/app-server half is
handoff `01` (`reviews/2027-01-02-codex-core-app-server-review.md`) — cross-referenced, not
duplicated.
**Method:** static reading with file/line evidence; no code written, no decisions/roadmap/plan
edited, no Codex code copied into this repo (Apache-2.0 vs our BSD-3). Codex identifiers are named
and behaviour described in prose, not quoted. Anything not read is labelled; anything read once is
stated with its path.

---

## Verdict

Codex separates **three** authorities that innervate compresses into two, and one of the three —
a *command-shaped rule language* — is the single most transferable idea in this half. The four
durable lessons:

1. **The split is three-way, not two-way.** Codex keeps a **sandbox policy** (`PermissionProfile`:
   what a process can technically touch — filesystem entries + a network mode, each with a
   `Managed | Disabled | External` enforcement arm), an **approval policy** (`AskForApproval`: when
   permission is required — `untrusted | on-request | granular | never`), and a **command policy**
   (`execpolicy` Starlark rules + a dangerous-command heuristic fallback: a parsed argv prefix maps
   to `allow | prompt | prompt-user | forbidden`). innervate's `PolicySnapshot` already carries the
   first two dimensions (allowed roots / read-only / caps = sandbox; `require_approval` +
   `ApprovalSource` = approval), so it is **not conflating them** — but it has **no equivalent of
   the third** (a command-shape rule that decides *between* "allow silently" and "prompt"). That is
   a real vocabulary gap, worth recording, not a defect to fix now.

2. **`allow` can also *skip the sandbox*; `prompt` can become a *durable rule*.** Codex's
   `ExecApprovalRequirement` is `Skip { bypass_sandbox } | NeedsApproval { proposed_execpolicy_amendment }
   | NeedsHumanApproval | Forbidden`, and `ReviewDecision::ApprovedExecpolicyAmendment` *writes a
   `prefix_rule(..., decision="allow")` line back into the host's policy file* (advisory-locked,
   deduped, in-memory `ArcSwap`-updated). innervate deliberately forecloses both halves — D12 fixes
   the kernel boundary at daemon start (no per-command skip), and D13 keeps standing answers
   client-side (no daemon-side grant). Codex's "durable rule" is a **host-persisted policy write**,
   not a daemon grant, which is a shape D13's foreclosure does *not* cover — and it is the one
   genuinely new card candidate this review surfaces.

3. **Protected metadata subpaths under a writable root is the one concrete filesystem lesson.**
   Codex makes `.git`, `.agents`, `.codex`, `.aws` read-only even when the parent root is writable
   (`WritableRoot::read_only_subpaths` + `protected_metadata_names`, `permissions.rs`
   `ProtectedMetadata`). innervate's Landlock ruleset grants whole `allowed_roots` read-write with
   no subpath carve-out (`domain/confinement.rs` `from_policy`), so a writable root containing a
   repo lets a tool rewrite `.git/hooks`. That is a real, cheap-to-record gap — a later card, not
   S18b.

4. **The per-command vs daemon-wide boundary is a different-but-valid choice, not a lesson.**
   Codex re-builds a fresh bwrap/seccomp mount + network namespace *per launch*; innervate applies
   Landlock *once at daemon start* (D12) and lets the container own network (D37). For a
   single-service engine behind a container this is the right call; Codex's model is what a
   *multi-workspace desktop* needs. The transferable residues are the *small* hardening details —
   `PR_SET_NO_NEW_PRIVS`, strip `LD_PRELOAD`/`DYLD_*` — which innervate mostly already has (D9
   scrubbed env) or can note for the D42 backend work.

**Card impact.** No change to S18b, S19, S20, S24. One **new later card** (durable host-owned
policy amendment / allow-rule store, honouring D13's no-daemon-grant and D41's one-audit-path),
one **later-card wording note** on the portability lane (C3: protected-metadata subpaths as part of
the confinement contract), and one **wording note** on S18b (the host-request envelope's outcome
set can grow a *durable-rule* variant later without a second audit path — Codex proves the
`ApprovedExecpolicyAmendment` outcome is additive, not a new protocol). Nothing here weakens
R7/R22/R20/D17; D8/D9/D11/D12/D13/D37/D41 are all confirmed, not contradicted.

Findings: **1 high, 5 medium, 2 low** (see §1–§7).

---

## 1. Two-layer split — sandbox policy vs approval policy vs command rules

**Verified.** The task's "two layers" is in fact three named authorities in Codex, and the names
matter because innervate should not collapse them accidentally.

**Layer A — sandbox policy (what a process can technically access).** `PermissionProfile`
(`protocol/src/models.rs:431`) is the canonical runtime permissions object, with three arms:

- `Managed { file_system: ManagedFileSystemPermissions, network: NetworkSandboxPolicy }` — Codex
  owns sandbox construction. `file_system` is `Restricted { entries, glob_scan_max_depth } | Unrestricted`
  (`models.rs` `ManagedFileSystemPermissions`); `network` is `NetworkSandboxPolicy::Restricted |
  Enabled` (`permissions.rs` `NetworkSandboxPolicy`).
- `Disabled` — no outer sandbox applied.
- `External { network }` — filesystem isolation is enforced by an external caller.

The lower-level filesystem type is `FileSystemSandboxPolicy` (`permissions.rs:334`):
`kind: FileSystemSandboxKind` (`Restricted | Unrestricted | ExternalSandbox`, `permissions.rs:326`)
plus `entries: Vec<FileSystemSandboxEntry>` and a glob-scan depth. An entry is a
`FileSystemPath` (`Path | GlobPattern | Special { Root, Minimal, ProjectRoots, Tmpdir, SlashTmp,
InheritedMetadata, Unknown }`) with `FileSystemAccessMode::Read | Write | Deny`
(`permissions.rs`). `SandboxEnforcement` (`models.rs:285`) is the legacy-derived
`Managed | Disabled | External` marker. The older config spelling `SandboxPolicy`
(`protocol/src/protocol.rs:1254`) — `DangerFullAccess | ReadOnly { network_access } |
ExternalSandbox { network_access } | WorkspaceWrite { writable_roots, network_access, … }` —
maps onto the new profile via `SandboxEnforcement::from_legacy_sandbox_policy`.

**Layer B — approval policy (when permission is required).** `AskForApproval`
(`protocol/src/protocol.rs:1167`), full set:

- `UnlessTrusted` (wire name `"untrusted"`) — "projects marked untrusted. Commands require
  approval unless an explicit exec policy rule allows them."
- `OnRequest` (default, serde alias `"on-failure"`) — "the model decides when to ask the user."
- `Granular(GranularApprovalConfig)` — per-flow switches: `sandbox_approval`, `rules`,
  `skill_approval`, `request_permissions`, `mcp_elicitations` (each `bool`; false = that category
  is auto-rejected rather than shown).
- `Never` — never ask; failures are returned to the model, never escalated.

There is **no `auto-edit` mode** (the handoff's `?` is answered: the four names above are the
complete set). `has_full_access` (`environment.rs:180`) defines the unattended ceiling:
`approval_policy == Never` **and** `PermissionProfile::Disabled`.

**Layer C — command policy (per-command decision).** `execpolicy` is a **Starlark** rule language
(`execpolicy/src/parser.rs` — `AstModule::parse` with `Dialect::Extended` + f-strings). Builtins:
`prefix_rule(pattern=[…], decision="allow"|"prompt"|"prompt-user"|"forbidden", match=[…],
not_match=[…], justification=…, canonical_matching=bool)`, `network_rule(host=, protocol=
http|https|socks5_tcp|socks5_udp, decision=allow|prompt|deny)`, `host_executable(name=, paths=[abs…])`.
`Decision` (`execpolicy-rules/src/decision.rs`) is `Allow | Prompt | PromptUser | Forbidden`;
`PromptUser` is "a fresh human decision, independent of the configured reviewer." A `Policy`
(`execpolicy-rules/src/policy.rs`) is a multimap keyed by first argv token; unmatched commands fall
to a **heuristics fallback** (a `Fn(&[String]) -> Decision`, `matches_for_command_with_options`),
which in core is the dangerous-command classifier. Evaluation is order-independent; the effective
decision is the `max` over matched rules (`Evaluation::from_matches`, `policy.rs`).

**Resolution chain (config → profile → constraint → policy → enforcement).** Config supplies
`approval_policy` (`config/src/config_toml.rs:206`, `profile_toml.rs:33`) and
`sandbox_mode`/`default_permissions` → `PermissionProfile`. Requirements (`requirements.toml`)
constrain both: `allowed_approval_policies`, `allowed_sandbox_modes`, `allowed_permission_profiles`,
`default_permissions` (`config_requirements.rs:1358–1362`). The effective per-step approval policy
is `StepSettings.approval_policy: Constrained<AskForApproval>` (`core/src/session/step_settings.rs:47`),
revalidated against requirements in `revalidate()`; `ResolvedStepSettings::approval_policy()`
returns `selected.approval_policy.value()` (`step_settings.rs:133`). Enforcement then splits: the
`PermissionProfile` is handed to `SandboxManager::transform` (bwrap/seccomp/seatbelt/windows), and
the `AskForApproval` gates whether a `Prompt` decision reaches the user
(`core/src/session/mod.rs:4081` match — `Never` and disallowed granular categories return an
empty/default response without asking).

**innervate comparison.** innervate's single per-run `PolicySnapshot` (`src/domain/policy.rs:137`)
carries both dimensions in one struct: *sandbox* = `read_only`, `allowed_roots`, `allowed_tools`,
`allowed_executables`, `allowed_hosts`, `network_allowed`, `credentials_allowed`, `allow_plaintext_http`,
byte/entry/time caps, `follow_symlinks`, `require_confinement`; *approval* = `require_approval`.
`Policy::authorize` (`src/contracts/policy.rs`) returns `PolicyDecision::{Allow, Deny, RequireApproval}`
(`PolicyDecision::authorize_call`, `policy.rs:261`), and the ask happens through a separate
`ApprovalSource` with `ApprovalRequest`/`ApprovalOutcome` (`src/domain/approval.rs`). So the split
**is already present**: the deny/allow axis is `Policy::authorize` (sandbox-shaped), the
ask/don't-ask axis is `require_approval` + `ApprovalSource`. innervate is *not* conflating two
things Codex separates — what it lacks is Codex's **third** layer: there is no *command-shaped*
rule that says "this specific argv is fine without asking, that one prompts, that one is
forbidden." innervate gates by tool name + effect class + canonical resource, which is correct for
D9's argv-only/no-shell surface but coarser than Codex's prefix rules. The honest statement is:
**innervate has a two-authority model (authorise → approve) where Codex has a three-authority
model (command-rules → sandbox → approval), and the missing authority is the command rule.**

**Disposition.** *No change* to S18b for the split itself (S18b already ships `PolicySnapshot` +
the kinded envelope). *Record* the three-way vocabulary (sandbox policy / approval policy /
command rules) as context for the new durable-rule card in §3, and for the threat-model page (§6).

---

## 2. Linux sandbox mechanics

**Verified.** The Linux sandbox is composed of, per the `bwrap.rs` module doc: *"seccomp +
`PR_SET_NO_NEW_PRIVS` applied in-process, and bubblewrap used to construct the filesystem view
before exec."*

**bwrap argv/mount construction** (`linux-sandbox/src/bwrap.rs` `create_bwrap_command_args`).
Filesystem is **read-only by default**; explicit writable roots are layered on top; sensitive
subpaths (`.git`, `.agents`, `.codex`, and the `.aws` credential dir) remain read-only even under a
writable parent (`WritableRoot::read_only_subpaths` + `protected_metadata_names`,
`protocol.rs` `WritableRoot`; `permissions.rs` `ProtectedMetadata::ALL`). Platform-default read
roots (`/bin /sbin /usr /etc /lib /lib64 /nix/store /run/current-system/sw`) keep dynamically
linked binaries readable under `:minimal`; a fresh `/proc` is mounted unless disabled; WSLg's
duplicate distro root and the WSL interop socket are masked under restricted filesystem access
(`WSLG_DISTRO_ROOT`, `WSL_INTEROP_DIR`). Missing metadata paths are materialised as *synthetic
mount targets* with inode-identity tracking (`SyntheticMountTarget`, `bwrap.rs`) so cleanup cannot
delete a real pre-existing file. Mount planning supports fd-binds and an
`expected_helper_mounts` check to reject a reused helper whose mount plan changed.

**seccomp** (`linux-sandbox/src/seccomp.rs`). `apply_seccomp_to_current_thread` installs a filter on
the current thread (so only the sandboxed child inherits it) after `set_no_new_privs`
(`prctl(PR_SET_NO_NEW_PRIVS, 1)`). Every mode denies `ptrace`, `process_vm_readv`,
`process_vm_writev`, `request_key` (host helpers that can do out-of-sandbox network), and
`io_uring_setup`/`io_uring_enter`/`io_uring_register` (io_uring can create AF_VSOCK sockets without
`socket()`). In `Restricted` mode it denies `connect`, `accept`, `accept4`, `bind`, `listen`,
`sendto`, `sendmmsg`, `recvmmsg`, `getsockopt`, `setsockopt`, `shutdown`, `getpeername`,
`getsockname`, and allows `socket`/`socketpair` **only for `AF_UNIX`** (so `cargo clippy`-style
socketpair subprocess management keeps working). `ProxyRouted` mode permits IP sockets inside the
isolated namespace (to reach the local TCP bridge). A fourth mode, `VmSocketRestricted`, denies
only the host VM-socket bridge when filesystem access is restricted — because *"VM sockets can
reach host services outside the filesystem sandbox"* (seccomp.rs comment). x32 syscall numbers are
handled separately on x86_64.

**Network disablement.** Three mechanisms cooperate. (a) `BwrapNetworkMode` (`bwrap.rs`):
`FullAccess | Isolated | ProxyOnly | PreparedProxy`; `Isolated`/`ProxyOnly` unshare the network
namespace. (b) A private user + network namespace is built before stock bubblewrap
(`tcp_namespace.rs::create`): `unshare(NEWUSER | NEWNET)`, write `uid_map`/`gid_map`/`setgroups deny`,
create a TUN device `codextun`, bring loopback up, install IPv4/IPv6 addresses and default routes,
bind a DNS listener at `127.0.0.53`. (c) The **managed TCP** stack (`managed_tcp.rs`) runs a
bundled TCP stack in the child's namespace, forwarding through a SOCKS5 upstream; readiness is
probed end-to-end through the TUN before the workload is released.

**Proxy destination controls** (`proxy_routing.rs`). One socketpair per upstream endpoint; only the
sandbox end crosses exec; the outer supervisor runs the bridge threads. An attribution token is
written per connection so the proxy can attribute traffic to the originating command.

**Process hardening** (`process-hardening/README.md` + `lib.rs`): a `pre_main_hardening()` called
via `#[ctor::ctor]` that disables core dumps, disables ptrace attach (Linux + macOS), and removes
dangerous environment variables (`LD_PRELOAD`, `DYLD_*`).

**Env scrubbing / fd handling.** The launcher (`launcher.rs`) uses fd-binds where supported,
CLOEXEC/`close_range` discipline, `make_files_inheritable`, and chooses between a system bwrap and a
bundled bwrap (`bundled_bwrap.rs`). The inner helper (`linux_run_main.rs` `LinuxSandboxCommand`)
separates `sandbox-policy-cwd` from `command-cwd` so a symlinked alias of the workspace survives the
namespace, and forwards SIGHUP/SIGINT/SIGQUIT/SIGTERM to the child.

**innervate comparison.**

- **Confinement backend.** innervate's Landlock ruleset (`src/domain/confinement.rs`
  `ConfinementRules::from_policy`) grants read on `allowed_roots`, read-write only when not
  `read_only`, read-write on the runtime dir + run-scoped temp root, read+execute on the policy's
  executables and the loader dirs (`LOADER`), read on `/etc/ld.so.cache` + `/dev/urandom`, and
  read-write on `/dev/null` (for `Stdio::null()`). It is **filesystem + exec only**; network is
  explicitly out (D12). Applied **once at daemon start, before the tokio runtime** (D12).
- **Fs facade.** `src/facades/fs.rs` canonicalises then opens dirfd-relative via `cap_std::fs::Dir`
  (D8) — the same "check and open refer to the same object" discipline Codex gets from bwrap's
  mount namespace, achieved with cap-std instead of a new mount namespace.
- **Process supervisor.** `src/facades/process.rs`: argv-only (no shell), fresh process group
  (`process_group(0)`), scrubbed environment (`scrubbed_env()`), per-stream caps, rlimits
  (`setrlimit(RLIMIT_CPU/RLIMIT_AS)`), SIGTERM→SIGKILL group kill (`killpg`), drop-guard group
  kill. This covers most of what Codex's `process-hardening` + seccomp deny-set does for
  *process* shape, except the seccomp syscall deny-set and `PR_SET_NO_NEW_PRIVS`, which are
  kernel-level.
- **Egress.** `src/facades/network.rs` is the only outbound connection point (D11): parse
  narrowly, resolve itself, filter the union, pin one approved `SocketAddr`, no proxies, no
  redirects, streamed + capped body, canonical header allow-list.

**Real lesson vs different-but-valid choice.** The deep difference — per-command bwrap+seccomp vs
daemon-wide Landlock + container-as-boundary — is a *deployment-model* choice, and D37 clause 5
("one container = one service = one kernel domain; Landlock is daemon-wide") already decided it.
Codex's per-launch mount namespace is what a multi-workspace desktop needs; innervate's target is a
single service, so rebuilding a mount namespace per tool call would be over-engineering *and* would
fight D12's "applied once, before the runtime, no per-child `pre_exec`." Three genuine transferable
residues, in descending value:

1. **Protected metadata subpaths** — innervate has no equivalent of `.git`/`.codex`/`.aws`
   read-only-under-a-writable-root. A writable `allowed_root` that is a repo lets a tool rewrite
   hooks. **New later card** (fold into the confinement contract / D42 C3).
2. **`PR_SET_NO_NEW_PRIVS`** — one `prctl` that defeats setuid elevation in the child; cheap and
   not currently in innervate's supervisor. **Later-card note** on the Process facade / C3.
3. **seccomp network syscall filtering** — a *different-but-valid* choice; only worth adopting if
   innervate ever wants network confinement inside the daemon, which D12 forecloses and D37 assigns
   to the container. **No change** (record as out of scope under the current boundary).

---

## 3. Approval policy — attended vs unattended, and turning a decision into a rule

**Verified.** The full mode set is `untrusted` / `on-request` (alias `on-failure`) / `granular` /
`never` (§1 Layer B) — no `auto-edit`. The **unattended answer** is `AskForApproval::Never`:
failures return to the model, never escalate (`protocol.rs` enum doc; `core/src/session/mod.rs:4081`
returns the default/empty response without asking). `Granular` gives per-flow unattended control:
each of `sandbox_approval`, `rules`, `skill_approval`, `request_permissions`, `mcp_elicitations`
can be individually silenced so that category auto-rejects instead of prompting.

**How a decision becomes a rule.** Two persistence paths in `core/src/exec_policy.rs`:

- `append_amendment_and_update` — called with an `ExecPolicyAmendment` (a command prefix,
  `protocol/src/approvals.rs` `ExecPolicyAmendment`). It takes the update semaphore, then
  `blocking_append_allow_prefix_rule` (`execpolicy/src/amend.rs`) appends a
  `prefix_rule(pattern=[…], decision="allow")` line to the policy file: create dir, advisory file
  lock, read-whole-file, dedup the exact line, append `\n`-terminated. Then the in-memory
  `ArcSwap<Policy>` is updated (clone + `add_prefix_rule`) so the change applies to subsequent
  calls in the same process without a reload.
- `apply_network_rule_and_persist` — the same pattern for `NetworkPolicyAmendment` (host +
  `allow|deny`), which also pushes the allowed domain into the live `NetworkProxy`.

The wire decision that triggers this is `ReviewDecision::ApprovedExecpolicyAmendment`
(`protocol/src/protocol.rs:4743` `ReviewDecision` =
`Approved | ApprovedExecpolicyAmendment | ApprovedForSession | ApprovedMcpPolicyAmendment |
NetworkPolicyAmendment | Denied { rejection } | TimedOut | Abort`, **default `Denied`** at
`protocol.rs:4797`); the client-side spelling is `CommandExecutionApprovalDecision::AcceptWithExecpolicyAmendment`
(`item.rs:76`). `ApprovedForSession` is the *non-durable* session-scoped grant; only the
`*Amendment` variants persist. `sandbox_migration.rs` shows the one-shot hygiene operation: a
marker file in `codex_home` gates a migration that strips now-banned allow rules from older policy
files, so newer releases can retract a previously-granted rule.

**The rule language itself** (§1 Layer C) is the notable design: Starlark (so it reuses the Bazel
config parser), argv-*prefix* rules keyed by first token, `canonical_matching` (Unicode NFD +
case-fold) as an opt-in per rule, `match`/`not_match` inline examples validated at parse time, and
`host_executable(name, paths)` to bind a basename rule to exact host paths so a `PATH` shadow
cannot capture a rule for a different binary. The `Decision::PromptUser` variant is the explicit
"bypass the configured reviewer and require a human" escape, distinct from the model-or-policy
`Prompt`.

**innervate comparison.** D13 keeps standing answers **client-side** ("the daemon still asks for
every call … no per-run grant to hand out"); D41 books a durable **request/response** with
default-deny, expiry and reason; S24 adds the elicitation kind. Mapping:

- Codex `Never` ≈ innervate's non-TTY / `--non-interactive` fail-closed (D13) — same intent
  (no implicit yes), different vocabulary (Codex has it as a *policy tier*, innervate as a
  *transport condition*).
- Codex `ApprovedForSession` ≈ innervate `approved_for_run` (D13's standing answer).
- Codex `ApprovedExecpolicyAmendment`/`NetworkPolicyAmendment` (durable, host-persisted) has **no
  innervate equivalent** — and it is the one shape that *does not* violate D13, because the write
  lands in the host's own policy file, not in a daemon-side grant table. D13 forecloses daemon
  grants; it does **not** foreclose a *host-owned durable rule store* the host chooses to update in
  response to an approval.
- Codex `Granular(… per-flow switches …)` has no innervate equivalent either; innervate's approval
  is all-or-nothing per run (`require_approval`) plus the per-tool effect declaration. A granular
  tier is a candidate vocabulary, not an S18b requirement.

**Disposition.** The durable-rule idea is a **new later card** (host-owned allow/deny rule store,
written by the host on an approval answer, replayed as an override on later runs, same audit path
per D41 — never a daemon grant). The approval-mode tiers (`untrusted / on-request / granular /
never`) are a **wording note** for the threat-model page and a possible *later* envelope field,
**not** S18b: S18b's acceptance is the kinded envelope + default-deny, and Codex confirms that
`ApprovedExecpolicyAmendment` is an *additive outcome variant on the same request/response*, so
S18b should leave room for a `durable_rule` outcome later without a second protocol. No S18b
wording change required — a note in the card's review context.

---

## 4. Execution flow

**Verified.** The command path (in `core/src/exec_policy.rs` +
`core/src/session/turn.rs`/`world_state.rs`):

1. **Lowering / canonicalisation.** A shell command is lowered to command segments before rule
   lookup (`commands_for_exec_policy_for_platform`, using `parse_shell_lc_plain_commands` for
   `bash -lc`-style wrappers and a PowerShell-specific lowering for `-Command` bodies), so the
   policy sees the *inner* argv, not the wrapper spelling.
2. **Rule lookup.** `ExecPolicyManager` checks the segments against the `ArcSwap<Policy>` with
   `MatchOptions { resolve_host_executables: true }` and a **heuristics fallback** for unmatched
   commands (the dangerous-command classifier, `render_decision_for_unmatched_command_for_platform`).
   The decision is the `max` over matches.
3. **Gating.** `create_exec_approval_requirement_for_parsed_commands` maps the decision to
   `ExecApprovalRequirement`: `Forbidden { reason }` (with the dangerous-command match for the
   message), `NeedsHumanApproval` (`PromptUser`), `NeedsApproval { reason,
   proposed_execpolicy_amendment }` (`Prompt`), or `Skip { bypass_sandbox,
   proposed_execpolicy_amendment }` (`Allow`). `prompt_is_rejected_by_policy` folds `Never`/
   disallowed-granular back into `Forbidden` with a distinct reason. `Allow` sets `bypass_sandbox`
   **only** when *every* parsed segment is explicitly allowed by an execpolicy rule — an explicit
   allow can skip the sandbox entirely.
4. **Approval.** The `NeedsApproval` requirement becomes a guardian/user approval
   (`request_guardian_approval`); the `ReviewDecision` is default-deny and can amend policy
   (§3). A `BANNED_PREFIX_SUGGESTIONS` list (`exec_policy.rs`) forbids auto-allowing
   shell/interpreter prefixes (`bash`, `sh -c`, `python -c`, `node -e`, `sudo`, `rm`, `git`,
   `env`, …) — the "no shell-out by rule" backstop.
5. **Sandbox wrapping.** `SandboxManager::transform` (`sandboxing/src/manager.rs`) resolves the
   effective `PermissionProfile` (`effective_permission_profile`, adding runtime-readable paths and
   the MITM CA trust bundle), binds cwd/TMPDIR/HOME (`linux_policy.rs`), selects the backend
   (`SandboxSelection` → `SandboxType::None | LinuxSeccomp | MacosSeatbelt | WindowsRestrictedToken |
   WindowsMxc`), and produces the wrapped argv + env. `SandboxablePreference::{Auto, Require, Forbid}`
   and `SandboxOverride::{NoOverride, EscalatedSandboxWithRestrictions, BypassSandboxFirstAttempt}`
   let the controller modulate it.
6. **Execute + record.** The wrapped command runs; the result is a `CommandExecution` item
   (`ThreadItemPayload`); the approval request pointed at `thread_id`/`turn_id`/`item_id`
   (handoff 01 §2); output streams through `item/commandExecution/outputDelta`.

**innervate comparison.** innervate's sequence is `validate → authorise → approve → execute →
transform → audit` (`docs/reference.md`; D8/D13/R22). The shapes match end-to-end; the differences
are in vocabulary and placement:

- Codex canonicalises the **command** (argv lowering) where innervate canonicalises the
  **resource** (D8 path). Each is the thing its own tool surface can be wrong about.
- Codex's decision is a **4-way** (`allow | prompt | prompt-user | forbidden`); innervate's is
  **3-way** (`Allow | Deny | RequireApproval`). `prompt-user` (force a human, bypass the reviewer)
  and `forbidden` (hard block, no prompt) are distinctions innervate folds into `Deny { reason }`
  and `RequireApproval`. Not a gap at innervate's current surface; a vocabulary note.
- Codex's `allow` can **skip the sandbox**; innervate's confinement is daemon-wide and cannot be
  skipped per call (D12). Again the deployment-model difference (§2), not a defect.
- Codex's approval can **amend durable policy** (§3); innervate's cannot (D13). The one real gap,
  already dispositioned.
- Recording: both append-only; Codex as a canonical item, innervate as `SessionEntryKind`
  (`PolicyRecorded`, `PolicyDecision`, `ApprovalResolved`, …). Equivalent audit honesty.

**Disposition.** *No change* to S18b/S22; the 4-way decision and `prompt-user` are **vocabulary
notes** for the policy page, not cards.

---

## 5. Network controls

**Verified.** Egress in Codex's sandbox is **disabled by default** and re-enabled only through a
managed proxy with a destination policy:

- `NetworkSandboxPolicy::Restricted` is the default (`models.rs` default `PermissionProfile`);
  `SandboxPolicy::ReadOnly { network_access: false }` is the legacy spelling (`protocol.rs`).
- The seccomp filter denies the socket syscalls outright in `Restricted` mode (only `AF_UNIX`
  sockets) (§2).
- `BwrapNetworkMode::Isolated | ProxyOnly` unshares the network namespace; `tcp_namespace.rs`
  builds a private netns with a TUN, loopback, routes and a `127.0.0.53` DNS listener.
- The managed proxy (`network-proxy/README.md`) runs an HTTP proxy at `127.0.0.1:3128` and a SOCKS5
  proxy at `127.0.0.1:8081` (loopback-clamped by default; non-loopback binds must be opted in).
  Policy is a **domain allow/deny list**: exact hosts or scoped wildcards (`*.openai.com`,
  `**.openai.com`), the global `*` is rejected, **deny beats allow** when entries conflict
  (`network-policy-types/src/lib.rs` `NetworkDomainPermission` ordering `None < Allow < Deny`),
  and **local/private binding is rejected by default even for an allowlisted host** (hostnames that
  resolve to local/private IPs are still blocked; explicit local literals require opt-in). A
  `limited` mode adds HTTPS MITM (CA key in proxy memory, public CA bundle files handed to children)
  and MITM hooks (e.g. strip `authorization` on matching requests). Managed TCP provides transparent
  SOCKS5 routing for arbitrary TCP tools via the bundled TCP stack + TUN (`managed_tcp.rs`).
- `ExecPolicyNetworkRuleAmendment` (`core/src/network_policy_decision.rs`) turns an approval answer
  into a `network_rule(host, protocol, allow|deny)` that both persists and pushes into the live
  proxy's allowed-domain set.

**innervate comparison (D37 + D11).** D37 assigns the network boundary to the container ("the
container owns network, credentials, lifecycle and resource caps"); D11 makes `http.get` the only
egress and decides at connect time on a pinned address, refusing loopback/private/link-local/
`169.254.169.254`/CGNAT/ULA/unspecified/multicast/broadcast in the union, with no proxies, no
redirects, scheme allow-list and `allowed_hosts` (exact, case-insensitive). The two positions are
the same *principle* (fail closed, decide on the resolved target, no ambient proxy authority) at
two different *layers*: Codex moves it into a per-command proxy + seccomp; innervate moves it to
the deployment boundary + one narrow tool.

**Worth adopting?** Three items are genuinely interesting, none is a change:

1. **Scoped wildcard domain policy + deny-beats-allow + "reject local/private even if allowlisted".**
   innervate's `allowed_hosts` is exact-only with no deny list (D11 "exact, case-insensitive, no
   wildcards"). Codex's `*.example.com` + explicit deny + local-rejection-default is a richer
   vocabulary. D11 *deliberately* forecloses wildcards, so this is a **possible later refinement to
   D11**, not a correction — record, don't act.
2. **"Reject local/private even when allowlisted"** — innervate already implements this at connect
   time (D11 filters the union). **No change.**
3. **MITM limited mode + destination allow-lists as a proxy** — out of scope: D37 forecloses a
   proxy/media surface, and a MITM CA is a far larger trust surface than a single-service engine
   needs. **Out of scope.**

**Disposition.** *No change*; one *later-refinement note* on D11 (scoped wildcards + deny list)
recorded for the threat-model/network page. The container recipe's "no ambient proxy env vars" is
already D11's `no_proxy()`.

---

## 6. Security posture and threat-model language

**Verified.** `SECURITY.md` (repo root) is thin — Bugcrowd programme + a link to the external
"Agent approvals & security" doc; the threat model itself is **not in the repo** (the
`docs/sandbox.md` and `docs/execpolicy.md` files are stubs pointing at
`developers.openai.com`). The in-repo threat language lives in doc comments and code: fail-closed
managed network ("Managed-network sessions should remain fail-closed even for policies that would
normally grant full network access", `seccomp.rs`), the VM-socket/io_uring side-channel note
("VM sockets can reach host services outside the filesystem sandbox"), the protected-metadata
escalation rationale (`WritableRoot`), the WSL1/WSLg limitations, and the x32-syscall handling.
Known limitations read directly: WSL1 unsupported for bubblewrap (`WSL1_BWRAP_WARNING`), WSLg
duplicate-root masking required, io_uring/VSOCK side channels need their own deny rules, and the
`preserves_managed_requirements` check (`policy.rs`) exists to stop a *transported snapshot* from
weakening destination-managed rules.

**Statements for innervate's threat-model page (docs gate) — record, do not write the page:**

1. *Sandbox policy (what a process can access) and approval policy (when permission is required)
   are separate decisions with separate authority; conflating them turns a technical denial into an
   approval gap and vice versa.* (Already reflected in D8/D13; phrase it.)
2. *A writable root that contains agent metadata (`.git`, config, credential dirs) is a
   privilege-escalation path unless those subpaths are carved read-only — the "protected metadata
   under a writable root" rule.* (Codex `WritableRoot`; innervate gap per §2.)
3. *Network egress is decided at connect time on the resolved address, never on the URL string;
   the failure modes are DNS rebinding, ambient proxies, redirects, and local/private ranges
   (including link-local metadata endpoints).* (D11 already; phrase it.)
4. *An approval that can become a durable rule is a policy write, not a grant: host-persisted,
   audited, deduped, and fail-closed when the policy is absent.* (D13's no-daemon-grant + the new
   durable-rule card.)
5. *Ambient authority in the child (setuid via missing `no_new_privs`, `LD_PRELOAD`/`DYLD_*`,
   ptrace, core dumps) must be stripped before the child runs.* (innervate: D9 env scrub present;
   `PR_SET_NO_NEW_PRIVS` and ptrace are a later-card note.)
6. *A confinement backend that cannot be provided is reported honestly (`off`/`reduced`), never
   claimed; the host opts into the promise with `require_confinement`.* (D12/D42 already.)
7. *Out of scope for v1: multi-tenant isolation inside one daemon, WSL1, x32 ABI, and
   io_uring/VM-socket side channels — each needs its own tested backend before any claim.*

---

## 7. Disposition table

| # | Lesson (severity) | Disposition | Reference |
|---|---|---|---|
| H1 | Codex has a **three-way** authority split — sandbox policy (`PermissionProfile`), approval policy (`AskForApproval`), command rules (`execpolicy`) — where innervate has two (`Policy::authorize` + `ApprovalSource`); the missing authority is the command-shaped rule | **no change** to S18b (split already present); **new later card** (durable rule store, below) carries the command-rule idea; record vocabulary on the policy page | `models.rs:431`, `protocol.rs:1167`, `execpolicy-rules/src/policy.rs`; innervate `policy.rs:137/261`, `contracts/policy.rs` |
| H2 | `prompt`/`allow` can become a **durable, host-persisted rule** (`ApprovedExecpolicyAmendment` → append `prefix_rule` line, `ArcSwap` reload) — a policy write, not a daemon grant | **new later card** — host-owned allow/deny rule store updated by the host on an approval answer, replayed as an override on later runs, one audit path (honours D13 + D41); S18b note: leave room for a `durable_rule` outcome variant | `exec_policy.rs` `append_amendment_and_update`/`apply_network_rule_and_persist`, `amend.rs`; `protocol.rs:4743` `ReviewDecision`; D13/D41 |
| M1 | **Protected metadata subpaths** (`.git`/`.codex`/`.aws`) read-only under a writable root; innervate grants whole roots read-write with no carve-out | **new later card** (fold into the confinement contract / D42 C3); do not change S18b | `WritableRoot` (`protocol.rs`), `permissions.rs` `ProtectedMetadata`; innervate `confinement.rs::from_policy` |
| M2 | Approval-mode **tiers** (`untrusted / on-request / granular / never`), incl. per-flow granular switches and `Never` as the unattended answer | **no change** now; **wording note** on the threat-model page + a possible *later* envelope field; not S18b (its acceptance is the envelope, not tiers) | `protocol.rs:1167`, `mod.rs:4081`, `step_settings.rs:47`; D13/D41 |
| M3 | **`PR_SET_NO_NEW_PRIVS`** + seccomp syscall deny-set + strip `LD_PRELOAD`/`DYLD_*` in the child | **later-card note** on the Process facade / D42 C3 (env scrub already present via D9; `no_new_privs` + ptrace are the additions) | `seccomp.rs`, `process-hardening/README.md`; innervate `process.rs::scrubbed_env` |
| M4 | **Execution-flow vocabulary**: 4-way decision (`allow/prompt/prompt-user/forbidden`), `allow` can bypass the sandbox, `PromptUser` forces a human | **no change**; vocabulary note for the policy page (innervate's 3-way `Allow/Deny/RequireApproval` is sufficient at its surface; "skip sandbox" is foreclosed by D12) | `exec_policy.rs` `ExecApprovalRequirement`; `decision.rs`; D12 |
| M5 | **Command canonicalisation = argv lowering** (shell/PowerShell) before rule lookup; innervate canonicalises the resource instead | **no change** — each canonicalises the thing its own tool surface can get wrong (D8 path vs Codex argv); note only | `commands_for_exec_policy_for_platform`; D8 |
| L1 | **Network policy vocabulary**: scoped wildcard domains, deny-beats-allow, reject local/private even if allowlisted | **no change** now (D11 forecloses wildcards); *later-refinement note* on D11 for the network page | `network-policy-types/src/lib.rs`, `network-proxy/README.md`; D11 |
| L2 | MITM limited mode, transparent TCP, SOCKS5/HTTP proxies as the egress boundary | **out of scope** (D37: container owns the boundary; a MITM CA is a larger trust surface than needed) | `network-proxy/README.md`; D37 |
| — | `BANNED_PREFIX_SUGGESTIONS` (no auto-allow of `bash`, `python -c`, `sudo`, `rm`, `git`, …) | **no change** — innervate's D9 argv-only/no-shell already achieves the same by construction | `exec_policy.rs`; D9 |
| — | One-shot policy migration + `preserves_managed_requirements` (transport a snapshot without weakening managed rules) | **no change** — the analog is already D41's default-deny and D12's refusal-to-start; record as threat-model statement 7 | `sandbox_migration.rs`, `policy.rs` |

---

## 8. Verdict

**What innervate should actually learn.**

1. **Adopt the three-way vocabulary, not the two-way.** Codex's split of *sandbox policy /
   approval policy / command rules* is the cleanest expression of the authorisation problem seen in
   this repo so far. innervate's `PolicySnapshot` already separates the first two correctly
   (allowed roots / effect / approval are three fields of one snapshot, not one conflated
   decision); what it should remember is that the *command rule* — an argv-shaped allow/prompt/
   forbidden mapping — is the authority it is missing, and it is only safe to omit while the tool
   surface stays argv-only (D9). When S18b lets hosts register arbitrary typed `Tool`s, the
   question of "host tool T with resource R: allow silently, prompt, or forbid?" is answered by
   effect + resource, which is correct — the command rule is for *shell-shaped* capabilities, which
   D9 forecloses. Keep it out of the engine, but write it down.

2. **Book the durable-rule card.** The single genuinely new idea is Codex's
   `ApprovedExecpolicyAmendment`: an approval answer that the *host* turns into a durable
   allow/deny rule in the host's own policy store, replayed on later runs, on the same audit path
   as everything else. It does not violate D13 (the daemon still asks; the write is host-side) and
   it is the natural extension of D41's "durable request/response" to "durable answer → durable
   policy." Later card, after S18b/S24.

3. **Record the protected-metadata-subpath gap.** The one concrete filesystem lesson: innervate's
   Landlock ruleset has no read-only carve-out for `.git`/config/credential dirs under a writable
   root. This is a real escalation path worth a card in the portability lane (C3) or its own later
   card, not an S18b item.

4. **Confirm, don't copy, the rest.** The per-command bwrap+seccomp+proxy architecture is a
   different-but-valid deployment model that D12 + D37 already decide against; the transferable
   residues are the small hardening details (`no_new_privs`, ptrace/core-dump, protected subpaths)
   and the network-policy *vocabulary* (scoped wildcards + deny-beats-allow), both as notes, not
   changes. S18b, S19, S20, S22, S24 are unchanged; S18b gets a review-context note that a
   `durable_rule` outcome can be additive later.

**What was not read and why.** The macOS Seatbelt backend (`sandboxing/src/seatbelt*.rs`,
`seatbelt_*.sbpl`) and the Windows sandbox (`windows-sandbox-rs`, `windows-sandbox-service`,
`sandboxing/src/windows*.rs`, `windows_mxc.rs`) were skimmed only — D35/D42 make innervate
Linux/Unix-first and the portability lane treats non-Linux as honest reductions, so their internals
do not bear on this review. Within Linux, `managed_tcp_stack.rs`, `proxy_lifecycle.rs`,
`daemon_mounts.rs`, `fd_mount.rs`, `helper_mounts.rs` and the full `bwrap.rs` mount-planning body
were read at the interface/doc level rather than line-by-line (enough to place the mechanism, not
to audit the mount arithmetic). The guardian reviewer (`core/src/guardian*`) is an auto-review
product feature and was read only where it appears as the approval reviewer; it is out of scope per
D37. The external security docs (`developers.openai.com`) were not fetched — this repo's threat
language was read from in-tree doc comments, which is the part that is verifiable.

---

## Verified vs inferred

**Verified by reading (file/line evidence inline above):** `execpolicy-rules/src/{lib,decision,rule,policy}.rs`,
`execpolicy/src/{lib,parser,amend,execpolicycheck,sandbox_migration}.rs`,
`protocol/src/{protocol,models,permissions,approvals,sandbox,environment}.rs`,
`protocol/src/permissions/{enforcement,target,path_access,deny_read_validator}.rs` (head),
`sandboxing/src/{lib,manager,linux_policy,policy_transforms}.rs`,
`linux-sandbox/src/{bwrap,seccomp,tcp_namespace,managed_tcp,proxy_routing,linux_run_main,launcher}.rs`
(heads/docs), `process-hardening/README.md`, `network-policy-types/src/lib.rs`,
`network-proxy/README.md`, `core/src/{exec_policy,network_policy_decision}.rs`,
`core/src/session/{step_settings,mod,turn_context}.rs` (approval-policy resolution points),
`config/src/{config_toml,profile_toml,config_requirements}.rs` (field declarations), and
innervate's `docs/decisions.md` (D8, D9, D11, D12, D13, D37, D41, D42), `roadmap/ROADMAP.md`
(S18b–S24, portability lane C1–C10), `src/domain/{policy,approval,confinement}.rs`,
`src/contracts/policy.rs`, `src/facades/{fs,process,network}.rs`, and handoff 01's review
(`ReviewDecision`/`CommandExecutionApprovalDecision` identities).

**Inferred / not read line-by-line:** the mount-planning arithmetic in `bwrap.rs` and the
`mounts.rs`/`daemon_mounts.rs`/`fd_mount.rs` helpers; the managed TCP stack internals; the guardian
reviewer bodies; the Seatbelt and Windows-sandbox backends (skimmed). Where a claim rests on a
module doc or an enum doc rather than a traced execution path, it is phrased as "declared" /
"advertises" / "doc states".
