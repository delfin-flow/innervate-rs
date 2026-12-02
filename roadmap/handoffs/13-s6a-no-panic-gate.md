# S6a — No panic points in production paths (R32/D17)

## Delivered

- **The gate.** `src/lib.rs` and `src/main.rs` carry
  `#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used, clippy::panic,
  clippy::todo, clippy::unimplemented))]`, with a comment naming D17/R32. `not(test)` keeps the
  testing idiom available inside unit-test modules; integration tests are separate crates and
  unaffected. A crate-level attribute (rather than `[lints.clippy]`) is required precisely because
  the Cargo table would also deny the lints in unit-test modules.
- **The gate bites, verified.** A temporary `let _ = Some(1).unwrap();` in a production module made
  `cargo clippy --all-targets --all-features` fail with
  `error: used 'unwrap()' on an 'Option' value` at that line; the probe was then removed.
- **The sweep.** `just panic-free` greps `src/` with the audit's awk shape — stop at each file's
  `#[cfg(test)] mod tests`, skip `src/components/tests.rs`, skip comment lines — and exits non-zero
  if anything is printed. It currently prints
  `panic-free: no production unwrap/expect/panic sites`.
- **Every audited site removed.**
  - `facades/network.rs` — the resolved-address set is no longer indexed: `addresses.first().copied()
    .ok_or_else(|| ToolFailed { kind: "dns_no_addresses" })?` yields the pinned address; the
    previous explicit empty check folds into it (same error, same code).
  - `facades/random.rs` — the time+pid fallback fills `buf` through `zip`, so `hex(n)` is safe for
    any `n` (previously `buf[..8]` panicked for `n < 8`).
  - `facades/process.rs` — both `Stdio::piped()` handles are taken with
    `ok_or_else(internal { kind: "process_stdio" })` instead of `expect`.
  - `facades/session_file.rs` — the append handle is obtained with `let Some(file) = handle.as_mut()
    else { … }`: a missing handle reports `internal { kind: "session_handle_missing" }` and keeps
    the entry in `unrecorded` (the same fail-open-to-memory path as a failed append).
  - `components/run_loop.rs` — collection stores `(ToolCall, Arc<dyn Tool>)`, so admission and
    dispatch reuse the tool resolved at validation; the `expect("validated during collection")`
    re-lookup is gone. An unknown tool id is still `capability_missing` at collection.
  - `components/accumulator.rs` — an id in `order` with no buffered call is
    `internal { reason: "accumulator_id_not_buffered", call_id }`, never a crash.
  - `main.rs` — a failed tokio runtime build returns `CliError::internal(...).report()` (exit 3,
    message on stderr, R1) instead of unwinding.
  - `components/runtime.rs` — the SIGTERM handler is installed in a `match`; a failure is reported
    on stderr (the diagnostics contract arrives in S6b) and the task keeps waiting on SIGINT, so the
    socket-owning task is never silently dead.
  - Saturating counters: `Emitter::seq`, `total_tool_calls`, `turns` (and the `RunOutcome` copy),
    `approval_seq`, and the client's `next_id`.
- **Deviation, recorded.** `indexing_slicing` / `arithmetic_side_effects` are **not** at `warn` in
  the crate attributes: an attribute-level `warn` overrides the gate's CLI
  `-A clippy::…` (verified on a minimal crate), so the project's `-D warnings` would turn the 24
  known-safe restriction hits into gate failures. They stay allow-by-default; raising them needs its
  own card (the sites would then need reasoned `#[allow]`s).
- **Docs.** `docs/reference.md` § Platform → **Panic policy (R32/D17)**: the gate, the sweep, the
  typed-error/`saturating_add` rules, and the residual panics that cannot be removed (allocation
  failure, stack exhaustion, panic-while-panicking, panic in `Drop` during unwinding). The claim is
  "no known panic points and a mechanical gate", never "panic-freedom".
- **Validation.** `just check` green (fmt + clippy `-D warnings` + hygiene + 233 Rust tests) and
  `just integration` green (8 files / 50 tests). No test was touched to satisfy the gate.
