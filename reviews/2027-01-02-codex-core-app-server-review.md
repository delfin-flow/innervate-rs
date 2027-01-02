# Review — Codex core loop + app-server protocol: what the thread/turn/item model and the bidirectional RPC teach innervate

**Date:** 2027-01-02
**Scope:** read-only analysis of the Codex CLI Rust workspace at `/development3/codex/codex-rs`
(Apache-2.0, cloned 2027-01-02), first of two Codex handoffs. This half covers the **core run
loop** and the **app-server protocol** (threads/turns/items, bidirectional JSON-RPC, the core
runtime as a library, loop semantics, persistence/replay). The sandbox/approval/security half is
handoff `02` — cross-referenced, not duplicated.
**Method:** static reading with file/line evidence; no code written, no decisions/roadmap/plan
edited, no Codex code copied into this repo (Apache-2.0 vs our BSD-3). Codex identifiers are named
and behaviour described in prose, not quoted. Anything not read is labelled; anything read once is
stated with its path.

---

## Verdict

Codex's app-server is the most complete prior art yet for what innervate's later cards are
sketching, and it confirms two of the 2027-01-01 reviews' core claims while sharpening one card's
wording. The four durable lessons:

1. **Thread → Turn → Item is a settled, engine-worthy object model.** Codex names all three with
   UUIDv7 ids, groups items under turns, gives every item a *started / incremental-update /
   completed* lifecycle, and gives every turn a four-state status (`Completed | Interrupted |
   Failed | InProgress`). innervate's `RunEventKind`/`RunEvent` is a flat `seq`-ordered stream with
   *no item identity and no turn boundaries* — the closest it has is `call_id` on tool events. This
   is not a product frill; it is how a host can resume, re-render and diff an in-flight run. It
   sharpens **S21** (turn boundaries) and **S23** (resume/replay) without changing S18b.

2. **The run protocol should be bidirectional JSON-RPC, not one-way NDJSON.** Codex's app-server is
   newline-delimited JSON-RPC over stdio with *server-initiated requests* (approval, elicitation,
   dynamic-tool call) that suspend the turn until the client answers, plus notifications and
   request ids. This changes **S22's wording**: a pure "commands in / events out" NDJSON channel
   cannot carry a durable host-request/answer pair (D41) or an elicitation (S24). The socket
   protocol already has the right shape (`approval.respond` keyed by id); S22 should be that shape
   over stdio, not a second one-way wire.

3. **"Approval" is one of several kinds of one server→client request envelope.** Codex ships five
   server-request kinds over one mechanism — `item/commandExecution/requestApproval`,
   `item/fileChange/requestApproval`, `item/permissions/requestApproval`, `item/tool/requestUserInput`,
   `mcpServer/elicitation/request` — all "request with id → client answers with a decision/answer
   outcome". This is exactly handoff 01's H1 and the 2027-01-01 embedding review's kinded envelope:
   S18b ships the envelope, S24 adds the elicitation *kind*, nothing new to invent.

4. **Codex's "core" is not a clean engine; it is a monolith.** `codex-core` fuses the run loop with
   skills, hooks, guardian, plugins, connectors, code-mode, realtime voice, memory citations,
   projects/sections and the app-server protocol (it depends on `codex-app-server-protocol`). Its
   `Session` is constructed from a giant `SessionConfiguration` + `SessionServices` bundle. This is
   the strongest possible confirmation of **D25/D37**: innervate's crate-is-the-engine + product-
   outside-the-engine split is the right call, and S18b's curated public surface must *not* copy
   Codex's `pub use`-everything `lib.rs`.

**Card impact.** One wording change (S22 → bidirectional JSON-RPC), one wording note on S21
(first-class turn/item identity, not just `turn_start`/`turn_end` names), confirmation of S23's
fork/resume/export scope, and strong evidence for S20 (Codex's `compact_retained_tool_outputs.rs`
is literally superseded-tool-result retention). Nothing here weakens R7/R22/R20/D17; S18b's
acceptance is unchanged.

Findings: **2 high, 5 medium, 2 low** (see §1–§8).

---

## 1. Thread / Turn / Item model

**Verified.** The object graph is three named levels, each with a stable id, and a lifecycle that is
explicit rather than implied.

**Thread** — `app-server-protocol/src/protocol/v2/thread_data.rs:205` (`pub struct Thread`): `id`
(UUIDv7), `session_id` (shared by a fork/spawn tree), `forked_from_id`, `parent_thread_id`
(sub-agents), `preview` (first user message), `ephemeral`, `model_provider`/`model`,
`created_at`/`updated_at`/`recency_at`, `status: ThreadStatus`, `path`, `cwd`, `cli_version`,
`source: SessionSource`, and `turns: Vec<Turn>`. **ThreadStatus** (`thread.rs:1870`) is
`NotLoaded | Idle | SystemError | Active { active_flags }`, where `ThreadActiveFlag` is
`WaitingOnApproval | WaitingOnUserInput` — i.e. the thread *advertises why it is parked*, which is
how a reconnect knows to replay pending approvals.

**Turn** — `thread_data.rs:402` (`pub struct Turn<Item>`): `id` (UUIDv7), `client_turn_id`
(opaque caller-supplied), `root_turn_id` (attribution across delegated work), `items: Vec<Item>`,
`items_view: TurnItemsView` (`NotLoaded | Summary | Full`, `thread_data.rs:442`), `status:
TurnStatus`, `error: Option<TurnError>`, `started_at`/`completed_at`/`duration_ms`. **TurnStatus**
(`turn.rs:36`) is `Completed | Interrupted | Failed | InProgress` — interrupted and failed are
distinct terminal shapes, not one "error" bucket.

**Item** — `item.rs:279` (`ThreadItem` = payload + `started_at_ms`/`completed_at_ms`), payload
enum `item.rs:362` (`ThreadItemPayload`) with 19 kinds:
`UserMessage, HookPrompt, AgentMessage, FunctionCallOutput, Plan, Reasoning, CommandExecution,
FileChange, McpToolCall, DynamicToolCall, CollabAgentToolCall, SubAgentActivity, WebSearch,
ImageView, Sleep, ImageGeneration, EnteredReviewMode, ExitedReviewMode, ContextCompaction`.
Each carries its own `id` (the `id()` accessor, `item.rs` around 600). Tool calls, approvals,
artifacts and user input all map to items: a tool call is `CommandExecution`/`McpToolCall`/
`DynamicToolCall`/`FileChange`; a user message is `UserMessage`; an approval *request* is not an
item but a server→client RPC carrying `thread_id`/`turn_id`/`item_id` (`item.rs:1771`
`CommandExecutionRequestApprovalParams`), so the approval points at the item it gates; a generated
image is `ImageGeneration` (an artifact item); a steering delivery is a `FunctionCallOutput` with
`is_steer: true` (`item.rs` FunctionCallOutput variant).

**Explicit lifecycle events.** Three levels of events, in the core event vocabulary
(`protocol/src/protocol.rs`) and mirrored as app-server notifications
(`app-server-protocol/src/protocol/common.rs:2170` `server_notification_definitions!`):

- *thread*: `thread/started`, `thread/status/changed`, `thread/archived`, `thread/deleted`,
  `thread/closed`, `thread/reverted` (common.rs).
- *turn*: `turn/started` (`turn.rs:617` `TurnStartedNotification`), `turn/completed`
  (`turn.rs:634`), `turn/diff/updated`, `turn/plan/updated`; core `TurnStartedEvent`
  (`protocol.rs:2557`) / `TurnCompleteEvent` (`protocol.rs:2523`).
- *item*: `item/started` (`item.rs:1514`), `item/completed` (`item.rs:1607`, carrying the final
  item and a `content_token_count`), plus per-kind **incremental** deltas — `item/agentMessage/delta`
  (`item.rs:1653`), `item/commandExecution/outputDelta` (`item.rs:1724`),
  `item/fileChange/patchUpdated` (`item.rs:1746`), reasoning deltas, plan deltas. Core
  `ItemStartedEvent`/`ItemCompletedEvent` (`protocol.rs:2261`/`2269`).

**innervate today and the gap.** `RunEventKind` (`src/domain/event.rs:41`) is a flat, tagged stream:
`TextDelta, ToolCallStarted, ToolCallReady, ApprovalRequired, ApprovalResolved, ToolStarted,
ToolFinished, UsageUpdated, ProviderLimited, ProviderFallback, RunFinished, RunFailed,
RunCancelled`. `RunEvent` is `{ seq, kind }` (`event.rs:34`) — no object identity beyond `call_id`
on tool events, no `turn`/`item` id on text/assistant output, no turn boundary events, no
item-started/completed pairing (a tool has `ToolCallStarted` → `ToolCallReady` → `ToolStarted` →
`ToolFinished`, but an assistant message is just an unbounded run of `TextDelta` with no id). The
session audit log (`src/domain/session.rs:30` `SessionEntryKind`) is a flat append-only list
(`input, assistant, provider_selected, policy_recorded, tool_call, policy_decision,
approval_resolved, tool_result, provider_limited, provider_fallback, context_policy, turn_usage,
spend_limit, outcome`) — good for audit/replay, but it is *not* the transcript-as-object-graph;
there is no turn grouping, no item ids, no turn status.

**Disposition.** The lesson is not "copy Codex's 19 item kinds" (most are product) — it is that
*turn and item identity + lifecycle are engine vocabulary, not UI vocabulary*. Concretely: add
first-class turn boundaries (an id + started/completed events) and give the assistant message an
id, so the event stream can carry "this delta belongs to item X of turn Y". This is a wording
sharpening of **S21** (which already names `turn_start`/`turn_end`) and feeds **S23** (resume needs
to say *which* item/turn it resumes). No S18b change.

---

## 2. App-server protocol

**Verified.** The app-server is **bidirectional JSON-RPC over stdio**, newline-delimited, with
server-initiated requests.

**Framing and ids.** `app-server-protocol/src/rpc.rs` is explicit that it is *not* strict
JSON-RPC 2.0 ("We do not do true JSON-RPC 2.0, as we neither send nor expect the `jsonrpc` field",
rpc.rs:1–2). `RequestId` is `String | Integer` (rpc.rs:20); `JSONRPCMessage` is
`Request | Notification | Response | Error` (rpc.rs:33). The stdio transport
(`app-server-transport/src/transport/stdio.rs`) reads `stdin().lock().lines()` and writes one
serialised message + `\n` per frame — i.e. **NDJSON framing, JSON-RPC content**. Framing helpers:
`parse_incoming_message` (`transport/mod.rs:214`, `serde_json::from_str`) and
`serialize_outgoing_message` (`transport/mod.rs:261`). Overload and internal errors use codes
`-32001` and `-32603` (`transport/mod.rs:47–48`).

**Method namespace.** Client→server requests are declared in
`app-server-protocol/src/protocol/common.rs:554` (`client_request_definitions!`): `initialize`,
`thread/start`, `thread/resume`, `thread/fork`, `thread/archive`, `thread/delete`,
`thread/compact/start`, `thread/revert`, `thread/list`, `turn/start`, `turn/steer`,
`turn/interrupt`, `turn/settings/update`, `thread/items/list`, `thread/turns/list`, and a large
product tail (account, model providers, plugins, projects, fs, mcp, hooks, memory, realtime…).

**Server-initiated requests (the important half).** `server_request_definitions!`
(`common.rs:2022`) declares requests the *server* sends the *client* — each with an `id` and a
typed response — and these are the approval/elicitation/dynamic-tool surface:

| Wire method | Payload | Response |
|---|---|---|
| `item/commandExecution/requestApproval` | `CommandExecutionRequestApprovalParams` (item.rs:1771; `thread_id`, `turn_id`, `item_id`, `started_at_ms`, optional `approval_id`, `reason`, `command`, `available_decisions`) | `{ decision: CommandExecutionApprovalDecision }` |
| `item/fileChange/requestApproval` | `FileChangeRequestApprovalParams` (item.rs:1855) | `{ decision: FileChangeApprovalDecision }` |
| `item/permissions/requestApproval` | `PermissionsRequestApprovalParams` | decision |
| `item/tool/requestUserInput` | `ToolRequestUserInputParams` (item.rs:2081) | answer |
| `mcpServer/elicitation/request` | `McpServerElicitationRequestParams` | answer |
| `item/tool/call` | `DynamicToolCallParams` (item.rs:1887) | `DynamicToolCallResult` |

The decision enums are richer than innervate's `ApprovalOutcome`: `CommandExecutionApprovalDecision`
(`item.rs:76`) is `Accept | AcceptForSession | AcceptWithExecpolicyAmendment |
ApplyNetworkPolicyAmendment | Decline | Cancel`; the core `ReviewDecision`
(`protocol/src/protocol.rs:4743`) is `Approved | ApprovedExecpolicyAmendment | ApprovedForSession |
ApprovedMcpPolicyAmendment | NetworkPolicyAmendment | Denied { rejection } | TimedOut | Abort`,
with **default = `Denied`** (`protocol.rs:4797` — fail closed). Timeout maps to `Denied`
(`item.rs:116`, the `TimedOut => Decline` conversion). Turn suspension until answer: the turn parks
in `ThreadStatus::Active { WaitingOnApproval | WaitingOnUserInput }` (`thread.rs:1870` +
`ThreadActiveFlag`), and a pending approval is replayed to a reconnecting client (`app-server/README.md`
"Rejoining a running thread"). The `TurnError`/`TurnStatus::Interrupted` shape is the cancellation
outcome: `turn/interrupt` (`turn.rs:384` `TurnInterruptParams`) ends the turn as `Interrupted`, not
as a broken run.

**Settled interface vs product surface.** The *settled interface* is: threads + turns + items +
approvals/elicitation over a bidirectional channel, request ids both ways, notifications for
lifecycle, server→client requests that suspend the turn, and interrupt/resume. The *product
surface* is everything else in the namespace — skills, hooks, guardian, plugins, connectors,
code-mode, realtime voice, memory citations, projects/sections, marketplace, account/model-provider
management, feedback, Windows sandbox — none of which is engine shape.

**innervate comparison.** The Unix-socket protocol (`docs/reference.md` "Protocol") is already
bidirectional request/response (`runs.start/attach/cancel/status`, `tools.list`, `sessions.list`,
`approval.respond { run_id, call_id, token, outcome }`, `runtime.stop`) over a versioned socket,
with a per-run `seq` on every event and `runs.attach { from_seq }` replay. So innervate *already
has* the bidirectional shape on one transport — it just has not carried it to stdio. **S22** as
worded ("commands in on stdin, events/responses out on stdout (NDJSON, bounded frames), one
`prompt_result` per run correlated by command id") is a *one-way* stream: it has no server→client
request with a correlating answer, which is exactly what D41's durable approval request/response
and S24's elicitation need. Codex's shape argues S22 should be **"bidirectional JSON-RPC over
stdio NDJSON: the same request/response + notification + server-initiated host-request semantics
as the socket, ids both ways"** — i.e. the host answers `approval`/`ask` requests the engine sends,
rather than the engine only emitting one-way events.

---

## 3. Core runtime as a library

**Verified.** `codex-core` is a *runtime*, not a clean engine, and it is published very wide.
`core/src/lib.rs` re-exports `CodexThread`, `TurnContext`, `AgentControl`, `RolloutBudget`,
`CodexThreadSettingsOverrides`, and `pub mod config; pub mod connectors; pub mod context; …`
(lib.rs:62–115). The single object that owns a thread is `CodexThread`
(`core/src/codex_thread.rs:274`), constructed from `Arc<Session>` + `SessionIo` +
`ThreadStartupMetadata` + rollout path + `SessionSource` (`codex_thread.rs` `new`). Its entry
points are `start_or_steer_turn` (`codex_thread.rs:732`), `start_turn_if_idle` (744),
`steer_turn` (909), `interrupted_turn` (1033), `suspend_turn_and_shutdown` (875), `submit`/`stop_worker`.

**Injection.** A `Session` is built from `SessionConfiguration` (`session/session.rs:142`) —
provider, step settings, environments, base/developer instructions, permission-profile state,
sandbox level/type, workspace roots, `codex_home`, disabled plugins, `original_config_do_not_use`
(an entire `Config`, with a `TODO: remove config from here`), session source — plus
`SessionServices` (`session.rs:2166`) — mcp runtime, hooks, auth manager, models manager, plugins
manager, extensions, network proxy, state DB, thread store, image store, model client, code-mode
service, `tokio::runtime::Handle`, etc. This is **constructor injection of a monolithic bundle**,
not a registry with null-object defaults and a single registrar (R7/D17). It works for Codex
because there is one product host; it is exactly what innervate must *not* become.

**innervate comparison.** D25 (`docs/decisions.md`) makes the crate the engine and the binary a
thin host; D37 puts capabilities/media outside the engine; the embedding review's §7 sets the S18b
public minimum (a public run-entry constructor + re-exports from contracts/domain, `boot`/
`components`/`facades`/`registry` made private). Codex confirms the *direction* (library you embed,
host injects tools/provider/storage) and warns about the *failure mode* (publishing a wide `lib.rs`
and fusing the product surface into the runtime). No card change; this is evidence that S18b's
"make internals private + curated constructor" is load-bearing, not cosmetic.

---

## 4. Loop semantics

**Verified.** The loop is in `core/src/session/turn.rs::run_turn` (line 297), an explicit
`loop { … }` (line 626) over **steps**. Each step: capture a step context (context manager builds
the prompt — `capture_step_context_with_required_mcp_servers`), sample the model through
`try_run_sampling_request` (`turn.rs:3278`) which opens a streaming `ModelClientSession` and
consumes `ResponseEvent`s (`turn.rs:3636+`: `Created`, `OutputItemDone`, `OutputItemAdded`,
`OutputTextDelta`, `ToolCallInputDelta`, `Reasoning*`, `Completed`, `RateLimits`…); tool calls are
dispatched to a `ToolRouter` built per step (`build_tool_router`, `turn.rs:2537`) and executed
through a `ToolCallRuntime`, with parallel fan-out via `FuturesOrdered` (`turn.rs:3429`
`in_flight`). If a follow-up is needed, tool outputs are fed back and the loop `continue`s; if not,
stop hooks run and the turn finishes (`turn.rs:1056+`).

**Dispatch point.** The model's function calls are the only dispatch — `ResponseEvent::OutputItemDone`
for a function-call item feeds the tool router; a text-only reply ends the turn or waits for a
retained prompt (`wait_for_retained_prompt`, `turn.rs:1286`). This is R22's `ToolCallReady`-only
discipline, one level up (Codex's dispatch is "the model emitted a function call", then the router
executes — the same single dispatch boundary). Approvals are emitted as `EventMsg::ExecApprovalRequest
| ApplyPatchApprovalRequest | RequestUserInput | ElicitationRequest` (`turn.rs:2859–2870`) and the
loop waits before executing the gated tool — approval is a gate on the dispatch, not a second
dispatch point.

**Turn boundaries / steering / pause.** A turn ends on `needs_follow_up == false` + stop hooks
(`turn.rs:1056`), or is interrupted via `Op::Interrupt`/`InterruptIfNoPendingInput { turn_id }`/
`SuspendTurnAndShutdown` (`protocol/src/protocol.rs:703` `Op` enum). Mid-run steering is
`turn/steer` (`turn.rs:340` `TurnSteerParams`, requires `expected_turn_id` and fails on
`NoActiveTurn`/`ExpectedTurnMismatch`/`ActiveTurnNotSteerable` — `turn_processor.rs:1398+`), which
queues input for the active turn to drain at the next boundary (`take_for_sampling`,
`turn.rs:634`); the steering queue is exactly S21's "steering queue injected at a batch boundary".
Cancellation is a `CancellationToken` threaded through sampling, tool waits and compaction, plus a
`SamplingInterrupt` (interrupt-at-boundary, `turn.rs:3400+`) and a `Feature::InterruptOnCancel`
(`turn.rs:3417`). `turn/settings/update` (`turn.rs:53`) changes a live turn's model/effort/reviewer
without restarting — a product convenience innervate has not committed to (no card).

**Compaction triggers.** `run_turn` triggers compaction at three phases via `run_auto_compact`
(`compact.rs`): pre-sampling (`run_pre_sampling_compact`, `turn.rs:1817`, e.g. on
`ContextWindowExceeded`), mid-turn (guardian budget retry, `turn.rs:1190`), and post-turn when the
token threshold is crossed (`turn.rs:1118+`). Strategies are separated:
`compact_token_budget.rs` ("skips model/server summarization and installs a fresh context window" —
the reset path), `compact_retained_tool_outputs.rs` (retain the latest tool output per resource —
**this is S20 verbatim**), `compact_remote_history.rs` (remote summarization), `compact_audio.rs`
(audio trimming). Compaction produces a `ContextCompaction` item (`item.rs`
`ThreadItemPayload::ContextCompaction`) so the fact is visible in history.

**innervate comparison.** R22 (`ToolCallReady` only) is the same single-dispatch discipline. D38's
`ContextPolicy` seam + `context_window_exceeded` terminal is Codex's compaction *without* the
summarization strategies; the loop already prunes before dispatch. The new lessons are (a) the
three-phase trigger (pre/mid/post-turn) is a natural shape innervate's single pre-dispatch prune
can grow into, and (b) `compact_retained_tool_outputs.rs` confirms **S20** (superseded-result
pruning) and (c) the steering queue + interrupt-at-boundary confirms **S21**. No new card; S20/S21
wording already matches.

---

## 5. Session/thread persistence and replay

**Verified.** Persistence is split across three crates with a clear division of labour.

- **`thread-store`** (`thread-store/README.md`): the storage boundary. `ThreadStore` trait with
  `append_items` (raw canonical history append, no metadata inference) and
  `update_thread_metadata` (the *only* metadata write). `LiveThread` wraps active-session
  persistence (applies the rollout policy, appends history, then patches metadata). `LocalThreadStore`
  persists history through `codex-rollout` JSONL files and queryable metadata through the SQLite
  **`state`** database when present. The store is explicitly "local or in-memory; other
  implementations may live outside this repository."
- **`rollout`** (`rollout/src/recorder.rs` etc.): the local JSONL writer (`RolloutRecorder`), plus
  list/metadata/search/compression/`state_db.rs`/`writer_lock.rs` (single-writer lock) and a
  `reverse_jsonl_scanner.rs` for backward reads. A thread is one rollout file; `thread/resume`
  and `thread/fork` accept either `thread_id` or a `path` (rollout path), `thread/resume` has an
  unstable `history` override for cloud.
- **`history`** (`history`): the in-memory/event envelope layer (`ResponseItemEnvelope`,
  `RolloutItem`) consumed by the context manager (`core/src/context_manager/`).
- **`rollout-trace`** (`rollout-trace/README.md`): an *opt-in* diagnostic bundle (`CODEX_ROLLOUT_TRACE_ROOT`
  env var) — "observe first, interpret later", raw ordered events reduced offline into a semantic
  graph (`state.json`), **same-binary replay only**, schema-versioned. Explicitly *not* telemetry and
  *not* the transcript.
- **`state`** (`state/migrations/`): SQLite migrations for thread_history, memory, queue,
  rollout_images, goals — the queryable metadata side of thread-store.

**What is stored / replayed.** The rollout JSONL holds canonical items (the 19-kind `TurnItem` /
`ThreadItemPayload` set) grouped by turn, plus lifecycle events; the SQLite state db holds
queryable thread metadata (name, section, project, read state, account scope). `thread/list`,
`thread/turns/list` (`thread.rs:2029`), `thread/items/list` (`thread.rs:2108`) page the stored
history with opaque forward/backward cursors and an `items_revision` for cache-coherent reuse
(`thread.rs:2053+`). `thread/fork` (`thread.rs:625`) forks by id or path and can truncate at
`last_turn_id`/`before_turn_id`; `thread/revert` (`thread.rs:1420`) and `thread/archive`/`delete`
complete the lifecycle.

**innervate comparison.** D30's `ConversationStore` is the transcript (memory/file, one id per
session); the run session log is `SessionStore`/`replay` (append-only NDJSON per run, `docs/reference.md`
"Session storage and replay"); `sessions.list` is the union of live registry + recorded logs. The
gaps Codex exposes, already booked as **S23**: (a) fork/branch to a new id (Codex has it, with
turn-truncation), (b) resume a committed transcript after an interrupted run (Codex's
`turn/interrupt` → `TurnStatus::Interrupted` → `recover_turn_if_idle`, `codex_thread.rs:809`), and
(c) export (Codex's items list + rollout path). Two wording notes for S23: Codex's fork supports
**fork-through-a-turn** (`last_turn_id`/`before_turn_id`) and **archive/delete** as separate from
fork — worth naming in S23's deliverable. The `rollout-trace` same-binary reduced-graph idea is a
diagnostic convenience (our `SessionStore::replay` already covers audit honesty); **no change**, it
is out of engine scope unless a later diagnostic card wants it.

---

## 6. What is product, not engine

**Verified — mark out of scope per D37 (`docs/decisions.md`), not a lesson.** Codex is a coding-agent
*product*; the following in `codex-rs` are product surface and must not be mistaken for engine
shape: skills (`core/src/skills*`, `prompts/`, base/developer instructions), hooks
(`core/src/hook*`, `session/hook*`), guardian auto-review (`core/src/guardian*`), plugins and
marketplace (`core/src/plugins*`), connectors/Apps (`core/src/connectors*`), code-mode runtime
(`core/src/code_mode*`, `tools/code_mode`), realtime voice (`protocol/src/realtime*`,
`session/realtime*`), memory citations (`protocol/src/memory_citation.rs`), projects/sections
(`thread_sections.rs`, `projects.rs`), account/model-provider management, feedback, Windows sandbox,
web search/image generation/sleep items. D37's clause 1 (no UI/TUI — a UI is a consumer over the
API) and clause 3 (no multimodal/media/artifact store) already foreclose all of these. The item
*kinds* that are engine-neutral and worth noticing are only: user/assistant message, function-call
output, tool call (command/MCP/dynamic), reasoning, and context-compaction — the rest is product.

---

## 7. Disposition table

| # | Lesson (severity) | Disposition | Reference |
|---|---|---|---|
| H1 | Turn/Item are first-class engine objects with ids and started/completed lifecycle; the event stream must say *which* item/turn a delta belongs to | **S21 wording note** (turn boundaries + item identity, not just `turn_start`/`turn_end` names) + **S23** (resume names the item/turn) | `thread_data.rs:402`, `item.rs:279/362`, `protocol.rs:2261/2269`; innervate `src/domain/event.rs` |
| H2 | Run protocol is **bidirectional JSON-RPC** (server→client requests suspend the turn; client answers), not one-way NDJSON | **S22 — change wording** to bidirectional JSON-RPC over stdio NDJSON, ids both ways, mirroring the socket's `approval.respond` semantics | `rpc.rs:1–33`, `common.rs:2022`, `stdio.rs`; `docs/reference.md` socket protocol |
| M1 | Approval is one kind of one server→client request envelope (command/fileChange/permissions/userInput/MCP-elicitation share one mechanism) | **S18b** (kinded envelope, already booked) + **S24** (elicitation kind) — confirms, no new card | `common.rs:2022`; `item.rs:76/1855/2081`; `protocol.rs:4743` default-deny |
| M2 | Turn status is a four-state enum incl. `Interrupted` (cancellation is a named outcome, not a broken run) | **S21/S23** — fold "interrupted" into turn boundaries and resume; no new card | `turn.rs:36`; `codex_thread.rs:809` `recover_turn_if_idle` |
| M3 | Steering = queue input for the active turn, drained at the next boundary (`expected_turn_id` guard); interrupt-at-boundary | **S21** — confirms wording (steering queue at batch boundary, cancel unwinds) | `turn.rs:340` `TurnSteerParams`; `turn.rs:634`; `protocol.rs:703` `Op::Interrupt*` |
| M4 | Superseded-tool-result retention is a compaction strategy | **S20** — confirms (Codex's `compact_retained_tool_outputs.rs` is the same idea) | `compact_retained_tool_outputs.rs` |
| M5 | Compaction is a three-phase trigger (pre/mid/post-turn) with a `ContextCompaction` item; token-budget reset is a strategy, not a separate path | **no change** — D38's `ContextPolicy` + `context_window_exceeded` already cover the engine shape; phases are a future extension, not a card | `turn.rs:1817/1190/1118`; `compact_token_budget.rs` |
| L1 | Wide `pub use`-everything `lib.rs` + fused product surface in the runtime | **no change** — evidence that S18b's curated/privacy work (embedding review H2) is load-bearing, not cosmetic | `core/src/lib.rs:62–115`; `session/session.rs:142/2166` |
| L2 | Fork-through-a-turn (`last_turn_id`/`before_turn_id`) and archive/delete as distinct from fork | **S23 wording note** — name fork-truncation and archive/delete in the deliverable | `thread.rs:625` `ThreadForkParams`, `thread.rs:810/822` |
| — | Same-binary reduced diagnostic trace (rollout-trace) | **no change** — diagnostic convenience; `SessionStore::replay` covers audit honesty | `rollout-trace/README.md` |
| — | Skills, hooks, guardian, plugins, connectors, code-mode, realtime, memory, projects, marketplace, account management | **out of scope** (D37) | `docs/decisions.md` D37 |

---

## 8. Verdict

**What innervate should actually learn.** (1) Promote *turn and item identity* into the engine's
event vocabulary — a host that can resume, re-render or diff a run needs item ids and turn
boundaries, and Codex shows the settled way to express them (`thread_id`/`turn_id`/`item_id` on
every lifecycle and delta event). This is a wording refinement of S21/S23, not new surface.
(2) Adopt **bidirectional JSON-RPC** for the stdio protocol: S22 as currently worded (one-way
NDJSON + `prompt_result`) is insufficient for D41's request/response and S24's elicitation; the
socket already has the right semantics, S22 should be the same semantics over stdio. (3) Keep the
kinded host-request envelope: Codex's five server-request kinds are one mechanism, confirming H1
and S24. (4) Take Codex's monolith as the cautionary tale that validates D25/D37 and makes S18b's
curation real.

**Does the app-server shape change any existing card?** Yes, one: **S22** must be re-worded from
"commands in / events out NDJSON" to "bidirectional JSON-RPC over stdio NDJSON with ids both ways
and server-initiated host-requests (approval first, elicitation later)". It does **not** change
S18b's acceptance (the socket + in-process embed already satisfy it), and it does not change S19,
S20, S24 (confirmed, not changed). S21 and S23 get wording notes only.

**What was not read and why.** The sandbox/approval/security half is deliberately left to handoff
`02` (guardian, execpolicy, sandbox/policy, Windows sandbox, `exec`, `exec-server`,
`command_canonicalization`, `permissions/` in detail). Within this half I did not read: the TUI
(`codex-cli/`), `codex-rs/cli/`, the full `account_processor`/`config_processor`/`mcp_processor`
bodies, `core/src/tools/*` families (shell, file, mcp tool implementations), `core/src/guardian*`,
and the vendored schema-fixture/TS-export machinery — all product or out of the loop/protocol
scope. The `client.rs` provider adapter (4 069 lines) was read only at its interface
(`ModelClientSession`/`ResponseEvent` stream) — enough to place the dispatch point, not to audit
its transport internals.

---

## Verified vs inferred

**Verified by reading (file/line evidence inline above):** `app-server-protocol/src/rpc.rs`,
`lib.rs`, `protocol/v2/{thread,thread_data,turn,item,notification,common}.rs`,
`app-server-transport/src/transport/{stdio,mod}.rs`, `app-server/src/message_processor.rs` +
`request_processors/turn_processor.rs` (method dispatch, turn start/steer/interrupt, server-request
handling), `protocol/src/{protocol,items,approvals,request_user_input,request_permissions}.rs`,
`core/src/{lib.rs,codex_thread.rs,session/session.rs,session/turn.rs,session/startup.rs,compact.rs,
compact_token_budget.rs,compact_retained_tool_outputs.rs}`, `thread-store/README.md` +
`thread-store/src/store.rs`, `rollout/`, `rollout-trace/README.md`, `state/`, and innervate's
`docs/reference.md`, `docs/decisions.md` (D25, D30, D37–D42), `roadmap/ROADMAP.md` (S18b–S24),
`src/domain/{event,session}.rs`, and the two 2027-01-01 reviews.

**Inferred / not read line-by-line:** the exact bodies of `client.rs` and the tool families
(interface only); `guardian*`/`execpolicy`/sandbox internals (handoff 02); the TUI and
`codex-cli`; the account/config/mcp processor internals. Behaviour claims above are from the
protocol types and the loop's structure, which were read directly; where a claim rests on a
struct field doc rather than an execution path it is phrased as "declared"/"advertises".
