# S6b — Singleton containment: null objects first, a panicking singleton retired (R32/D17)

## Delivered

- **A diagnostics contract** (`contracts/diagnostics.rs` + `facades/diagnostics.rs`): one
  `Diagnostics::report(&Diagnostic { level, module, message, detail })`, implemented by
  `StderrDiagnostics` (the shipped sink, stderr only — R1 keeps stdout for the protocol) and
  `NullDiagnostics`. Registered like every other capability, never a global logger: the guard is
  handed its reporter, so a test asserts on what was reported without capturing a process stream.
- **Null objects are the registry default** (`components/null.rs`): twelve of them — clock, fs,
  process, network, confinement, provider, policy, transform, approval source, approval registry,
  session store, run service — with `NullSession` staying where it is. Every fallible method
  returns `capability_missing` naming the module (`{ module, kind: "null_object" }`); every
  infallible one fails closed (deny, expire, `unavailable`, nothing stored, the epoch instead of a
  plausible time, `RunFailed` for a run service). `boot.rs` registers each null **before** the real
  module, so `get` never answers "absent".
- **The guard** (`components/containment.rs`): `Guarded<C>` owns the slot
  (`RwLock<Arc<C>>`), the null object, the module name, the reporter and the roster. `call` (one
  fallible call), `value` (an infallible one with a fail-closed fallback), `contained` (an awaited
  future) and `poll_stream` (one stream poll) each run under `catch_unwind`; a panic reports an
  `error`, drops the instance, swaps the slot to the null object and returns `internal { module }`.
  `GuardedStream` wraps a stream so a mid-stream panic becomes the contract's terminal item.
  `ModuleStatus` is the small aggregate boot declares into and a guard retires into — the source of
  `runtime.status`.
- **Twelve thin adapters** (`components/guarded.rs`): `GuardedClock`, `GuardedFs`,
  `GuardedProcess`, `GuardedNetwork`, `GuardedConfinement`, `GuardedProvider`, `GuardedPolicy`,
  `GuardedTransform`, `GuardedApprovalSource`, `GuardedApprovalRegistry`, `GuardedSessionStore`,
  `GuardedRunService`. Boot hands the guarded `Arc` to the registry *and* to the components, so the
  slot — not the registry — is what a call site holds (a registry-level swap alone cannot reach the
  run loop's injected fields).
- **Boot rewritten** (`boot.rs`): one `module!` step per capability — null registered, real
  implementation constructed (a failure is reported, not fatal), guarded instance registered — and
  a `BootReport` value registered for `start` to log. Only a config-load failure remains a startup
  error here; a module that cannot construct (the file session store on a non-private path, the fs
  facade without its temp root) leaves its null object serving. `commands::start` reports every
  unavailable module through the diagnostics contract and serves.
- **`runtime.status` grows `modules: [{ name, healthy }]`** (additive; every existing key kept),
  and the human renderer prints an `unavailable` line per unhealthy module. The run loop needed no
  change: it already receives its collaborators as injected fields and now receives the guarded
  ones.
- **`panic = "unwind"`** recorded in `Cargo.toml` beside `[profile.release]`, with the D17 note
  that `abort` forfeits clause 3 (containment) while the gate and the null-object default stand.
- **Tests** (`tests/containment.rs`, 6 cases): a panicking provider retires after `internal` and a
  second run gets `capability_missing` without the double being re-invoked (a counter proves it); a
  mid-stream panic still ends the stream with an `internal` event after the deltas; a healthy run
  completes in parallel with a sibling module panicking; a panic inside `process.run` fails the run
  `internal` and the fixture's grandchild is still reaped (D9's drop guard runs during unwinding);
  a file session store rooted on a non-directory leaves the daemon serving with
  `session_store` reported unhealthy and the null store answering `capability_missing`; and
  `runtime.status` carries the roster beside the existing keys.
- **Docs.** `docs/reference.md` § Runtime and protocol (the roster, the boot report) and § Platform
  → **Module containment (D17, S6b)** (null objects first, the guard, retirement, the
  `panic = "unwind"` trade, residuals); § Session storage now says a refused directory degrades to
  the null store instead of refusing to start. `docs/decisions.md` D17 records "implemented in
  S6b". `AGENTS.md` gains the invariant.
- **Deviation, recorded.** The TS session suite asserted the old R21 outcome ("refuses to start
  when the state dir cannot be made private"). The case was rewritten to the D17 behaviour: the
  daemon starts, `tools`/`sessions`/`status` serve, `modules` names `session_store` unhealthy, the
  operator gets the stderr report, nothing is written through the symlink.
- **Validation.** `just check` green (fmt + clippy `-D warnings` + hygiene + 198 unit tests and
  every integration crate) and `just integration` green (8 files / 50 tests).
