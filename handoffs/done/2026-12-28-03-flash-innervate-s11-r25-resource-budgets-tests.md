# S11 tests — R25 resource budgets (red-first integration tests)

Status: done
Date: 2026-12-28
Model: flash
Agent/Skill: developer
Project: /development/innervate
Source session: v4-pro (innervate, 2026-12-28)

## Task

Write **red** integration tests for S11 (R25 resource budgets), committed before the
implementation. Handoff `04` (the S11 implementation) makes them green. This mirrors how the
S8/S9 suites pinned the contract first.

Cover the two axes, both driven black-box against the built binary:

### 1. Byte budget — `max_bytes_in` / `max_bytes_out` (run-level, provider I/O)

New scripted-server scenarios + a `tests/integration/src/provider/bytes-budget.test.ts` suite,
mirroring `spend.test.ts` (scenarios 20–29).

- **Contract.** `max_bytes_out` = cumulative UTF-8 byte length of the model's emitted text deltas
  plus tool-argument JSON; `max_bytes_in` = cumulative byte length of the serialised request
  messages sent to the provider. Enforced at the **turn boundary** (before the next request);
  a spent cap ends the run as `run_failed` `budget_exceeded` (exit 9) with detail
  `{ cap: "max_bytes_out" | "max_bytes_in", limit, used }`, a `spend_limit` session entry, and no
  further provider request.
- **Assertions.** exit 9; error.code `budget_exceeded`; detail.cap exact; detail.limit exact;
  detail.used present and `>= limit` (and, for a single deterministic text turn, `used` equals the
  exact byte count of that turn's content); `journal().requests.length` shows the run stopped
  before the next turn; `replay` records the `spend_limit` entry and `budget_exceeded`.
- Cover both caps: a multi-turn chain that crosses `max_bytes_out`, and one that crosses
  `max_bytes_in` (the accumulated serialised messages grow each turn).

### 2. Subprocess rlimits — `max_subprocess_cpu_ms` / `max_subprocess_memory_bytes` (per tool)

Cases in the process suite (`tests/integration/src/process.test.ts` or a sibling), driving the real
`process.run` over the daemon with an executable allow-list (scrubbed PATH
`/usr/local/bin:/usr/bin:/bin`, use `/bin/sh`).

- **Contract.** These are per-subprocess rlimits applied before exec: `max_subprocess_cpu_ms` →
  `RLIMIT_CPU` (soft+hard, ms rounded **up** to whole seconds), `max_subprocess_memory_bytes` →
  `RLIMIT_AS` (soft+hard). A child that exceeds the limit is killed by the OS and reaped; the tool
  reports `tool_finished` with an error (`tool_failed`) whose kind names the limit
  (`subprocess_cpu_limit` / `subprocess_memory_limit`). This is a **tool-level** failure, not a
  run-level terminal — the run does not end with `budget_exceeded` (consistent with D18: a tool's
  own limit is `tool_failed`).
- **CPU case.** `max_subprocess_cpu_ms = 100`; `process.run` `sh -c 'while :; do :; done'` →
  child killed; `tool_finished` error kind `subprocess_cpu_limit`; the child is reaped (no orphan).
- **Memory case.** `max_subprocess_memory_bytes = 16 MiB`; `process.run` a fixture script that
  allocates past the limit (exponential shell-variable growth is deterministic enough) → child
  killed/aborts; `tool_finished` error kind `subprocess_memory_limit`; reaped.
- **Reaping assertion** follows the existing process-reaping pattern (no grandchild left running).

## Why this model

flash — writing tests, no design. The contract is fixed here and in the S11 card + handoff `04`;
these tests pin it so the implementation is checked against an independent spec.

## Context gathered

- **S11 contract:** roadmap card S11, handoff `04` (`handoffs/open/2026-12-28-04-…`), and R25 in
  `docs/proposal.md` ("bytes in/out, subprocess CPU/memory where available"). S9 (D24 §7) deleted
  the zombie fields; S11 re-adds them with real enforcement.
- **Template** for the byte-budget suite: `tests/integration/src/provider/spend.test.ts` — same
  scripted server, same `budget_exceeded` / `spend_limit` / replay shape. The scripted server
  (`tests/integration/server/{server,scenario}.ts`) already emits `text` and `tool_calls`; the byte
  budget needs only content, no `usage` chunk.
- **Strict config (D27):** the new `[limits]` keys (`max_bytes_in`, `max_bytes_out`,
  `max_subprocess_cpu_ms`, `max_subprocess_memory_bytes`) are **unknown keys today** — the strict
  loader rejects them with exit 3 until `04` adds them to the schema. So these tests are red as
  "exit 3 unknown key" first, then red as "no enforcement" once the keys exist but before the loop
  enforces them. Either red is acceptable; the point is the tests assert the final contract.
- **Process harness:** `tests/integration/src/process.test.ts` already drives `process.run` with an
  allow-list; reuse `startDaemon` + a config with `[limits]` + a policy allowing `/bin/sh`. The
  reaping check mirrors `tests/process_tools.rs`'s state-based (pidfd/FIFO) approach.
- **Gate baseline:** 274 Rust / 112 TS green. Commit these RED — that is expected.

## Handoff to flash

1. Add the byte-budget scenarios + `bytes-budget.test.ts` (scripted server), and the subprocess
   rlimit cases.
2. Run `just integration-llm` and the process suite; confirm each failure is for the **right
   reason** (exit 9 budget / tool_failed with the named limit / exit 3 unknown key pre-schema), not
   a harness error.
3. Commit red: `test(budget): S11 resource-budget integration tests (red until implementation)`.
   Do **not** implement the feature — that is handoff `04`.

## Result

Added the red-first S11 integration tests in commit
`test(budget): S11 resource-budget integration tests (red until implementation)`.

- `tests/integration/scenarios/{bytes-out-single,bytes-out-multi,bytes-in-cap}.json` +
  `tests/integration/src/provider/bytes-budget.test.ts`: three scripted-server cases pinning
  `max_bytes_out` (exact single-turn text + tool-args byte count, cumulative multi-turn) and
  `max_bytes_in` (accumulated serialised request messages), each asserting exit 9,
  `budget_exceeded` detail `{ cap, limit, used }`, the stop before the next request, and the
  `spend_limit` replay entry.
- `tests/integration/src/process.test.ts`: two daemon `process.run` cases with executable
  allow-lists (fixture shell scripts with published child + grandchild pids) pinning
  `max_subprocess_cpu_ms = 100` → `tool_failed`/`subprocess_cpu_limit` and
  `max_subprocess_memory_bytes = 16 MiB` → `tool_failed`/`subprocess_memory_limit`, tool-level
  (not run-level `budget_exceeded`) and reaped.
- Validation: `just integration-llm` shows 31 passed / the 3 new byte-budget tests failing for the
  right pre-schema reason (exit 3, unknown field `max_bytes_in`/`max_bytes_out`); the process
  suite shows 2 passed / the 2 new rlimit tests failing for the same right reason (exit 3,
  unknown fields `max_subprocess_cpu_ms`/`max_subprocess_memory_bytes`); `just hygiene` passes.
  No feature implementation was made.
- Output location: /development/innervate (test commit `85b8f47`), plus this note in
  `handoffs/done/`.

Usage: 1903814 tokens total; $0.073079
