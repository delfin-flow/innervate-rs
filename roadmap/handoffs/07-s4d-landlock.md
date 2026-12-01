# S4d — Landlock confinement at the resource boundary

## Delivered

- **`domain/confinement.rs` (pure).** The vocabulary and the boundary-as-data:
  `ConfinementMode { Off, Landlock }` (the configured backend), `ConfinementState { Off, Confined,
  Partial, Unavailable }` (what the kernel actually did), `ConfinementStatus { mode, state, abi,
  detail }` (what the host is told, serialised straight onto the wire), and
  `ConfinementRules { required, read, read_write, system_read, loader, system_write, executables }`.
  `ConfinementRules::from_policy(snapshot, runtime_dir, temp_root, required)` derives the rules from
  the host-owned snapshot: `allowed_roots` becomes `read` when the run is `read_only` and
  `read_write` otherwise; the daemon's runtime directory (socket + lock, R3/R4) and the run-scoped
  temp root (`fs.write_tmp`) are always read-write; the loader directories and `/dev/null` are the
  two things child processes need that the policy never names. `allowed_roots` is **mandatory** —
  absent or empty is a refusal (`confinement_without_roots`), not "confine to everything" — and a
  relative root is refused (`confinement_relative_root`). `effective_mode` makes a policy's
  `require_confinement` override an `off` setting, and `confinement_error` shapes one typed error
  (`internal` + `kind: "confinement…"`) instead of a second taxonomy.
- **`contracts/confinement.rs` (R7).** `Confinement { apply(&rules) -> Result<ConfinementStatus>,
  status() -> ConfinementStatus }`. One contract, one implementation; no component imports the
  Landlock facade's concrete type.
- **`facades/confinement.rs` — the only Landlock touch.** `LandlockConfinement` builds a ruleset
  best-effort (`AccessFs::from_all(ABI::V1) | Refer | Truncate` handled), adds one path rule per
  granted path through `path_beneath_rules` (which narrows a file's access to the file-compatible
  rights), applies `restrict_self`, and maps the result: `FullyEnforced` → `Confined`,
  `PartiallyEnforced` → `Partial` with a detail, `NotEnforced` → `Err(confinement_required_
  unavailable)` when the policy requires it, else `Unavailable` with a message that says the daemon
  is **not** confined. The negotiated ABI comes from `RestrictionStatus.landlock`. No `unwrap` on
  the kernel path: every failure is a typed `Error` with a `confinement` detail. The ruleset is
  built exactly once per daemon; the backend also exposes `status()`, and a failed application
  leaves the reported state at `Off` (never a stale "confined").
- **Rules learned from the kernel, not from assumptions.** The first cut granted `Execute` on the
  allow-listed executable and read-only access to the loader directories, and `process.run` failed
  with `EACCES` on `execve`. Two kernel conditions were missing: `execve` also requires
  **`ReadFile`** on the executable, and the kernel checks **`Execute` on the ELF interpreter**, so
  the loader directories need read *and* execute. `Stdio::null()` (the supervisor's stdin default)
  opens `/dev/null` `O_RDWR`, so `/dev/null` needs read **and write**. All three are in the ruleset
  and documented; the observation is in D12.
- **Application point (`main.rs` → `commands::start::prepare`).** Landlock confines the calling
  thread and everything it creates afterwards; the daemon becomes multi-threaded when `main` builds
  the tokio runtime. So confinement is applied **before** the runtime exists, on the single startup
  thread, and every worker thread and every tool child inherits the domain. `prepare` also loads
  config and policy there and hands them to `serve` as a `DaemonSetup`, because a confined daemon
  cannot re-read a config file outside its roots; `--start` and `start` share the same path
  (`dispatch::run(cli, daemon)` refuses a daemon start without a setup rather than silently
  skipping confinement). Per-child application is not used: `Command::pre_exec` is `unsafe`, and a
  forked child inherits the parent's domain anyway.
- **Wiring (`boot.rs`, `components/runtime.rs`).** `LandlockConfinement` is constructed in `boot` and
  registered as `Arc<dyn Confinement>`; the runtime holds it and adds a `confinement` object to
  `runtime.status` and `tools.list`, so a host can see whether the kernel is confining the daemon.
  `innervate status` renders it (`confinement: confined (landlock abi v6)`).
- **Config and policy (R13/R21).** `AppConfig` gains `confinement: ConfinementMode` (file key
  `confinement = "off" | "landlock"`, default `off`) with `INNERVATE_CONFINEMENT` as its env layer,
  resolved through the existing `ConfigOverrides` precedence (`flag > env > file > default`; no CLI
  flag exists for it yet). `PolicySnapshot` gains `require_confinement: bool` (default false).
- **Verification.** `just check` green (fmt, clippy `-D warnings`, hygiene, 154 Rust tests) and
  `just integration` green (TypeScript, 7 files / 34 tests). New coverage: the pure rules builder
  (read vs read-write by `read_only`, runtime/temp paths, missing and relative roots, the
  `require_confinement` override, the status wire shape), the facade's missing-path refusal before
  any syscall, `tests/confinement.rs` with **the kernel refusing an escape** (the test binary is
  re-executed as the confined probe: it writes and reads inside the allowed root, then opens a path
  outside every root with plain `std::fs` and asserts `PermissionDenied` — skipped with an explicit
  message, never silently, when Landlock is absent), **the confined daemon serving the socket**
  (handshake, `runtime.status` reporting `confined` + the ABI, `tools.list`, `runtime.stop`, clean
  exit, socket unlinked), and **required confinement failing closed** (a policy with
  `require_confinement` and no `allowed_roots` exits non-zero, names `allowed_roots`, and never
  binds the socket). Observed on the reference machine: kernel 6.12.115, Landlock in the LSM list,
  ABI **v6**. Manual verification beyond the suite: under confinement `fs.write`/`fs.read` inside
  the allowed root succeed, `process.run git --version` succeeds with `allowed_executables = ["git"]`,
  an executable outside the allow-list is still a policy denial, an `fs.read` outside the roots is
  still a policy denial, and the confined daemon serves `status`/`stop`.

## Decisions & deviations

- **Daemon-side self-restriction, not per-child.** The hand-off asked for a decision; D12 records it:
  applying it after the runtime exists would confine one worker thread (Landlock `all_threads()` is
  ABI v8, this kernel is v6), which is a guarantee that holds only sometimes and would therefore be
  a lie in `runtime.status`; per-child would need `unsafe` and add no coverage.
- **The config is loaded once.** The hand-off said "wire it in `boot.rs` at the point where the
  runtime starts (after the socket bind, before serving runs)". Given the per-thread semantics, that
  point cannot be after the async runtime exists, so the applied-at-start work moved into
  `main`/`prepare` (before the socket bind), which also removed the second config read that
  confinement would have denied. The socket bind itself stays in `serve`, unchanged.
- **`confinement = "landlock"` is a preference; `require_confinement` is the demand.** On a kernel
  without the LSM the daemon serves unconfined and reports `unavailable` (stderr and the wire);
  a policy that requires confinement fails the start instead. This is the "degrade honestly" /
  "fail closed when the policy demands it" split the note asked for.
- **`Execute` implies `ReadFile`, and the interpreter needs `Execute`.** Not a deviation, but a fact
  worth writing down: the ruleset is only useful if a confined daemon can still run the tools the
  policy allows, and the kernel's conditions are stricter than the naive rule.
- **`landlock` 0.4 is a safe front end.** It provides `Ruleset::default()`, `PathBeneath` rules and
  `restrict_self()` with a compatibility report; no `unsafe` was added and the crate-level
  `unsafe_code = "deny"` was not relaxed. The ABI probe is derived from `RestrictionStatus` rather
  than a direct `landlock_create_ruleset` call, which would have needed `unsafe`.

## Known issues

- The boundary is fixed at daemon start: all runs served by one daemon share it (`allowed_roots`
  and `allowed_executables` are per-daemon under confinement, per-run only in the loop).
- No network confinement: Landlock's TCP rights (ABI v4+) are not requested; `http.get`'s
  connect-time egress decision remains the authority (R18).
- `Partial` is accepted when a policy requires confinement: the layer is enforced but the kernel
  controls fewer rights than requested. It is reported, not hidden; a future ABI-specific check
  could make `partial` a refusal when `require_confinement` is set.
- A confined daemon cannot read `/proc` (`/proc/stat`, `/proc/self/cgroup`): tokio's worker-count
  detection falls back harmlessly. `/proc` is deliberately not granted.
- An allow-listed executable that cannot be resolved on the daemon's `PATH` is skipped, so the
  spawn fails closed at the tool (a clear `spawn_failed`), not at start.
- Confinement on a kernel that supports it only in a restricted configuration (LSM disabled at
  boot) is reported as `unavailable`, the same as an absent feature: the message names both causes.

## Hand-off to next story

S4e (`genai` adapter) is independent: it adds a provider behind the existing `Provider` contract and
`--features provider-genai`; the confinement facade is untouched by it. What later cards may want
from S4d: Landlock's network rights for `http.get` (ABI v4+), and a per-run confinement mode if
hosts need different roots without restarting the daemon — both are extensions of
`ConfinementRules`, not changes to the application point, which is load-bearing (`all_threads()` is
newer than the supported kernels).
