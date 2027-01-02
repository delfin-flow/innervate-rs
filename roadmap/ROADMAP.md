# Roadmap

## Current state

The v1 engine surface is complete and the production-readiness work has landed through **S15**.
The capability layer (S4a–S4h) ships `fs.*` over a dirfd-relative `cap-std` facade
(canonicalise-then-authorise, snapshot-carried roots/byte caps); `process.run`/`git.read` over the
`Process` supervisor (argv only, executable allow-list, scrubbed environment, capped streams,
deadline, process-group termination and reaping); `http.get` over the `Network` contract
(connect-time egress, pinned address, no redirects/proxies, header allow-list, streamed body cap);
kernel confinement (Landlock before the async runtime, honest report, fail closed when required,
D12); the `genai` provider adapter behind `--features provider-genai` (contract-owned accumulator,
`Option` usage plus opaque details, cancellation, per-request model selection, D10/R31);
interactive approvals (y/a/n, fail-closed non-TTY, every resolution audited, D13); durable file
sessions and replay (append-only per-run NDJSON, D14); and bounded parallel fan-out (pure wave
planner, atomic batch admission, declared-order commit, `max_outstanding_calls`, D15). S5 added
reasoning-only `expert.<name>` tools — one no-tools `ModelRequest`, depth one by construction,
`$meta` usage roll-up (D16/R31).

The containment and lifecycle cards are delivered. **S6a** made strictness mechanical: a crate-level
lint gate, `just panic-free` as its human-readable twin, and the remaining production panic sites
removed. **S6b** contained the residual class at the singleton boundary: a diagnostics contract,
null objects registered first, a per-module guard that logs, retires a panicking singleton to its
null object (never retries), guarded stream polls, `BootReport`, and the `modules` roster in
`runtime.status` (D17/R32). **S6c** made construction side-effect free with lazy first-access init,
one pre-run confinement step and config read once. **S7** added the scripted OpenAI-compatible
server driving the real `genai` adapter over `provider_base_url` (12 sandboxed scenarios;
D20–D22), **S8** made provider limits a recoverable state with a bounded cancellable wait
(`provider_limited`/exit 10, D23), and **S9** added host-side token/cost caps at the turn boundary
with integer host-owned pricing (`spend_limit`/`budget_unenforceable`, D24). **S10a** split the
crate into engine plus opt-in surfaces (`cli`/`demo`/`provider-genai`, default features empty,
D25/D26), made config strict (`deny_unknown_fields`, D27), and added `-p` one-shot; **S10b** added
the CI workflow running the full gate on push/PR and cleaned up the roadmap and docs. **S11**
re-added and enforced R25's resource budgets — cumulative byte caps at the turn boundary and
subprocess CPU/memory rlimits in the process supervisor. **S12** added the opt-in live provider
smoke (`just integration-live`, OpenRouter free tier, skipped without a key); **S13** added the feature-gated
MCP edge adapter (`mcp` + `rmcp`: import `[[mcp_server]]` tools as `mcp.<server>.<tool>`, export
via `innervate mcp serve`, loop unchanged, D28); **S14** added per-run model/provider/effort
selection across crate, daemon and CLI (`Effort`, `provider_effort`, `--model`/`--provider`/`--effort`,
`runs.start` params, effective-model pricing/audit, D29); **S15** added long conversations — an
engine-owned session transcript (`ConversationStore` memory/file, `--session`/`session_id`,
`session_busy`, per-run model/effort switch, D30). **S16** added `config init`/`config validate`,
a CLI mirror for every config option (CLI > env > file > default, D31) and the `cli` →
`provider-genai` implication (D32). **S17** added the model fallback chain (D33):
`provider_fallback_models` config + a repeatable `--fallback-model` mirror/per-run override,
`runs.start`/`RunRequest` `fallback_models`, a pre-event provider-turn failure advancing to the
next model and retrying the same turn (no wait, retry budget only on the last model), with a
`provider_fallback` event + session entry and pricing completeness for every chain model.

**S18a** delivered the embedding-seam prerequisites (D38–D40): declared per-model context windows,
the switchable `ContextPolicy` seam (engine prune default + crate host hook), a typed
`context_window_exceeded` (exit 11) before dispatch and a `context_policy` audit entry; per-turn
`TurnUsage` session entries (OTel GenAI shape + price estimate); the system prompt as a per-run
field (single System message at the front, never in the stored transcript, legacy transcripts
normalised on write); and the config/CLI-mirror surface (`context_policy`, `[context_windows]`,
`--context-policy`, `--context-window`, `config init`/`validate`). Next work is **S18b** — the
embedding seam public API and non-interactive approvals (`reviews/plan.md` Focus 1, D41); the
container recipe and docs gate follow S18b. The **portability lane (D42)** is queued after S18b:
the core is OS-free and executor-agnostic, with ESP32-class embedded and browser/WASM as the two
stress targets.

The gate is green — `just check` (fmt, clippy `-D warnings`, hygiene, **354 Rust tests** with
`cli,demo,mcp`), `just panic-free`, and `just integration` (TypeScript, 36 files / **196 tests**;
the opt-in live suite is excluded).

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
| ✅ | S7 — Agentic-loop suite (scripted local model server) | scripted OpenAI-compatible SSE server driving the real `genai` adapter over `provider_base_url`; 12 sandboxed scenarios (loop, recovery, runtime, sandbox) under `tests/integration/{server,scenarios,src/provider}`; fragment call-id fix, failed-run terminal record and provider failure as `internal` (D21); refused calls as model-visible typed results (R20 amended, D22); design archived under `docs/research/agentic-loop-e2e` | `just integration` runs the provider suites against the feature binary (no skip); scenario 12 proves the Landlock sandbox; `just check` + `just integration` green |
| ✅ | S8 — Provider operational constraints (rate limits, quotas, retry-after) | classify provider-signalled limits (`429`, `402 in_flight_budget_exhausted`, `Retry-After`) as a recoverable provider state, not an `internal` terminal; honour the provider's pacing/retry guidance in the loop | provider limit fixture in the scripted server; no run-fatal termination on a recoverable limit; session log records the wait |
| ✅ | S9 — Host-side spend limits (token and price budgets) | host-configured `max_total_tokens` and `max_cost_micros` caps enforced against provider-reported usage at the turn boundary, with a host-owned per-model price table (integer micro-units, no floats); a spent cap is a typed terminal, never `internal`; resolve or remove the declared-but-unenforced budget fields | scripted-server usage fixture stops a run mid-cursor on the token cap and on the cost cap; missing usage under a set cap fails closed; session log records totals and the cap; `just check` and `just integration` green |
| ✅ | S10a — Production readiness: surfaces + strict config + `-p` | `cli`/`demo` feature split (D25/D26), strict config (D27), `-p` one-shot, production-readiness integration tests (strict config, `-p`, feature split) | `just check` + `just integration` green on all three binary builds; engine build omits serve/demo; `-p` runs with no daemon; unknown key → exit 3 |
| ✅ | S10b — Production readiness: CI + docs | CI workflow on push/PR (R29, `cargo-nextest`); README/quick-start with a real-provider + `[pricing]` example; roadmap/docs cleanup (S7 card + followup log, current-state rewrite, follow-up drift) | CI runs the full gate on push; README quick-start reflects the engine + surfaces model; roadmap has no S7 gap and fresh counts |
| ✅ | S11 — R25 resource budgets (bytes, subprocess CPU/memory) | `max_bytes_in`/`max_bytes_out` enforced at the turn boundary; `max_subprocess_cpu_ms`/`max_subprocess_memory_bytes` as rlimits in the process supervisor; typed `budget_exceeded` terminal + session entries | scripted-server byte-budget fixture stops the run before the next request; a subprocess under a memory/CPU rlimit is refused or terminated and reaped; `just check` + `just integration` green |
| ✅ | S12 — Live provider smoke (OpenRouter free tier) | opt-in `just integration-live` target gated on a key, never part of `just check`/`just integration`; happy path + real usage counters + a spend-cap exercise against a `:free` model | skips (not fails) without a key; exit 0 and provider-reported usage on a real endpoint; spend cap behaves against real usage |
| ✅ | S13 — MCP edge adapter (R19) | feature-gated MCP server (publish registered tools) and client (consume external tools) over `rmcp`; the loop stays MCP-agnostic (it only knows `Tool`); stdio integration test in the TS suite | a scripted MCP round-trip passes; MCP lifecycle never shapes run state; `just check` + `just integration` green |
| ✅ | S14 — Per-run model, provider and effort selection | `Effort` type + `provider_effort` config; `--config` on `-p`; `--model`/`--provider`/`--effort` on `-p` and `run`; `runs.start` params; crate `RunRequest` overrides; adapter `reasoning_effort`; pricing + audit against the effective selection (D29) | `-p --model`/`--effort` and daemon `run --model`/`--effort` record the effective selection in `ProviderSelected`; override pricing uses the effective model's rates; unknown effort → exit 2; `--provider` without `--model` → exit 2; unknown provider → `capability_missing`; `just check` + `just integration` green |
| ✅ | S15 — Long conversations (session transcript) | `ConversationStore` contract (memory + file), `RunRequest.session_id`, loop load/append/save, `--session` on `-p`/`run`, daemon `session_id` + `session_busy`, model/effort switch per run (D30) | two runs on one session carry the transcript (`replay` shows the history); failed run leaves it unchanged; memory store refused for `-p --session`; malformed id → exit 2; concurrent same-session run → `session_busy`; `just check` + `just integration` green |
| ✅ | S16 — `config` subcommand + CLI mirrors every config option + provider feature | `config init` (commented valid example) and `config validate` (strict + consistency + referenced policy + pricing completeness); CLI config layer over env/file for every option (scalar flags, JSON structured flags for pricing/experts/mcp servers); `AppConfig::validate` (genai needs a model, demo refuses a model); `start`/`-p` boot from CLI flags with no config file; client commands refuse config-mirror flags (D31); `cli` implies `provider-genai`, `build-integration` drops the separate provider binary (D32) | zero-config `-p --provider genai --model …` reaches the credential check (exit 3) not the demo provider; `config init` → `config validate` exit 0; unknown key / genai-without-model / demo-with-model / pricing gap / bad policy path → exit 3 naming it; CLI --max-turns overrides the file; `cargo build --features cli` has the real adapter; `just check` + `just integration` green |
| ✅ | S18a — Engine prerequisites for the embedding seam (D38, D39, D40) | declared per-model context window + `ContextPolicy` seam (engine-default prune + host-supplied hook, switchable, host wins) + typed `context_window_exceeded` before dispatch + context-policy session entry; per-turn `TurnUsage` session entry (OTel GenAI shape, priced estimate); system prompt as a per-run field (stripped from the saved transcript, existing transcripts normalised on next write); config surface with CLI mirrors per D31 and `config init`/`validate` | scripted-server scenario: an over-window run stops typed **before** any provider request; a prune scenario shows the reduction and the policy entry in `replay`; two runs on one session with a resent system message carry exactly one system message and a stable prefix; replay reconstructs per-turn usage and cache-hit ratio; `just check` + `just integration` green |
| ⬜ | S18b — Embedding seam: curated public API, host tools, non-interactive approvals (D41 + the 2027-01-01 embedding-API prior-art review; must not expose `tokio`/`std` OS types — D42) | host-facing public API — host-registered typed `Tool`s, per-run `PolicySnapshot`, run entry, events, errors; curated public surface (D36 L3: internal modules `boot`/`components`/`facades`/`registry` private, re-exports from contracts/domain, a public run-entry constructor with sensible defaults, conformance-suite imports re-pointed); durable **host-request/answer envelope** (call-keyed id, async answer, expiry, reason, default-deny, one audit path) whose **first kind is approval** — a later elicitation kind and a later `durable_rule` outcome variant are additive, not a second protocol (Codex's `ApprovedExecpolicyAmendment` is the precedent); coexists with the existing CLI/socket protocol; domain-tool example host with a zero-key scripted provider | domain-tool example host (not shell/filesystem): allowed call, denied call returned to the model as a typed result with the run continuing, budget stop, approval answered non-interactively and refused on expiry, `replay` excerpt; `just check` + `just integration` green |
| ✅ | S17 — Model fallback chain (D33) | `provider_fallback_models` config + `--fallback-model` mirror/per-run override + `runs.start` `fallback_models` + `RunRequest.fallback_models`; loop advances to the next model on a pre-event provider-turn failure (same turn, no wait), `provider_fallback` event + session entry, retry budget only on the last model, pricing completeness for every chain model | a 429/500/402-quota failure on a tool turn switches to the fallback model, retries the same turn and the run finishes; exhausted chain ends `provider_limited`; pricing uses the switched model; replay records the switch; config/CLI validation errors exit 3/2; `just check` + `just integration` green |
| ⬜ | S19 — Fitted output cap to the remaining window (later card; confirmed by pi upstream `clampMaxTokensToContext` and Codex) | `genai` adapter sets a per-request `max_tokens` sized to `window − prompt estimate − headway` (minimum 1 024), using the provider-reported usage anchor where present; the D38 guard stays the typed terminal and still prunes first | a scripted-server turn with a window smaller than the default output cap finishes normally instead of `context_window_exceeded`; a prompt that cannot fit after pruning still ends typed before dispatch; `just check` + `just integration` green |
| ⬜ | S20 — Superseded tool-result pruning in the default context policy (later card; Codex's `compact_retained_tool_outputs` is the same strategy) | extend the engine `PruneContextPolicy`: elide an earlier tool result superseded by a later result on the same resource (typed marker, deterministic, pre-LLM) before age-based pruning runs | a scripted session reading the same file twice keeps only the latest result with a supersession marker; replay shows the policy entry; `just check` + `just integration` green |
| ⬜ | S21 — Mid-run control: pause gate + steering queue at a batch/turn boundary (later card; corroborated by Codex `turn/steer` + pi upstream steering hooks) | pause polled at the loop's two existing boundaries (before the model call, before tool dispatch) without terminating; steering messages queued by the host and injected at a batch boundary (`ToolCallReady` stays the only dispatch point); **first-class turn boundaries and item identity** in the event vocabulary — `turn_start`/`turn_end` plus an item id on deltas/lifecycle so a host can resume, re-render and diff an in-flight run, and a turn status that distinguishes interrupted from failed (Codex thread/turn/item model) | a paused run parks and resumes; a steering message lands between tool batches and appears in the transcript; cancel still unwinds a parked run with a turn status of interrupted (not failed); every delta names its turn/item id; `just check` + `just integration` green |
| ⬜ | S22 — stdio JSON-RPC run protocol (later card; Codex app-server shape) | a thin stdio transport over `RunService` with **bidirectional JSON-RPC over newline-delimited frames**: client requests (`run.start`, `run.cancel`, `approval.respond`, …), notifications (events, `seq`-ordered), and **server-initiated requests** (a durable host-request/answer pair — approval first, elicitation later) that suspend the turn until the client answers; ids both ways; the same request/response semantics as the Unix socket, not a second one-way wire; the terminal result event fires at run settle, not at command acceptance (pi nuance) | a non-Rust host drives a run over stdio, answers a server-initiated approval request and refuses on expiry, and cancels, in the TS suite; `just check` + `just integration` green |
| ⬜ | S23 — Session ops: fork/branch (through a turn), resume interrupted turn, archive/delete, export (later card; Codex thread ops) | host-facing session operations over `ConversationStore` / session store: fork/branch to a new id **truncatable through a turn** (`last_turn_id`/`before_turn_id`-style), resume a committed transcript after an interrupted run (naming the turn/item it resumes from), archive/delete as distinct from fork, export | fork (including fork-truncate) produces an independent transcript; resume continues from the last committed state; archive/delete leave the transcript recoverable; export round-trips; `just check` + `just integration` green |
| ⬜ | S24 — Elicitation kind over the host-request envelope (later card) | a model-initiated host question as an additive kind on the S18b envelope (form/url modes, accept/decline/cancel as ACP phrases it; same id, expiry, default-deny and audit path). MCP's stateless `input_required` + resend-with-`requestState` flow stays in the MCP edge adapter, not in the engine envelope (pi `pi-mcp` nuance) | a scripted run asks the host a structured question, the answer reaches the model; decline/cancel/expiry end as a typed result, not an implicit yes; `just check` + `just integration` green |
| ⬜ | S25 — Durable host-owned rule store (later card; Codex `ApprovedExecpolicyAmendment` precedent) | an approval answer may carry a **durable-rule** outcome variant on the S18b envelope; the *host* persists an allow/deny rule in its own policy store (not a daemon grant — D13 preserved) and replays it on later runs; one audit path (D41); usable by a host for argv-shaped rules or resource rules | an approval answered with a durable rule writes the host's rule file, the rule is applied on the next run without a prompt, and the audit shows the rule and its origin; a missing policy store fails closed; `just check` + `just integration` green |
| ⬜ | S26 — Confinement hardening: protected metadata subpaths + child hardening (later card; folded into the confinement contract / D42 C3) | read-only carve-outs under a writable `allowed_roots` entry for protected metadata (`.git`, agent config dirs, credential dirs — Codex `WritableRoot` precedent) in the Landlock ruleset and `Fs` policy; plus the child-hardening residues on the Process facade: `PR_SET_NO_NEW_PRIVS`, ptrace/core-dump deny (env scrub already present, D9) | a writable root containing a `.git` directory refuses writes to `.git/hooks` and config/credential subpaths while allowing the rest; a child cannot gain privileges or be ptraced; `just check` + `just integration` green |

## Portability lane (D42 — queued after S18b)

Analysis: `reviews/2027-01-02-cross-platform-and-embedded-core-review.md` (cards keep the review's
C-numbers). Two constraints carry into S18b: the public embedding API must not expose `tokio` or
`std` OS types (the core stays executor-agnostic and `core`+`alloc`-shaped), and a host capability
is registered through the same `Tool` boundary on every tier.

| Status | Card | Content | Depends on |
|---|---|---|---|
| ⬜ | C1 | feature/target split: target-gated deps (`landlock`, `nix`, `libc`), split `cli` from `daemon`/`ipc`, gate daemon subcommands out of `--help`, facades conditionally compiled | — |
| ⬜ | C2 | `Transport`/lock facade: portable loopback TCP with per-start bearer token + per-platform lock (`flock`/`LockFileEx`); Unix socket stays | C1 |
| ⬜ | C3 | confinement backend per target: Landlock on Linux, honest `reduced`/`off` elsewhere | C1 |
| ⬜ | C4 | `Paths` resolver + OS RNG seam; Windows/macOS state/config/runtime dirs | C1 |
| ⬜ | C5 | test gating + macOS/Windows CI and release targets | C1–C4 |
| ⬜ | C6 | executor-agnostic core: own cancellation type, no `tokio::sync` in contracts/loop | — |
| ⬜ | C7 | `no_std + alloc` core: `core::` types, `no_std` registry mode, documented loss of D17 clause 3 under `panic = "abort"` | C6 |
| ⬜ | C8 | device crate/example: ESP32-S3 + esp-idf (`std` tier), gateway provider, peripheral capability schemas, byte-budget window | C6 (C7 for the bare-metal tier) |
| ⬜ | C9 | browser crate/example: `wasm32-unknown-unknown` host-import surface, page capabilities, gateway provider, approval card, IndexedDB/OPFS session store | C6 |
| ⬜ | C10 | per-tier facade inventory: every contract the core names has a null-object or host-import backend; `runtime.status`/diagnostics reports tier and reductions | C1, C3, C4 |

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
| `16-s7-agentic-loop-suite.md` | S7 — scripted local model server driving the real `genai` adapter, 12 sandboxed scenarios, D20–D22 fixes |
| `17-s8-provider-limits.md` | S8 — provider limits as a recoverable state, `provider_limited`/exit 10, bounded cancellable wait, session/event records (D23) |
| `18-s9-spend-limits.md` | S9 — host-side token/cost caps at the turn boundary, host-owned integer pricing, `spend_limit`/`budget_unenforceable` (D24) |
| `19-s10a-surfaces-strict-config.md` | S10a — `cli`/`demo` feature split, strict config (D27), `-p` one-shot |
| `20-s10b-ci-and-docs.md` | S10b — CI workflow (R29), roadmap/docs cleanup |
| `21-s11-resource-budgets.md` | S11 — R25 byte budgets at the turn boundary, subprocess CPU/memory rlimits |
| `22-s12-live-smoke.md` | S12 — opt-in `just integration-live` OpenRouter free-tier smoke, live suite structure |
| `23-s13-mcp-adapter.md` | S13 — `mcp` feature, `[[mcp_server]]` import, `mcp serve` export, stdio tests (D28) |
| `24-s14-selection.md` | S14 — `Effort`, `provider_effort`, per-run `--model`/`--provider`/`--effort`, effective pricing/audit (D29) |
| `25-s15-long-sessions.md` | S15 — `ConversationStore`, `--session`/`session_id`, `session_busy` (D30) |
| `26-s16-config-cli.md` | S16 — `config init`/`validate`, CLI mirror of every config option, `cli` implies `provider-genai` (D31/D32) |
| `27-s18a-context-embedding-prereqs.md` | S18a — context window guard + `ContextPolicy` seam, per-turn `TurnUsage`, per-run system prompt (D38–D40) |

The model notes for S4f–S6c ran in order (stems):
`…-06-flash-innervate-s4f-approval-cli` (delivered),
`…-07-flash-innervate-s4g-file-sessions` (delivered),
`…-08-flash-innervate-s4h-parallel-fanout` (delivered),
`…-09-flash-innervate-s5-experts` (delivered),
`2026-12-01-10-flash-innervate-s6a-no-panic-gate` (delivered),
`2026-12-01-11-flash-innervate-s6b-module-containment` (delivered),
`2026-12-01-12-flash-innervate-s6c-boot-phases` (delivered).

The S10a/S10b/S11 model notes are delivered (`…-01-…-s10a-production-readiness`,
`…-02-…-s10b-ci-and-docs`, `…-03-…-s11-r25-resource-budgets-tests`, `…-04-…-s11-r25-resource-budgets`),
as are the S12–S15 notes (`…-05-…-s12-live-smoke`, `…-06-…-s13-mcp-tests`,
`…-07-…-s13-mcp-adapter`, `…-08-…-s14-selection-tests`, `…-09-…-s14-selection-impl`,
`…-10-…-s15-sessions-tests`, `…-11-…-s15-sessions-impl`), as are the S16 notes
(`…-12-flash-innervate-s16-config-cli-tests`, `…-13-v4-pro-innervate-s16-config-cli-impl`).
The S17 note (`…-14-v4-pro-innervate-s17-model-fallback-impl`) is delivered; **S18a** is delivered
in this change. Queued: **S18b** (`reviews/plan.md` Focus 1, D41 + the 2027-01-01 reviews), then the later cards
**S19–S26** from the 2027-01-01/02 reviews (fitted output cap, superseded-result pruning,
mid-run control + turn/item identity, stdio bidirectional JSON-RPC, session ops, elicitation kind,
durable host-owned rule store, confinement hardening).

## Test coverage

`tests/integration` (pnpm + Vitest, black-box against the built binary) now covers every capability
family end to end — **36 files / 196 tests** (the S18a context suite adds 4): cli, daemon lifecycle, run/streaming, protocol,
protocol edges (truncated body, unknown method, attach beyond the end, seq contiguity, concurrent
runs, frame boundary), approvals, fs, process/reaping, subprocess rlimits, `tools --policy-profile`,
budgets and deadlines, experts, tools over the daemon, cancellation semantics, session depth (replay with tool
records, corrupt tail vs middle), configuration precedence and strict-config refusals, `-p`
one-shot, the feature-split no-demo binary, per-run selection, long conversations, MCP import/export,
the model fallback chain, plus the agentic-loop provider-limit, spend-limit and byte-budget
scenarios. The opt-in live suite
(`src/live/`, `just integration-live`) is excluded from the gate. The Rust side stays the contract lock
(**354 tests** with `cli,demo,mcp`).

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

## S8 — Provider operational limits (delivered)

**Observation (history, 2026-12-15).** Running an agent over OpenRouter (model `openai/gpt-6.3-astra`)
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

**Delivered.** The provider's pacing signals are an operational state, never an internal fault:
HTTP 429 (`rate_limited`) and recoverable 402 bodies (`in_flight_budget_exhausted` and pacing
terms) are classified as `ErrorCode::ProviderLimited` (`provider_limited`, exit **10**, D23),
while an unrecoverable refusal (e.g. `insufficient_credits`) or 5xx/transport failure stays
distinct. `[limits] provider_retry_budget_ms` (default 0, cumulative per run) bounds the wait: a
recoverable limit whose required wait fits the remaining budget emits a `provider_limited` run
event and session entry (reason and wait, raw provider payload kept opaque), waits cancellably
(and within the run deadline), then retries the same turn; a wait beyond the budget or an
unrecoverable limit terminates as `provider_limited` without sleeping, and cancel during the
wait ends as `run_cancelled` (exit 8). The `genai` adapter honours `retry-after-ms` then
`Retry-After` (1000 ms fallback), keeps the raw payload opaque, and pulls the first stream event
so a lazy HTTP refusal surfaces as the contract's `Err` path. The scripted server's seven S8
scenarios cover recovery, unrecoverable 402, exhausted/shared budgets, cancellation during the
wait, and 5xx staying `internal`.

## S9 — Host-side spend limits (delivered)

**Observation (history).** The `[limits]` block bounds turns, tool calls, fan-out and wall time, but
not spend. A run's `Usage` totals are collected per turn and rolled up on the run event (R25), yet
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

**Delivered.** `[limits] max_total_tokens` (input + output + reasoning, cumulative per run) and
`max_cost_micros` (integer micro-units per run) are enforced at the **turn boundary** against
accumulated provider-reported usage — a turn already in flight may overshoot and the final
answer finishes normally, but the run stops before the next request, never mid-stream. Pricing
uses the host-owned `[pricing."<provider>"."<model>"]` table (`input`, `output`, `cache_read`,
`cache_write` per million tokens; omitted = 0), with integer-only u128 ceiling arithmetic and no
floats; startup completeness for the boot and expert models refuses an unpriced model when a
cost cap is set (exit 3). A spent cap terminates with `budget_exceeded` (exit 9) detail
`{ cap, limit, used, usage }` and a `SpendLimit` session entry; missing or incomplete usage under
a set cap fails closed as `ErrorCode::BudgetUnenforceable`/`budget_unenforceable` (exit 9);
token ordering is checked before cost. The zombie `Budget` fields were deleted. The scripted
server's S9 scenarios 20–29 cover token/cost caps, reasoning and cache pricing, final-turn
exemption, cumulative spend, missing/incomplete usage counters, token-before-cost ordering, and
startup pricing refusals.

## Known issues

- None open. (`tests/process_tools.rs::cancelling_a_run_reaps_the_grandchild` was made state-based:
  the fixture publishes its pid over a FIFO rendezvous and the test waits on a pidfd, so neither
  the publication nor the reaping depends on a polling window. The same treatment applies to the
  grandchild fixtures in `src/facades/process.rs` and `tests/containment.rs`.)
