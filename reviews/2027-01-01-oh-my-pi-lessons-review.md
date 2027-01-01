# Review — oh-my-pi lessons: loop/API surfaces, settled community interfaces, provider-level tricks

**Date:** 2027-01-01
**Scope:** read-only analysis of the oh-my-pi clone at `/development3/oh-my-pi` (MIT, fork of
pi-mono, cloned 2027-01-01) against innervate's R22 loop and D37–D41 decisions. Read the
boundaries, not the tree: `packages/agent/src` (loop + tool/wire/context seams), `packages/ai/src`
(provider-neutral seams and dialect layer only), `packages/coding-agent/src` (RPC mode, ACP,
session manager fork/fresh/resume only), `packages/utils/src/acp` (the ACP protocol), `packages/wire`
(identity), and the README sections named in the brief.
**Method:** static reading with file/line evidence; no execution, no build, no code copied. The
clone is **not** a product to follow and **not** a Rust engine — the output is lessons for
innervate's public-contract freeze (S18b), not a porting plan.

---

## Verdict

The single most useful thing oh-my-pi settles is the **shape of the seams, not the loop itself.**
Its loop (`packages/agent/src/agent-loop.ts`, ~5,300 lines) is a large, product-shaped state machine
with dozens of host hooks (`AgentLoopConfig` in `types.ts:288`); innervate's R22 loop
(`src/components/run_loop.rs`) is deliberately smaller and its single dispatch point
(`ToolCallReady`) is the correct invariant. What innervate is missing is almost all at the *edge*:
a stdio NDJSON run protocol for non-TS hosts, a general host-input/elicitation envelope (of which
D41's approval request/response is one instance), a pause gate and a steering queue at the two
boundaries the loop already checks, and two concrete context-hygiene gaps (superseded-tool-result
pruning, and an output cap fitted to the remaining window). None of these reshapes S18b; one of
them (the host-request/answer envelope) should *shape* it, so the approval request/response D41
books is not later re-derivable only by adding a second protocol.

Findings: **2 high, 5 medium, 5 low**, plus a disposition table. The high findings are (1) the
host-input envelope generalises D41 and must be decided at S18b, and (2) the fitted output cap is a
real overflow gap that innervate's D38 guard currently *refuses* rather than *avoids*.

---

## What aligns (do not regress)

- **The loop is the engine, and it is explicit.** oh-my-pi keeps the loop in TypeScript and the OS
  work in Rust (`README.md:478` "~80,000 lines of Rust"; `crates/shell` = "embedded bash 5.3
  engine", `crates/natives` = the `pi_natives.<platform>.node` napi cdylib, `crates/natives/Cargo.toml`
  `crate-type = ["cdylib"]`). innervate's D25 ("the crate is the engine") draws the same line but
  puts the loop in Rust because the loop is small and the host owns the tools. That choice is
  correct and should not change; the pi split is a *product* artefact, not a prescription.
- **Tool catalogue is snapshotted per run.** innervate R6 already snapshots the catalogue so a tool
  cannot change shape mid-conversation. pi's wire-stable prefix machinery
  (`wire-tools.ts` `WireTools`, `sent-tool-definitions.ts` `withInactiveTools`) is the *same goal
  taken further* (standby/superseded withdrawn-tool re-declaration, description pruning) — but it
  exists because pi's tool set is dynamic and provider-native (`tool_addition`, `toolRedefinition`).
  With host-registered, per-run-static tools, innervate needs none of the standby/superseded
  machinery; the snapshot is the simpler correct answer.
- **Fail-closed refusals to the model.** pi returns a refused/aborted call as a synthetic tool
  result (`createSyntheticToolResultMessage`, `agent-loop.ts:4438`) and the run continues. innervate
  D22 does the same as a typed `tool_finished { error: {…} }`. Aligned; no change.
- **OTel GenAI telemetry shape.** pi's `telemetry.ts` implements the GenAI semantic conventions
  (`gen_ai.operation.name` = `invoke_agent`/`chat`/`execute_tool`, `gen_ai.usage.*` counters,
  `telemetry.ts:86–124`). innervate D39 adopted the same field semantics for `TurnUsage`. Aligned.
- **Provider-neutral seam owns the loop; providers are dialects.** pi's `packages/ai` exposes
  `Context`/`Tool`/`Message`/`SimpleStreamOptions` (`ai/types.ts:1141, 2408, 2456`) and a per-dialect
  mapper (`ai/dialect/`). innervate's `Provider` contract + `genai` adapter is the same boundary,
  smaller and honest. No change.

---

## High

### H1 — The host-input envelope is one thing, and D41's approval is one instance of it

**Evidence (pi).** The `ask` tool is a form the agent can put up mid-turn; over ACP the same forms
surface as `elicitation/create` (`utils/acp/protocol.ts` `CreateElicitationRequest`, modes `form` and
`url`, with `CreateElicitationResponse` = `accept {content}` | `decline` | `cancel`), and tool writes
are gated by `session/request_permission` (`connection.ts:101` →
`"session/request_permission"`, options `allow_once | allow_always | reject_once | reject_always`,
`protocol.ts` `PermissionOptionKind`). Both are the **same envelope**: a request keyed by
session+call, answered asynchronously by the client, with a typed accept/reject/cancel answer. The
agent side additionally *auto-generates* ask forms from prose turn-ends via a judge model
(`session/yield-to-ask.ts` `classifyYieldToAsk`, `YIELD_TO_ASK_MAX_PER_TURN`), but that is an
optional product feature layered on the envelope, not the envelope.

**Evidence (innervate).** The only model→host interaction is per-call approval:
`ApprovalRequired` → `approval.respond { run_id, call_id, token, outcome }` (`docs/reference.md`
"Approvals"), outcomes `approved | approved_for_run | auto_approved | denied`, default-deny on
timeout/disconnect. D41 books the API form of this as a durable request/response with expiry and
default-deny — but framed narrowly as *approvals*, not as *host input*.

**Lesson.** A host-facing API needs **one** durable, call-keyed, async, expiry-bearing,
default-deny request/answer primitive, with the *answer kind* as a discriminator
(`allow/deny`, or later a structured answer payload). If S18b ships D41 as an approval-only
pair, a later "ask the host a question" card is forced to add a second request/response channel
with its own id, expiry and audit path — exactly the kind of parallel protocol D41 clause 4
forecloses for API answers. **Disposition: S18b** — design the approval request/response envelope
as a general host-request/answer envelope now (the kind field can start as `allow|deny` and widen
later), so elicitation is an additive kind, not a new surface.

### H2 — innervate *refuses* an over-window request where pi *avoids* it: the fitted output cap

**Evidence (pi).** `output-budget.ts` `fitOutputTokensToContextWindow` lowers the per-request
`maxTokens` to `contextWindow − promptTokens − headway`, never below `MIN_FITTED_OUTPUT_TOKENS =
1024` (`output-budget.ts:10`). It counts the prompt from the provider's own usage anchor plus a
local count of only the appended tail, with a 10% tokenizer-error margin
(`PROMPT_ESTIMATE_MARGIN_DIVISOR = 10`), a per-message framing charge (`MESSAGE_FRAMING_TOKENS =
16`) and an absolute headway (`OUTPUT_FIT_HEADWAY_TOKENS = 64`, `output-budget.ts:24`). The stated
reason is exact: "a large model output cap … makes every request fail once the prompt passes
window minus output cap, long before compaction triggers."

**Evidence (innervate).** D38 (implemented, `fa4f8f4`) terminates a request that still exceeds the
declared window *before dispatch* as `context_window_exceeded` (exit 11) — it never sets a
per-request output cap; the provider's default `max_tokens` is whatever the adapter sends. The
token estimate is deterministic `ceil(bytes / 4)` (D38), intentionally coarse.

**Lesson.** The guard is correct and must stay, but it is a *terminal*, not a *control*. A host
that declares a 128k window and a model whose default output cap is 32k will fail a request at
window-minus-32k even though a 4k fitted cap would have let it finish. Fitting the output cap to
the remaining room (a provider-adapter concern, not a loop concern) turns an avoidable terminal
into a normal turn, and makes `context_window_exceeded` mean what it says — a *prompt* that cannot
fit, not a prompt that could have fit if only the output cap were smaller. **Disposition: later
card** ("fitted output cap", on the `genai` adapter path; needs a per-request `max_tokens` in the
adapter's option mapping, not a loop change). The coarse `bytes/4` estimate can stay for the
guard; the fitted cap wants the provider-reported usage anchor the adapter already surfaces.

---

## Medium

### M1 — A stdio NDJSON run protocol is the settled answer for non-TS hosts; innervate lacks it

**Evidence (pi).** `omp --mode rpc` (`modes/rpc/rpc-mode.ts:1–11`): "Receives commands as JSON on
stdin, outputs events and responses as JSON on stdout"; each prompt ends with its own
`prompt_result` correlated by command `id`; `--no-ui` keeps even extension dialogs off the wire.
Framing is bounded (`rpc-frame.ts` `MAX_RPC_FRAME_BYTES`, `MAX_RPC_REASSEMBLED_BYTES`). `omp acp`
speaks JSON-RPC 2.0 over the same NDJSON byte stream (`utils/acp/stream.ts` `ndJsonStream`,
`transport.ts`), with `PROTOCOL_VERSION = 1`.

**Evidence (innervate).** The process boundary is a Unix socket with a versioned handshake and
`runs.start/attach/cancel/status`, `tools.list`, `sessions.list`, `approval.respond`
(`docs/reference.md` "Runtime and protocol"). `mcp serve` exports only the *tool catalogue*, not a
run. There is no stdio NDJSON run surface; a non-Rust host either embeds the crate in-process or
talks the socket.

**Lesson.** The socket already gives non-Rust hosts process isolation and a full run protocol, so
this is not a gap in capability — but stdio NDJSON is what the ecosystem *expects* to spawn
(editors, harnesses, "another program over stdio"). A thin `--mode rpc` (NDJSON commands in,
events out, `prompt_result` per run) over the existing `RunService` is cheap because the wire is
just a re-framing of the event stream the socket already carries. **Disposition: later card**
(named "stdio NDJSON run protocol"), not S18b — the in-process embed and the socket cover both
S18b host classes.

### M2 — A pause gate is a two-boundary poll; a steering queue is a batch-boundary injection

**Evidence (pi).** `pause.ts` `AgentPauseGate` is a process-global freeze "polled … at its two
action boundaries: before each model call and before each tool call starts" (`pause.ts:4–9`); an
in-flight provider stream and a started tool run to completion, then the loop parks until
`resume`. An abort releases a parked loop without releasing the gate. The steering queue
(`getSteeringMessages`/`hasSteeringMessages`/`waitForSteeringMessages` in `types.ts:288`) injects
at injection boundaries only (loop start and after a tool batch settles); `interruptMode`
`"immediate"|"wait"` governs whether running tools are cut short, and `interruptible` tools
(`AgentTool.interruptible`, `types.ts:1172`) opt in to being aborted mid-execution to deliver
steering.

**Evidence (innervate).** The loop has cancel only (`runs.cancel`, `CancellationToken`), checked at
the turn boundary and during provider waits (`run_loop.rs:342, 578`). R22 names `ToolCallReady` as
the only dispatch point; the state machine is
`Request → Stream → CompleteMessage → validate → authorise → approve → execute → transform →
append → repeat → Finished` (`run_loop.rs:3–4`).

**Lesson.** A pause gate costs almost nothing in innervate's shape: it is a poll at the *same two
boundaries* the loop already checks for cancellation (before `provider.stream` and before tool
dispatch), returning `RunEventKind`-adjacent "paused" rather than terminating. A steering queue is
also well within the state machine — injected at the batch boundary (pi's `"wait"` mode), never
mid-dispatch, so `ToolCallReady` stays the only dispatch point; the only real change is an
injection boundary after each tool batch and a `get_steering` hook on the host. Provider live
steering (`live-steering.ts`, OpenAI `response.steer`) is a different animal — it puts user input
into an *in-flight* provider response — and belongs to the provider contract, not the loop.
**Disposition:** pause gate and steering queue = **later card** (one card: "mid-run control:
pause gate + steering queue at the batch boundary"); provider live steering = **out of scope**
(provider feature; D37).

### M3 — Session fork/branch/resume/export are host conveniences; `/fresh` is the one engine lesson

**Evidence (pi).** `SessionManager.forkFrom` (`session-manager.ts:5729`) copies the transcript
verbatim into a new session id, optionally `resetInheritedCost`, with a `forkTrigger` and
parent/branch bookkeeping (`conversation-tree.ts`, `branchOf`); ACP exposes `session/fork`
(`unstable_forkSession`), `session/resume`, `session/load`, `session/list` (`protocol.ts`).
`--restore` resumes an interrupted turn (`turn-recovery.ts`); export/import are
`session-dump-format.ts` + `foreign-session-import.ts`. `/fresh` (`agent-session.ts:9638`
`freshSession`) "resets the provider stream state (stale prompt cache, wedged stream) without
changing the local transcript" — it closes all provider sessions, rotates the provider session id
and restarts heads (`#closeAllProviderSessions`, `agent-session.ts:9620`); `resetSessionContext`
(`agent-session.ts:9667`) is its in-place sibling that also drops the conversation.
`provider-session-state.ts` distinguishes account-scoped from endpoint-scoped learned state and
resets only the former on credential rotation.

**Evidence (innervate).** D30 gives an engine-owned transcript (`ConversationStore` load/save),
`session_busy` (one active run per session), and a failed/cancelled run never saves. There is no
fork, branch, resume, export or `/fresh`; D30 clause 4 explicitly defers "a `conversations`
listing/management command".

**Lesson.** Fork/branch/resume are *coding-agent* conveniences layered on a durable transcript,
not engine invariants — innervate already has the transcript, so a fork is "copy the
`ConversationStore` file under a new id" and is a small later card, not a loop change. `/fresh` is
the genuinely instructive one: it exists only because pi's providers hold server-side session state
(OpenAI `previous_response_id`, Anthropic threads, Codex websockets). innervate's providers are
stateless chat completions by D30, so there is nothing to rotate — but **the reset seam is a
provider-contract constraint**: if a future adapter gains server-side state, it must be able to
drop it without touching the transcript. **Disposition:** fork/branch = **later card**; resume of
an interrupted turn = **later card** (innervate's "failed run never saves" already leaves the last
committed transcript resumable — pi's `--restore` just makes the interrupted *turn* explicit);
export = **later card** (trivial over `ConversationStore`); `/fresh` = **no change now**, with the
reset seam noted as a provider-contract obligation for any stateful adapter.

### M4 — Superseded-tool-result pruning is a real, cheap context win innervate does not make

**Evidence (pi).** `pruning.ts` plans and applies `planSupersededToolResults` /
`pruneSupersededToolResults`, replacing a stale read with the notice
`"[Superseded by a newer read of this file]"` and eliding uneventful results
(`SUPERSEDED_NOTICE`, `USELESS_NOTICE`, `pruning.ts:133–136`); it keys lookback over tool calls so
only the *latest* read of a file survives. This is deterministic, pre-LLM, and model-agnostic.

**Evidence (innervate).** D38's engine-default policy "prunes the oldest tool results first …
keeping the system prompt, decisions and the current task". It prunes by *age*, not by
*semantic supersession*: a `fs.read` of `a.txt` followed by a later `fs.read` of `a.txt` keeps both
until the window forces pruning.

**Lesson.** Supersession pruning is orthogonal to and cheaper than LLM compaction, and it
preserves the very information (the latest value) the model most needs. It is a domain-rule
extension of the existing `ContextPolicy` seam — the prune pass learns a "same resource, later
result" key and elides the earlier result with a typed marker (mirroring the existing
`{"pruned": true}` shape). **Disposition: later card** ("superseded tool-result pruning" inside
`PruneContextPolicy`), not S18b — the seam already exists; this is an improvement to its default.

### M5 — Replay policy for provider refusals is a different mechanism than innervate's, and the contrast is worth recording

**Evidence (pi).** `replay-policy.ts` `toProviderReplayMessage` **drops** API-level refusals
(`stopReason: "error"` with `stopType: "refusal" | "sensitive"`, `isProviderRefusalMessage`) from
the provider replay, and rewrites a provider-error tool-call placeholder to a fixed
"Tool call was not executed because the provider stream ended with an error…" text — the stated
reason being that replaying a refusal explanation "feeds the classifier its own verdict and makes
every later turn … likelier to be refused" (`replay-policy.ts:3–8`).

**Evidence (innervate).** innervate's replay is an *audit log*, not a provider replay
(`docs/reference.md` "reproduce the recorded event order and nothing else"); the loop never
re-sends a refused model turn to the provider, and D22 returns tool refusals to the model as typed
results in the *same* run rather than re-feeding them across runs.

**Lesson.** The two mechanisms solve different problems: pi filters what it re-sends to a
stateful/continued provider; innervate never re-sends refusals at all. No change — but the
distinction (audit log vs provider replay) is load-bearing for any future "continue this session"
surface, and the "do not feed a refusal back into a continued run" rule is worth one line in S18b's
event/audit spec. **Disposition: no change** (record the contrast).

---

## Low

### L1 — Native BPE tokenizers vs a deterministic byte estimate

pi counts tokens with native BPE tables (`tokenizer.ts` `NATIVE_ENCODING` maps model families to
`natives.Encoding`, `tokens` module "O200k / Cl100k BPE token counting · both tables embedded",
`README.md:478`). innervate's D38 estimate is `ceil(bytes / 4)` — deterministic and replayable, but
coarse for mixed-locale text. The estimate is fine for the *guard* (over/under window); it would
not be fine for a *fitted output cap* (H2), which wants provider-reported usage. **Disposition: no
change** for the guard; the fitted-cap card (H2) should use provider-reported usage, not a better
local tokenizer.

### L2 — Tool effect as a three-level tier feeds scheduling and approval together

`tool-effects.ts` `ToolEffect = "read" | "write" | "exec"` and `effectWaitsFor` give both the
approval tier and the intra-batch wait rule in one classification. innervate's R11 effect taxonomy
(read/write/destructive/external-network/credential-bearing/idempotency) is richer; pi's insight is
that a coarse three-level tier also drives *batching order*, which innervate already does via its
wave planner (`max_outstanding_calls`, D15). **Disposition: no change** (already covered).

### L3 — `turn_start` / `turn_end` make the injection boundary explicit

pi's `AgentEvent` has `turn_start`/`turn_end`/`message_update`/`tool_stream_update`
(`types.ts:1342`) alongside message/tool events. innervate's `RunEventKind` (`event.rs`) has no
turn boundary. A turn boundary is a convenience, not a requirement — but it is the natural named
insertion point for a future steering/pause boundary (M2). **Disposition:** fold into the M2 card
(add a `turn_start`/`turn_end` event pair if/when mid-run control lands).

### L4 — `interruptible` tools and the steering signal are a tool-contract nuance, not now

pi lets a tool opt in to being cut short for steering (`AgentTool.interruptible`,
`handlesToolInterrupt`, `ToolCallContext.steeringSignal`). innervate's tools are host-owned and
the `Tool` contract is deliberately narrow. Any steering cut-over is a *host-tool* concern, not an
engine feature. **Disposition: out of scope** (host-tool authoring; D37).

### L5 — Speculative execution is the explicit opposite of R22 — record, do not adopt

`speculative-execution.ts` lets a tool start effectful work while its call is still streaming,
reconciling against the finalized arguments afterward (`SpeculativeOperationCoordinator`,
`reconcileFinalCalls`), gated by a host `authorizeLaunch`. This is a latency optimisation that
*dispatches from a partial call* — precisely what R22 forbids ("never dispatch from a partial
JSON argument delta; wait for the complete call"). Recorded as the contrast: the community finds
speculation valuable enough to build an entire coordinator around it, which is evidence that R22's
strictness is a *real cost* innervate accepts deliberately for auditability and determinism.
**Disposition: no change** (do not adopt; the contrast validates R22, it does not weaken it).

---

## Disposition table

| # | Lesson | Disposition | Reference |
|---|---|---|---|
| H1 | Host-request/answer envelope (approval is one kind) | **S18b** | D41; shape the envelope now |
| H2 | Fitted output cap to remaining window | later card ("fitted output cap", genai adapter) | D38 guard stays terminal |
| M1 | stdio NDJSON run protocol | later card ("stdio NDJSON run protocol") | D25; socket+embed cover S18b |
| M2 | Pause gate + steering queue at the batch boundary | later card ("mid-run control") | R22 `ToolCallReady` untouched |
| M2b | Provider live steering | out of scope | D37; provider feature |
| M3 | Session fork/branch | later card | D30 transcript already present |
| M3b | Resume interrupted turn | later card | D30 failed-run-never-saves |
| M3c | Session export | later card | over `ConversationStore` |
| M3d | `/fresh` provider-state reset | no change now | D30 stateless providers |
| M4 | Superseded-tool-result pruning | later card | inside `PruneContextPolicy` |
| M5 | Replay policy for refusals | no change (contrast recorded) | D22; audit log ≠ provider replay |
| L1 | Native BPE tokenizer | no change | D38 `bytes/4` fine for the guard |
| L2 | Effect tier drives batching | no change | D15 wave planner |
| L3 | `turn_start`/`turn_end` events | fold into M2 card | event.rs |
| L4 | `interruptible` tools / steering signal | out of scope | host-tool authoring |
| L5 | Speculative execution | no change (do not adopt) | R22 |

---

## Scorecard

| Axis | oh-my-pi | innervate | Read |
|---|---|---|---|
| Loop ownership | TS, `packages/agent`, host-hook-heavy | Rust, `run_loop.rs`, explicit state machine | Aligned; innervate's is smaller and stricter |
| Engine seam | SDK + `--mode rpc` (NDJSON) + ACP (JSON-RPC) + TUI + one-shot | crate embed + Unix socket + `mcp serve` + one-shot | Gap: stdio NDJSON (M1); ACP out of scope |
| Policy/budgets | host (coding-agent) layer; loop has hooks only | engine-owned (R13/R14/D24/D38) | innervate stronger; keep |
| Approvals | per-tool tier + ACP `request_permission` | per-call `approval.respond`, D41 | Gap: general host-input envelope (H1) |
| Host↔model input | `ask` tool + ACP `elicitation/create` | none (approval only) | Gap: elicitation = H1 widened |
| Mid-run control | pause gate + steering queue + live steering | cancel only | Gap: pause/steering (M2) |
| Session ops | fork/branch/resume/export/`/fresh` | transcript + `session_busy` (D30) | Gap: fork/resume/export (M3); `/fresh` n/a |
| Context hygiene | LLM+provider compaction, prune, shake, fitted cap, wire-stable prefix, replay policy | window guard + `ContextPolicy` prune + per-turn usage + per-run system prompt (D38–D40) | Gaps: fitted cap (H2), superseded prune (M4) |
| Telemetry | OTel GenAI spans + quota/limit reports | OTel GenAI-shaped `TurnUsage` (D39) | Aligned |
| Native boundary | napi cdylib: shell/vfs/ast/edit/vcs/web/voice/predict | all-Rust, host tools | Aligned; pi's accelerators are product scope |

---

## What it implies for planning

1. **S18b is not resized, but it is shaped by H1.** The only finding that must touch the S18b spec
   is the host-request/answer envelope: D41's approval pair should be specified as a *general*
   durable request/response (call-keyed id, async answer, expiry, default-deny, one audit entry),
   with the answer kind starting as `allow | deny`. That makes a future elicitation card additive.
   No ACP, RPC-stdio, fork, live-steering or speculative-execution work belongs in S18b.
2. **The later cards cluster into one follow-on story** ("host-driving surface"): stdio NDJSON run
   protocol (M1) + pause/steering at the batch boundary with `turn_start`/`turn_end` (M2 + L3).
   They share the event-stream re-framing and the injection boundary, so they are cheaper together.
3. **Context hygiene has two named follow-ons** that extend the already-shipped S18a seam rather
   than replacing it: the fitted output cap (H2, on the adapter) and superseded-tool-result pruning
   (M4, inside `PruneContextPolicy`). Both are cards, not decisions — D38's `ContextPolicy` seam is
   the right place and does not change.
4. **Nothing here weakens R7/R22/R20.** The speculative-execution and live-steering findings are
   recorded *against* adoption: they are the community's evidence that R22's strictness and D37's
   media/capability boundary are real, accepted costs, not oversights.

**Verified versus inferred.** Verified by reading: the loop and its host-hook surface
(`agent-loop.ts`, `types.ts`), the pause/steering/replay/wire/output-budget/speculative modules,
the ACP protocol and dispatch table, the RPC-mode framing, `freshSession`/`resetSessionContext`/
`forkFrom`, the Rust crate identities and the napi cdylib marker, and innervate's
`run_loop.rs`/`event.rs`/`request.rs`/decisions/reference/roadmap. Inferred (not read in full): the
exact per-provider adapter bodies (`providers/*.ts`, mostly 100–250k lines), the TUI/collab/
metaharness/browser-relay packages, the `crates/*` internals, and the bulk of
`coding-agent/src` outside the named surfaces — those are product scope (D37), not engine lessons.
