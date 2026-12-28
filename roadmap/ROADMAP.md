# Roadmap

## Current state

The tool layer now has three real families. S4a delivered the narrow `fs.*` set (`fs.list`,
`fs.stat`, `fs.read`, `fs.write`, `fs.write_tmp`) over the `Fs` contract behind a dirfd-relative
`cap-std` facade, with canonicalise-then-authorise and snapshot-carried roots/byte caps. S4b added
the process-backed pair `process.run` (argv only, never a shell) and `git.read` (closed read-only
verb set) over the `Process` supervisor: executable allow-list, scrubbed environment (R21), capped
streams, a per-process deadline, and process-group termination on cancel (SIGTERM → SIGKILL →
reap), so a grandchild never outlives the call. S4c added `http.get` over the `Network` contract:
egress decided **at connect time** — resolve, refuse the union of answers that includes any
loopback/private/link-local/metadata/CGNAT/ULA address, then pin the approved address; no
redirects, no proxies, a canonical header allow-list, a streamed body cap, and snapshot-carried
host/cleartext/byte/timeout rules. S4d added the kernel boundary: a Landlock `Confinement` contract
applied by the daemon before the async runtime exists, derived from the policy snapshot, reported
honestly (`confined` / `partial` / `unavailable` / `off` with the negotiated ABI), degrading to an
unconfined-but-declared daemon when the host only prefers confinement and failing closed when the
policy requires it (D12). S4e added the real provider: the `genai` adapter behind
`--features provider-genai`, mapping its stream onto the five neutral provider events with the
contract-owned accumulator (fragments dispatch only at the provider's turn/stop signal, R22),
`Option` usage counters plus opaque provider details, cancellation as `cancelled`, and per-request
model selection (D10/R31) including the no-tools request the expert capability will compose. The
demo provider stays the default; a plain build still needs no key, no network and no provider
dependency tree. S4f gave the approval path a human interface (D13): the request now carries the
canonical resource and the effect class, the attached client renders it and answers `y` / `a`
(standing, for the rest of the run) / `n`, a client that cannot ask (`--json`, a pipe,
`--non-interactive`) fails closed with exit 6, and every resolution — human, standing,
`--auto-approve` or expired — is appended to the session log as `ApprovalResolved`. S4g made
sessions durable (R26/D14): a second contract, `SessionStore`, opens the append-only log of **one
run** (`$XDG_STATE_HOME/innervate/sessions/<run_id>.ndjson`, `0600` in a `0700` directory, the run id
validated before it becomes a filename), memory stays the default, `sessions` is the union of the
live registry and the recorded runs (so a run survives a restart), and `replay <run_id>` re-emits the
recorded entries in append order from the file alone — no provider, no tools, no clock — with the
docs saying plainly that it reproduces event order, not real timing or races. The log records the
policy snapshot a run authorises against (`PolicyRecorded`) beside each decision and its resolution.
S4h added the bounded fan-out (R23/D15): a pure wave planner (`domain/concurrency.rs`) puts only
declared read-only, idempotent calls in a shared wave, a whole batch is admitted — canonicalised,
authorised and approved — before the first execution, a `Semaphore` bounds in-flight work at
`max_outstanding_calls` (default 4), and `FuturesOrdered` commits transform/`ToolResult`/
`ToolFinished` in declared order, so the event and session sequences are identical at every cap.
The gate is green on both suites — `just check` (fmt, clippy `-D warnings`, hygiene, 205 Rust tests,
including the R30 security fixture families, the S4d kernel-refusal cases, the adapter's
accumulator/mapping/cancellation tests, the approval parser/audit cases, the session store's
modes/round-trip/crash-tail/corrupt-log tests, and S4h's planner, witness, admission, determinism
and budget cases) and `just integration` (TypeScript, 8 files / 50 tests).

S4 was too large for one focused run and was decomposed into S4a–S4h, one card per coherent
capability (each carries its own hand-off note).

S5 completed the capability list (D10/R31): a `[[expert]]` table in `config.toml` now publishes a
reasoning-only `expert.<name>` tool whose whole execution is **one `ModelRequest` with an empty
tool catalogue** on the profile's provider/model — no tools, no recursion (depth one by
construction), no persisted conversation, no nested run loop. The charter and a mandatory
"Not for:" clause are the published description, `material` over the profile cap is refused rather
than shortened, and the answer is cut at `max_output_bytes` with `truncated`. The call is
policy-gated by tool name like any other, declares the honest read-only/credential-bearing/
not-idempotent effect, and its provider usage is lifted out of a reserved `$meta` envelope into
`ToolResult.meta` and rolled into the parent's usage totals (new **D16**), so delegated spend is
never omitted and never shown to the model. Delegation remains a **linear pass of the work item**:
an expert may return a work order the parent acts on (or re-delegates), never a sub-sub-agent tree.
The gate is green — `just check` (fmt, clippy `-D warnings`, hygiene, **233 Rust tests**) and
`just integration` (8 files / **50 tests**).

The two D17/R32 cards are delivered. **S6a** made strictness mechanical: a crate-level lint gate
(no `unwrap`/`expect`/`panic!`/`todo!`/`unimplemented!` in production code), `just panic-free` as
its human-readable twin, and the remaining production sites removed. **S6b** then contained the
residual class at the singleton boundary: a diagnostics contract (stderr, injected — never a global
logger), a null object registered for every contract type *first* so no call site checks presence, a
guard per module that reports a panic, drops the instance and swaps the slot to the null object
(`internal { module }` once, `capability_missing` afterwards — retired until restart, never retried),
guarding of stream polls as well as calls, a `BootReport` that lets the daemon serve when a module
could not be constructed, and a `modules: [{ name, healthy }]` roster in `runtime.status`. A panic
inside `process.run` still reaps its process group (D9's drop guard runs during unwinding), which is
the composition guarantee the two decisions were for: the containment composes with reaping instead
of bypassing it. `panic = "unwind"` is recorded in `Cargo.toml` beside the profile, with the note
that `abort` forfeits containment. The gate is green — `just check` (fmt, clippy `-D warnings`,
hygiene, **198 unit tests** plus every integration crate) and `just integration` (8 files /
**50 tests**).

## Story cards

| Status | Story | Deliverables | Acceptance |
|---|---|---|---|
| ✅ | S1 — Provider spike | ADOPT/OWN verdict for the provider path | report stem `2026-12-01-01-…`; D6 updated |
| ✅ | S2 — Initialize the repo | JigsawFlow shape, contracts, boot, run loop + fake provider, hygiene guard | `just check` green; first commit is the whole shape (R7); log `01`–`02` |
| ✅ | S3 — CLI surface + socket + TS suite | `--start`/client split, versioned socket protocol, single-instance guard, `tests/integration` pnpm package | `just check` + `just integration` green; log `03` |
| ✅ | S4a — `fs.*` tools + `Fs` facade + policy roots/limits | file tools behind dirfd access, canonicalise-then-authorise, byte/entry caps | R11–R15, R20; R30 fs fixtures |
| ✅ | S4b — `process.run` + `git.read` + process supervisor | argv-only (no shell), executable allow-list, group kill on cancel, capped streams | R16, R23; grandchild reaping test |
| ✅ | S4c — `http.get` + network facade | connect-time egress (pinned address, no proxies, no redirects), body cap | R18; R30 network fixtures |
| ✅ | S4d — Landlock confinement | kernel ruleset at the resource boundary, honest ABI probe, fail closed | R15; docs + decision entry |
| ✅ | S4e — `genai` provider adapter | `--features provider-genai`, contract-owned accumulator, usage/opaque details, per-request model selection, no-tools request | D6, R10, R21, R22, R25, R31 |
| ✅ | S4f — Approval CLI | interactive y/a/n over the socket, canonical resource + effect in the request, non-TTY/`--json`/`--non-interactive` fail closed, audited `--auto-approve`, `SessionEntryKind::ApprovalResolved` | R1, R20, R26; TS approval cases + Rust parser/audit tests (D13) |
| ✅ | S4g — File sessions + replay | NDJSON append-only log per run, restart-visible `sessions`, `replay <run_id>`, `PolicyRecorded` snapshot entry | R26; scrub + mode + crash-tail/corrupt tests (D14) |
| ✅ | S4h — Bounded parallel tool fan-out | independent read-only calls concurrently, declared-order commit, semaphore cap, approvals resolved before fan-out | R23; determinism + budget tests |
| ✅ | S5 — Reasoning-only experts (D10) | `[[expert]]` config → `expert.<name>` tools over one empty-catalogue `ModelRequest`, typed model selection, mandatory "Not for:" charter, capped/refused I/O, `$meta` usage roll-up | R31; no-tools / no-recursion / statelessness tests (D16) |
| ✅ | S6a — No panic points in production paths | crate-level lint gate (`cfg_attr(not(test), deny(unwrap_used, expect_used, panic, todo, unimplemented))`), the remaining production sites, saturating counters | R32; sweep returns zero |
| ✅ | S6b — Singleton containment | null objects registered first (no presence checks), per-module guard that logs + retires a panicking singleton to its null object, `BootReport`, `runtime.status` module list | R32/D17; app survives a module panic |
| ✅ | S6c — Boot lifecycle (construct → register → run, lazy init) | minimal construction (no side effects), lazy first-access init, single pre-run confinement step, config read once | JigsawFlow §3.3/§5; side-effect-free construction test |
| ✅ | S8 — Provider operational constraints (rate limits, quotas, retry-after) | classify provider-signalled limits (`429`, `402 in_flight_budget_exhausted`, `Retry-After`) as a recoverable provider state, not an `internal` terminal; honour the provider's pacing/retry guidance in the loop | provider limit fixture in the scripted server; no run-fatal termination on a recoverable limit; session log records the wait |
| ✅ | S9 — Host-side spend limits (token and price budgets) | host-configured `max_total_tokens` and `max_cost_micros` caps enforced against provider-reported usage at the turn boundary, with a host-owned per-model price table (integer micro-units, no floats); a spent cap is a typed terminal, never `internal`; resolve or remove the declared-but-unenforced budget fields | scripted-server usage fixture stops a run mid-cursor on the token cap and on the cost cap; missing usage under a set cap fails closed; session log records totals and the cap; `just check` and `just integration` green |
| ✅ | S10a — Production readiness: surfaces + strict config + `-p` | `cli`/`demo` feature split (D25/D26), strict config (D27), `-p` one-shot, production-readiness integration tests (strict config, `-p`, feature split) | `just check` + `just integration` green on all three binary builds; engine build omits serve/demo; `-p` runs with no daemon; unknown key → exit 3 |
| ⬜ | S10b — Production readiness: CI + docs | CI workflow on push (R29); README/quick-start with a real-provider + `[pricing]` example; roadmap/docs cleanup (S7 card + followup log, current-state rewrite, follow-up drift) | CI runs the full gate on push; README quick-start reflects the engine + surfaces model; roadmap has no S7 gap and fresh counts |
| ⬜ | S11 — R25 resource budgets (bytes, subprocess CPU/memory) | `max_bytes_in`/`max_bytes_out` enforced at the turn boundary; `max_subprocess_cpu_ms`/`max_subprocess_memory_bytes` as rlimits in the process supervisor; typed `budget_exceeded` terminal + session entries | scripted-server byte-budget fixture stops the run before the next request; a subprocess under a memory/CPU rlimit is refused or terminated and reaped; `just check` + `just integration` green |
| ⬜ | S12 — Live provider smoke (OpenRouter free tier) | opt-in `just live` target gated on a key, never part of `just check`/`just integration`; happy path + real usage counters + a spend-cap exercise against a `:free` model | skips (not fails) without a key; exit 0 and provider-reported usage on a real endpoint; spend cap behaves against real usage |
| ⬜ | S13 — MCP edge adapter (R19) | feature-gated MCP server (publish registered tools) and client (consume external tools) over `rmcp`; the loop stays MCP-agnostic (it only knows `Tool`); stdio integration test in the TS suite | a scripted MCP round-trip passes; MCP lifecycle never shapes run state; `just check` + `just integration` green |

## Follow-ups

Project continuity logs live in `roadmap/followups/` (one per completed story). Model handoff notes
are a separate, private artifact referenced by stem only.

| Log | Story |
|---|---|
| `01-s1-provider-spike.md` | S1 — provider spike verdict (ADOPT `genai`, contract owns the accumulator) |
| `02-s2-initialize-repo.md` | S2 — the JigsawFlow shape and the deferred scope boundary (D7) |
| `03-s3-cli-socket-ts-suite.md` | S3 — process model, wire protocol, approvals over the socket, TS suite |
| `04-s4a-fs-tools.md` | S4a — the `fs.*` family, the dirfd-relative facade, the policy roots/limits |
| `05-s4b-process-git-tools.md` | S4b — the `Process` supervisor, `process.run`/`git.read`, group termination |
| `06-s4c-http-tool.md` | S4c — the `Network` facade, connect-time egress, `http.get` |
| `07-s4d-landlock.md` | S4d — the `Confinement` contract, the Landlock ruleset, the application point (D12) |
| `08-s4e-genai-adapter.md` | S4e — the `genai` adapter, the completion boundary, per-request model selection (D6/R31) |
| `09-s4f-approval-cli.md` | S4f — the approval CLI, the client-side standing answer, the audited resolution (D13) |
| `10-s4g-file-sessions.md` | S4g — the append-only per-run log, the split `Session`/`SessionStore` contract, replay honesty (D14) |
| `11-s4h-parallel-fanout.md` | S4h — the pure wave planner, atomic batch admission, declared-order commit, `max_outstanding_calls` (D15) |
| `12-s5-experts.md` | S5 — the expert profile, the one-request tool, the mandatory "Not for:" charter, the `$meta` usage roll-up (D10/R31, D16) |
| `13-s6a-no-panic-gate.md` | S6a — the crate-level panic lint gate, `just panic-free`, the remaining production sites, saturating counters (R32/D17) |
| `14-s6b-module-containment.md` | S6b — the diagnostics contract, null objects as the registry default, the per-module guard (retire, never retry), `BootReport`, the `modules` roster in `runtime.status` (R32/D17) |
| `15-s6c-boot-phases.md` | S6c — construct → register → run, lazy first-access init (session dir, temp root), the single pre-run confinement step, config read once (JigsawFlow §3.3/§5) |
| `16-s8-provider-limits.md` | S8 — provider limits as a recoverable state, `provider_limited`/exit 10, bounded cancellable wait, session/event records (D23) |
| `17-s9-spend-limits.md` | S9 — host-side token/cost caps at the turn boundary, host-owned integer pricing, `spend_limit`/`budget_unenforceable` (D24) |

The S4f–S5 model notes ran in order (stems):
`…-06-flash-innervate-s4f-approval-cli` (delivered),
`…-07-flash-innervate-s4g-file-sessions` (delivered),
`…-08-flash-innervate-s4h-parallel-fanout` (delivered),
`…-09-flash-innervate-s5-experts` (delivered).

No model note is queued for the delivered set. Queued now (stems, run order):
`2026-12-01-10-flash-innervate-s6a-no-panic-gate` (S6a — delivered),
`2026-12-01-11-flash-innervate-s6b-module-containment` (S6b — delivered),
`2026-12-01-12-flash-innervate-s6c-boot-phases` (S6c — delivered; boot lifecycle: construct →
register → run with lazy init).

## Test coverage

`tests/integration` (pnpm + Vitest, black-box against the built binary) now covers every capability
family end to end — **22 files / 112 tests**: cli, daemon lifecycle, run/streaming, protocol,
protocol edges (truncated body, unknown method, attach beyond the end, seq contiguity, concurrent
runs, frame boundary), approvals, fs, process/reaping, `tools --policy-profile`, budgets and
deadlines, experts, tools over the daemon, cancellation semantics, session depth (replay with tool
records, corrupt tail vs middle) and configuration precedence, plus the agentic-loop provider-limit and spend-limit scenarios. The Rust side stays the contract lock
(**275 tests**).

Findings from writing that suite, all fixed in the same change:

- **`run_deadline_ms` was not enforced** — the budget carried it and the loop ignored it. Now
  checked at the turn boundary, on the provider stream and as a cap on each tool call; a run
  deadline reports `budget_exceeded`, a tool's own deadline `tool_failed`.
- **`budget_exceeded` mapped to exit 1 (internal)** — a host-set limit looked like a fault. Exit 9
  now (D18, R1 amended).
- **`max_outstanding_calls = 0` was a run-time internal error**, not a config error; it is refused
  when the config is read (exit 3).
- **A boundary without `allowed_roots` exited 1**; a policy that cannot be turned into a ruleset is
  a config error (exit 3).
- **`replay … | head` panicked on EPIPE** — stdout rendering now handles a closed pipe (D17).

## Observability (D19)

A client now names the runtime it reached — `target instance <id> at <socket>` on stderr, plus
`socket:` in `status` — and the daemon logs one operator line per request and per run terminal
through the diagnostics contract. Single-instance remains scoped to the runtime directory (D1/R4):
two runtimes under different `XDG_RUNTIME_DIR` values are still possible, and that is the seam the
black-box suite and embedders use. Discovery/named instances remain foreclosed; a future
multi-instance feature is its own decision.

## Agentic-loop suite (S7, delivered)

`tests/integration/{server,scenarios,src/provider}` — a scripted OpenAI-compatible server (SSE with
fragmented tool-call arguments, reasoning deltas, usage, injected failures) driving the **real**
`genai` adapter over `provider_base_url`. Twelve scenarios, four suites, 13 tests; run with
run by `just integration` (which builds the feature binary in its own target dir, so nothing is
skipped); `just integration-llm` is the focused loop over that seam. Each fixture is
sandboxed — `allowed_roots` pinned, `confinement = "landlock"` asserted `confined`, network and exec
denied — and scenario 12 proves the sandbox by attempting an escape.

The suite found three product defects, all fixed: genai's synthetic `call_{index}` for continuation
fragments split one streamed call into two buffers (introduced a slot-id map); a failed run recorded
no terminal outcome (D21); a provider transport failure was classified `tool_failed` instead of
`internal` (D21).

**R20 amended (D22):** a refused call is now a typed result the model sees (`tool_finished` whose
output carries `{ error: { code, … } }`) and the run continues; cancellation and the host's budgets
stay run-level terminals. Scenarios 5, 6 and 12 assert the agentic behaviour as originally written.

## Provider operational limits (delivered — S8)

**Observation (2026-12-15).** Running an agent over OpenRouter (model `openai/gpt-6.3-astra`)
the provider refused a request with HTTP 402:

```json
{"message":"This request would exceed your available credits given your current in-flight requests. Retry after in-flight requests settle, or add credits.",
 "code":402,
 "metadata":{"reason":"in_flight_budget_exhausted","limit_source":"openrouter_in_flight_budget",
   "remedy_hint":"Retry after your in-flight requests settle (see the Retry-After header). Adding credits raises your in-flight budget, up to a capped ceiling."},
 "headers":{"Retry-After":"120"}}
```

Account balance was $20 and unchanged; 42 requests had cost $5.41. The limit is an account
**in-flight budget** tied to the balance, not the fee — a large max-thinking request reserves a
large share, and concurrent in-flight requests exhaust it. `Retry-After: 120` is the provider's
instruction to wait. The client running the agent (pi.dev, whose `retry.maxAgentDelayMs` cap was
60s) surfaced the error instead of waiting it out.

**Gap.** A provider's own pacing requirement is an operational constraint, not an internal
fault. Today the adapter has no notion of it: a provider transport failure is classified
terminal `internal` (D21), and there is no handling of rate limits (`429`), quota/budget
refusals (`402`), `Retry-After`, or any provider-signalled recoverable state. The runtime treats
the provider's narrow limits as if they were breakage, so a recoverable pacing signal kills the
run.

**Card (proposed).** S8 — provider operational constraints:

- classify provider-signalled limits (HTTP 429; 402 with a quota/budget reason such as
  `in_flight_budget_exhausted`; provider-specific equivalents) as a distinct recoverable
  provider state — not an `internal` terminal;
- honour the provider's retry guidance (`Retry-After`, with a bounded, observable wait) in the
  loop, under a host-configured retry budget/deadline so a limit cannot loop forever;
- record the limit and the wait in the session log and expose it to the client clearly (why the
  run paused, how long), keeping the provider's raw metadata opaque;
- terminate only when the provider says the condition is not recoverable, or the retry budget is
  spent.

**Acceptance:** a scripted-server fixture returns `429`/`402` + `Retry-After` and the run
recovers after the wait (not `internal`); an exhausted retry budget terminates cleanly; the
session log records the limit and the wait; `just check` and `just integration` green.

**Delivered.** `ErrorCode::ProviderLimited` / exit 10 (D23), `[limits] provider_retry_budget_ms`
(default 0), a `provider_limited` run event and session entry, and a bounded cancellable wait in
the loop. The genai adapter classifies 429 and recoverable 402 bodies (`in_flight_budget_exhausted`)
with `Retry-After`/`retry-after-ms` (1000 ms fallback), keeps the raw payload opaque, and pulls the
first stream event so a lazy HTTP refusal surfaces as the contract's `Err` path. The scripted
server's seven S8 scenarios cover recovery, unrecoverable 402, exhausted/shared budgets,
cancellation during the wait, and 5xx staying `internal`.

## Host-side spend limits (delivered — S9)

**Observation.** The `[limits]` block bounds turns, tool calls, fan-out and wall time, but not
spend. A run's `Usage` totals are collected per turn and rolled up on the run event (R25), yet
nothing compares them to a ceiling: an agent can run until the wall clock or turn count allows,
however many tokens that costs. The provider's own refusal (S8) is not a substitute — it arrives
only after the money is spent, and an in-flight budget or rate limit says nothing about the
account's remaining balance.

**What the endpoints give us.** The OpenAI-compatible streaming protocol reports token counts in
the stream's terminal usage chunk (`stream_options.include_usage`), which the `genai` adapter
already captures (`capture_usage(true)` → the `Usage` on the provider's `End` event: input,
output, reasoning, cache read/write). OpenRouter additionally reports a cost figure in its usage
payload; DeepSeek and plain OpenAI do not. So **tokens are provider-reported; price is
host-owned** — a per-model table in config, not something to trust the provider to hand over.

**Gap.** No token cap and no cost cap exist. Separately, `Budget` declares `max_bytes_in`,
`max_bytes_out`, `max_subprocess_cpu_ms` and `max_subprocess_memory_bytes` that are referenced
nowhere in the loop: a limit a host can set and nothing enforces is worse than no field at all.

**Card (proposed).** S9 — host-side spend limits:

- add `max_total_tokens` (input + output + reasoning, cumulative for the run) and
  `max_cost_micros` to `[limits]`; enforce both at the **turn boundary** against accumulated
  provider-reported usage — a turn already in flight may overshoot, and the run stops before the
  next request, never mid-stream;
- add a host-owned price table, keyed by provider + model (`input`, `output`, `cache_read`,
  `cache_write` per million tokens, integer micro-units); cost accumulation is integer-only and
  deterministic; a model named by a run or an `[[expert]]` that has no price entry fails closed
  when a cost cap is configured;
- missing usage under a set cap fails closed (`budget_unenforceable` or a typed refusal), never
  silently bypasses the cap — a provider that reports no usage cannot be trusted with a spend
  limit;
- a spent cap terminates the run with a typed budget outcome naming which cap was hit, records
  the run's usage totals and the cap in the run event and the session log, and keeps the
  existing R20 fail-closed posture (cancellation and host budgets stay run-level terminals);
- resolve the zombie `Budget` fields: enforce them (bytes in/out and subprocess CPU/memory are
  real resource axes) or delete them — no declared-but-unenforced limit survives this card.

**Acceptance:** a scripted-server fixture reports usage over several turns; a run with
`max_total_tokens` set stops before the request that would exceed it and ends in the typed budget
terminal (not `internal`); a run with `max_cost_micros` set stops on the host-owned price table;
a provider that reports no usage under a set cap fails closed; the session log records the usage
totals, the cap and the terminal; the price arithmetic has a determinism test; `just check` and
`just integration` green.

**Delivered.** `[limits] max_total_tokens` and `max_cost_micros` enforced at the turn boundary
against provider-reported usage, with the host-owned `[pricing."<provider>"."<model>"]` table
(integer micro-units, u128 ceiling arithmetic, no floats), startup pricing completeness for the
boot and expert models, `ErrorCode::BudgetUnenforceable`/`budget_unenforceable` (exit 9) for
missing/incomplete usage, `SpendLimit` session entries and `budget_exceeded` detail
`{ cap, limit, used, usage }`. The zombie `Budget` fields were deleted. The scripted server's S9
scenarios 20–29 cover token/cost caps, reasoning and cache pricing, final-turn exemption,
cumulative spend, missing/incomplete usage counters, token-before-cost ordering, and startup
pricing refusals.

## Known issues

- None open. (`tests/process_tools.rs::cancelling_a_run_reaps_the_grandchild` was made state-based:
  the fixture publishes its pid over a FIFO rendezvous and the test waits on a pidfd, so neither
  the publication nor the reaping depends on a polling window. The same treatment applies to the
  grandchild fixtures in `src/facades/process.rs` and `tests/containment.rs`.)
