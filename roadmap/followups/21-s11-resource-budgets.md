# S11 — R25 resource budgets (bytes in/out, subprocess CPU/memory)

## Delivered

- **Contract.** R25's four operational budgets re-added after S9's D24 §7 deletion:
  `max_bytes_in`, `max_bytes_out`, `max_subprocess_cpu_ms`, `max_subprocess_memory_bytes` — wired
  config → `Limits`/`ConfigOverrides` → `Budget` (strict schema, D27).
- **Byte budgets (`components/run_loop.rs`).** Cumulative, provider-agnostic: `max_bytes_out` =
  emitted text deltas + tool-argument JSON; `max_bytes_in` = serialised outgoing request messages.
  Enforced at the turn boundary before the next request (final-answer turn exempt), typed
  `budget_exceeded` (exit 9) detail `{ cap, limit, used }` plus a `SpendLimit` session entry.
- **Subprocess rlimits (`facades/process.rs`).** `RLIMIT_CPU` (ms rounded up to whole seconds) and
  `RLIMIT_AS` applied in `pre_exec` before exec; a tripped limit is a typed `tool_failed` with
  detail kind `subprocess_cpu_limit` / `subprocess_memory_limit`, group-killed and reaped (a
  tool-level failure per D18, not a run-level budget).
- **Tests (red-first, `85b8f47` before `21052cb`).** `provider/bytes-budget.test.ts` + three
  scenarios (`bytes-out-single`, `bytes-out-multi`, `bytes-in-cap`); two `process.test.ts` rlimit
  cases (CPU busy loop, 16 MiB memory cap).
- **Validation.** `just check` (274 Rust tests), `just panic-free`, `just integration` (26 files /
  128 tests) green.

## Decisions & deviations

- No new decision; the card and R25 were the contract.
- The implementation commit corrected two contradictory assertions in the red-first
  `process.test.ts` (a `pidExists(child)` check made after the child was already reaped → a valid
  published-pid check); the "gone/reaped" assertions stayed.

## Known issues

- None.

## Follow-up for next story

S12 — live provider smoke (OpenRouter free tier, opt-in `just live`); S13 — MCP edge adapter (R19).
