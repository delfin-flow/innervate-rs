# S11 — R25 resource budgets (bytes, subprocess CPU/memory)

Status: open
Date: 2026-12-28
Model: flash
Agent/Skill: developer
Project: /development/innervate
Source session: v4-pro (innervate, 2026-12-28)

## Task

Implement the two R25 budget axes that S9's D24 §7 **deleted** (they existed in `Budget` but were
never wired to config nor enforced). Re-add them properly:

1. **`max_bytes_in` / `max_bytes_out`** — provider I/O byte budget, cumulative per run, enforced at
   the **turn boundary** (the same point as `max_total_tokens`). Measure provider-agnostically at
   the loop level: bytes in = serialised outgoing messages; bytes out = emitted text + tool-argument
   bytes. A spent cap is a typed `budget_exceeded` terminal (exit 9) with detail
   `{ cap, limit, used }` and a `SpendLimit` session entry, mirroring S9.
2. **`max_subprocess_cpu_ms` / `max_subprocess_memory_bytes`** — rlimits applied in the process
   supervisor **before exec** (`RLIMIT_CPU` in whole seconds from ms; `RLIMIT_AS` for memory). A
   child that hits the limit is refused or terminated and reaped (the supervisor already does group
   kill on cancel/deadline — `src/facades/process.rs`).

Wire config → `Budget` → loop (bytes) and supervisor (rlimits). Keep the R20/D22 posture: budgets
are run-level terminals, never a result the model absorbs.

**Tests:** the red integration tests for S11 are in handoff `03` (written first). This note
implements S11 to make them green — do not write new tests here.

## Why this model

flash. Well-bounded; the byte budget mirrors S9's token/cost path and the rlimits extend the
existing process supervisor. No new architecture.

## Context gathered

- R25 (`docs/proposal.md`) promises "bytes in/out, subprocess CPU/memory where available". S9
  (D24 §7) deleted the zombie fields instead of implementing them; this card re-adds them.
- **Template for the byte budget** = S9's `max_total_tokens`/`max_cost_micros`: turn-boundary check
  before the next request, final-answer-turn exemption, `SpendLimit` session entry,
  `budget_exceeded` detail `{ cap, limit, used }`, and `budget_unenforceable` if a required
  measurement is missing. See `src/components/run_loop.rs` (S9 enforcement) and
  `tests/integration/src/provider/spend.test.ts` (scenarios 20–29).
- The process supervisor is `src/facades/process.rs` (argv-only, no shell; group kill on
  cancel/deadline; `nix` is already a dependency for signal). rlimits go in the pre-exec/setup
  before the child spawns.
- `Budget` struct: `src/domain/budget.rs` (fields removed in S9). `Limits`:
  `src/domain/config.rs`. Config loader: `src/facades/config.rs` (now strict, D27 — new keys must be
  added to the schema deliberately).
- **Tests (separate):** confirmation tests are not part of this note — they are written separately
  once the implementation lands (a scripted-server byte-budget fixture mirroring S9's spend
  scenarios; a subprocess rlimit case where a child exceeding a memory/CPU cap is terminated and
  reaped). Keep `just check` + `just integration` green (274 Rust / 112 TS baseline).

## Handoff to flash

1. Re-add the four fields to `Budget` + `Limits` + the strict config loader.
2. Enforce bytes at the turn boundary; apply rlimits in the supervisor before exec.
3. Add session/event surface. Commit `feat(budget): R25 resource budgets (S11)`.
