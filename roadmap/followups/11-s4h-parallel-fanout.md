# S4h — Bounded parallel tool fan-out (R23)

## Delivered

- **A pure planner, no async.** `domain/concurrency.rs` defines `PlannedCall { index, effect,
  resource, idempotent }` and `plan(&[PlannedCall]) -> Vec<Wave>`, where `Wave` is
  `Concurrent(Vec<usize>) | Solo(usize)`. A call is eligible **iff** it is declared `ReadOnly`
  **and** `idempotent`; every other call is a barrier `Solo` wave. The planner emits maximal runs
  of consecutive eligible calls (read-vs-read of the same resource may share), so no read is ever
  adjacent to a barrier. An unrecognised future effect class falls into the non-eligible arm and is
  serialised — R23 says declared, not inferred. Unit tests cover same-resource reads, a write
  splitting runs, a non-idempotent read, a destructive call, the total ordered partition, and the
  empty batch.
- **Atomic batch admission.** `run_loop.rs` now canonicalises `canonical_resource`, records the
  `PolicyDecision` and resolves approvals for **every** call in declared order before any execution.
  A denial, an expired approval or an unresolvable resource fails the run with the first call still
  unexecuted — the fail-closed improvement the batch admits, and a deliberate change from the serial
  loop (where call 1 had already run when call 2 was denied). The whole batch's `max_tool_calls`
  headroom is checked up front too.
- **Wave execution with declared-order commit.** Per wave, `ToolStarted` is emitted at launch in
  declared order; a `tokio::sync::Semaphore` bounds in-flight work; `FuturesOrdered` yields results
  in declared order and the driver commits there — transform → `SessionEntryKind::ToolResult` →
  `messages.push(Message::tool_result)` → `ToolFinished` → `total_tool_calls += 1`. Nothing is
  emitted or appended from inside a concurrent future, so the event and session sequences are
  independent of completion order (and of the cap).
- **New budget knob.** `Budget::max_outstanding_calls` and `Limits::max_outstanding_calls` (plus the
  config loader's `[limits]` surface and `budget_from_limits`). `None` → default `4`
  (`DEFAULT_MAX_OUTSTANDING_CALLS`, clamped to `MAX_IN_FLIGHT_CALLS`), `Some(1)` → serial execution,
  `Some(0)` → a config error recorded as a `RunFailed`/`internal` with `kind: "config"` before
  anything else is recorded.
- **Failure and cancellation.** The first error **in commit order** ends the run: a policy denial
  keeps `policy_denied`, a tool failure keeps `tool_failed`, a cancellation keeps `cancelled`;
  remaining futures are dropped and the supervisor's drop guards reap their process groups (D9).
  One shared `CancellationToken`; `RunCancelled` is emitted once per run, never once per call; a
  permit wait is itself cancellable so a cancelled run never queues behind a running call.
- **Test-only witness tool.** `testsupport::BarrierTool` records `(call_id, in_flight)` under a
  `Mutex` and meets a shared `tokio::sync::Barrier`, with a bounded internal wait. Two calls prove
  overlap by *observation* (one entry sees `in_flight == 2`), never by elapsed time; with
  `max_outstanding_calls = 1` the bounded barrier times out and the run fails with only one entry
  ever seen. `testsupport::catalog` is now generic over `Tool` so the witness and `FakeTool` share
  one catalogue builder; `FakeTool::with_effect` and `FakePolicy::denying_tool` support the
  admission/barrier cases.
- **Run-loop tests** (`src/components/tests.rs`): independent reads overlap and commit in declared
  order; one outstanding call serialises the same script; a denial of a later call leaves the
  recorder empty (nothing executed, both decisions recorded); an error in a read wave never reaches
  the later write; an over-budget batch fails before executing; `Some(0)` is a config refusal; cap 1
  and cap 4 produce byte-identical event **and** session vectors; a pre-cancelled run emits exactly
  one `RunCancelled` and executes nothing.
- **Demo provider + TS suite.** The demo script gained `TOOLS <json array>` (`{"name", "arguments"}`
  entries, unique ids `demo-<index>-<name>`), documented in the module header and README.
  `tests/integration/src/run.test.ts` adds an NDJSON case asserting
  `tool_call_ready`/`tool_started`/`tool_finished` order and the declared call ids.
- **Docs:** `docs/decisions.md` **D15** (wave rule, atomic admission, declared-order commit,
  `max_outstanding_calls`, what it forecloses), `docs/reference.md` `[limits]` + a fan-out
  paragraph, `docs/index.md` decision map, README grammar.

## Decisions & deviations

- **Writes are `Solo` waves, not merely "not adjacent"**: the planner emits them as their own wave,
  which is the strongest form of "a write never runs beside another call" and keeps the wave list a
  total ordered partition.
- **`ToolStarted` is emitted at launch, before the permit is acquired.** This is the note's
  instruction and keeps launch order deterministic, but it *does* change the event sequence for a
  multi-call message relative to the pre-D15 serial interleaving (`start c1, finish c1, start c2…`
  becomes `start c1, start c2, finish c1, finish c2`). `Some(1)` therefore preserves serial
  *execution*, not the old event interleaving; determinism is asserted against the committed order,
  and the decision entry says so.
- **`max_outstanding_calls` uses the default `4` rather than unbounded** when unset — the default
  had to be a number the docs and tests can pin, and conservative is the fail-closed direction
  (R20/R23).
- **No planner change for resource identity beyond "reads may share"**: read-vs-read cannot
  conflict, so the resource is carried and echoed but does not further split a read run. That is the
  conservative reading of R23 and avoids inventing a per-resource lock that the loop does not need.

## Verification

- `just check` green: fmt, clippy `-D warnings`, hygiene, **205 Rust tests** (was 190): the 7 planner
  tests, the 8 run-loop concurrency/admission/determinism/budget tests, and every pre-existing
  suite unchanged.
- `just integration` green: TypeScript, 8 files / **50 tests** (was 49) — the new multi-call NDJSON
  order case against the demo provider.

## Known issues

- The deterministic event/session vectors are asserted in-process with the fixed `FakeClock`. A real
  wall clock makes session timestamps differ between two runs by construction; the *order* is still
  identical, and the docs describe determinism as order, not timing (D14).
- Waves are computed once per turn from the declared batch; a call that should be retried is a new
  turn, not a new wave. Nothing in R23 asks for retry scheduling.
- A failing call still leaves `ToolStarted` events for the later calls of its wave (they were
  launched). The session log records only committed results, so replay is unaffected.

## Hand-off to next story

S5 (reasoning-only experts) can now let independent expert calls share a wave: they are read-only
and idempotent, so they are planner-eligible, and their results commit in the parent's declared
order. Expert tools must not declare a write effect merely to force serialisation — the planner
schedules, policy still decides.
