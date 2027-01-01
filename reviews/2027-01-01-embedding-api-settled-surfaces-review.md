# Review — embedding-API settled surfaces: what the ecosystem has converged on, and the S18b public-API minimum

**Date:** 2027-01-01
**Scope:** read-only prior-art synthesis for the S18b embedding seam (`roadmap/ROADMAP.md`,
`reviews/plan.md` Focus 1). Reads handoff 01's oh-my-pi lessons first, then checks the public
protocol/engine prior art the brief names — MCP 2026-07-28, ACP (Zed), Rig, `llm-tool`,
`agent-framework-core`, Octos — against innervate's current `contracts/` + `domain/` surface.
**Method:** static reading with file/line evidence; no code written, no decisions/roadmap/plan
edited. Third-party identity verified before any claim is relied on; anything not verified is
labelled inferred or unreachable.

---

## Verdict

The ecosystem has **not** settled on one engine surface; it has settled on a **small number of
recurring shapes**, and innervate already implements most of them. The settled shapes are: (1) a
run entry of the form *request in → stream of events → one terminal result*, cancellable by token;
(2) a **single kinded host-request/answer envelope** for model→host interaction — MCP's
`elicitation/create` and ACP's `session/request_permission` are the same envelope with a different
kind/action, and approval is one instance of it; (3) stdio JSON-RPC/NDJSON as the *expected*
language-agnostic transport (with HTTP/WebSocket still in flight, not settled); (4) a tool surface
that is a **typed trait carrying (name, description, JSON Schema) + an async call**, registered in
a catalogue — with effect/approval metadata *not* part of the mainstream trait; (5) usage/cost
shaped by the OTel GenAI conventions; (6) an engine-owned transcript with fork/branch/resume as
host conveniences layered above it.

innervate's R22 loop, its `Tool` contract, `RunService` entry, `RunEventKind` vocabulary,
`ErrorCode` taxonomy and `Usage`/`SessionEntry` audit types are all **already the settled shape**.
The S18b work is therefore not a redesign but a **curation plus one seam decision**: (a) make the
public crate surface actually public (today `lib.rs` publishes `boot`, `components`, `facades`,
`registry` and the conformance suite imports `components::run_loop::RunLoop` — the precise
violation D36 L3 deferred to S18b); and (b) shape D41's approval request/response as a **general
host-request/answer envelope** whose first kind is approval, so a later elicitation kind is
additive rather than a second protocol (handoff 01's H1). Neither changes the S18b **acceptance**;
the second is a wording clarification on one deliverable phrase.

Findings: **2 high, 4 medium, 2 low** (see §1–§8; high = H1 the kinded envelope, H2 the
not-actually-curated public surface). Nothing here weakens R7/R22/R20/D17.

---

## 1. Run entry and lifecycle

**Settled shape (verified).** Every prior art exposes the same skeleton, and none exposes its loop
internals as the API:

- **MCP** runs a single `tools/call`/`prompt` request and returns a result (or a stream of
  notifications with a terminal); cancellation is a `notifications/cancelled` request.
- **ACP** (`docs/protocol/v1/prompt-turn.mdx`, `cancellation.mdx`): one prompt turn → events →
  a terminal turn end; the turn is cancellable mid-stream, and cancellation is a first-class
  outcome the agent must surface (a cancelled turn is a `"cancelled"` outcome, not a broken one).
- **Rig** (`rig-agent`) wraps a run in an agent object that yields a stream/future and is
  cancellable; **vendor SDKs** (Claude Agent SDK, OpenAI Agents SDK, Vercel AI SDK — general
  shape, not source-verified this session) are all `run(input) → stream of typed events → one
  RunResult`, with an abort/cancel handle.
- **oh-my-pi** (handoff 01): the same, plus a *pause gate* and a *steering queue* — which handoff
  01 already classified as **not settled** (product conveniences, `M2`).

**innervate already has this.** `RunService::run(RunRequest, CancellationToken) -> RunEventStream`
(`src/contracts/run_service.rs`), `RunEvent` with per-run `seq`, terminal
`RunFinished | RunFailed | RunCancelled` (`src/domain/event.rs`). Cancellation is threaded through
the provider and tool waits (`tokio_util::CancellationToken`). The loop is the explicit state
machine R22 demands; `ToolCallReady` is the only dispatch point.

**What a host-facing Rust API must expose** to drive one run without reading internals:

1. `RunRequest` (all run inputs, already present — messages, tools, policy snapshot, budget,
   limits, pricing, selection overrides, session id, system prompt, context policy + windows).
2. `RunEvent`/`RunEventKind` (the event stream, already present).
3. A cancellation handle (`CancellationToken`, already the argument).
4. **A public constructor** for the loop — this is the one missing piece (H2 below). Today a host
   reaches `components::run_loop::RunLoop::new(…)` through an internal module; there is no curated
   entry that does not import `components`.

**Pause/resume/steering** (handoff 01 `M2`): a pause gate is a poll at the same two boundaries the
loop already checks for cancellation; a steering queue is a batch-boundary injection. Both are
cheap but **later cards**, not S18b — S18b's acceptance needs cancellation only, which exists.

---

## 2. Host ↔ model interaction (elicitation and approval)

**Settled shape (verified).** The single most important convergence, and it confirms handoff 01's
H1: **one request/answer envelope, kinded, call/session-keyed, async, expiry-bearing, default
deny** — with the answer as a discriminated outcome.

- **MCP 2026-07-28** (`docs/specification/2026-07-28/client/elicitation.mdx`): `elicitation/create`
  delivered inside `InputRequiredResult` (the **MRTR** = Multi-Round Trip Requests pattern,
  `basic/patterns/mrtr`). Two modes — `form` (JSON-Schema-validated structured input) and `url`
  (out-of-band/sensitive). The answer is `action: "accept" | "decline" | "cancel"`. Approval is
  explicitly the degenerate case: *"To ask only for approval, use `"properties": {}`"*, and the
  accepted response is `"content": {}`. Clients advertise support via an `elicitation` capability;
  a server **MUST NOT** request an unsupported mode, and must handle decline/cancel.
- **ACP** (`docs/protocol/v1/elicitation.mdx`): `elicitation/create`, *"based on the locked MCP
  2026-07-28 release-candidate elicitation specification"*, same form/url modes. Separately,
  **`session/request_permission`** (`docs/protocol/v1/tool-calls.mdx`) is the approval instance:
  a request carrying `sessionId` + `toolCall`, a set of `PermissionOption`s
  (`allow_once | allow_always | reject_once | reject_always`), answered
  `outcome: selected {optionId}` or `cancelled`. Note ACP ships **two methods that are one
  envelope**: `elicitation/create` (structured answer) and `session/request_permission`
  (allow/reject), the same way D41's approval and a future `ask` would be one envelope with two
  kinds.

**innervate today.** `ApprovalRequired` event → `approval.respond {run_id, call_id, token,
outcome}`; outcomes `approved | approved_for_run | auto_approved | denied` (the daemon's own
`expired` is not client-sendable); default-deny on timeout/disconnect; `ApprovalRequest` carries
the canonical resource, effect class, reason, expiry and a nonce token
(`src/domain/approval.rs`). D41 books the API form as a durable request/response — but the wording
frames it as *approvals*, not *host input*.

**Recommendation / justification.** The **envelope** belongs to S18b; the **elicitation kind**
does not. Concretely, the S18b implementation should give the approval request/answer a kind field
now (e.g. a `#[serde(default)] kind` on the request, defaulting to `approval`, and read the answer
as an already-summed outcome), so that a later `elicitation` kind reuses the same id/expiry/audit
path and *adds* an answer variant instead of adding a second protocol. This is the cheapest way to
honour D41's own foreclose clause ("a second, parallel audit path for API answers") without
shipping a full elicitation surface S18b's acceptance does not ask for (no form/url modes, no
schema validation, no decline/cancel UX). Shipping `ask` itself is a **later card**.

---

## 3. Transport

**Settled shape (verified).** stdio JSON-RPC/NDJSON is the expected *language-agnostic* transport;
HTTP/WebSocket is **still in flight, not settled**.

- **ACP** `docs/protocol/v1/transports.mdx`: "JSON-RPC … UTF-8", and "The protocol currently
  defines one transport … **stdio**". A remote Streamable HTTP transport *"is being specified in
  the transport RFD"* — i.e. **not the standard today**. `llm-tool-mcp` serves MCP over stdio,
  TCP *or* Unix sockets. MCP's own second transport is Streamable HTTP (still newer/less settled
  than stdio).
- **oh-my-pi** (handoff 01 `M1`): `--mode rpc` (NDJSON commands in / events out, `prompt_result`
  per run) plus ACP, over a socket.

**innervate today.** Unix socket only (versioned handshake, `runs.start/attach/cancel/status`,
`tools.list`, `sessions.list`, `approval.respond`) plus in-process embed plus `mcp serve` (export
only). D25 keeps the crate primary and the binary a thin host.

**Recommendation.** A language-agnostic **stdio NDJSON run protocol is a later card** (handoff 01
`M1`), not S18b — S18b's host classes are the in-process embed (Rust) and the existing socket
(non-Rust process isolation), both already present. A compose-deployed service or a non-Rust host
minimally needs either the socket (mount the runtime dir / a volume) or, for a Rust host, the
crate; stdio NDJSON is a cheap follow-on because it is only a re-framing of the event stream the
socket already carries. HTTP/WebSocket is the **cross-OS transport card** D35 already names, not
S18b.

---

## 4. Session

**Settled shape (verified via handoff 01 `M3`).** An engine-owned transcript is the invariant;
fork/branch/resume/export are **host conveniences layered on it**, and a provider-stream reset
(`/fresh`) exists only because pi's providers hold server-side state.

**innervate today.** D30 gives an engine-owned transcript (`ConversationStore::load/save`,
`RunRequest.session_id`, `session_busy`, failed/cancelled-run-never-saves); D39 adds per-turn
usage entries; D40 makes the system prompt a per-run field stripped from the stored transcript.

**What the public API must express now:** `session_id` on `RunRequest` (already there) and the
`ConversationStore` contract itself (already a contract) so a host can own or export the
transcript; `Message`/`MessageContent` re-exported so a host can build/read one. **Nothing else.**
Fork = "copy the store under a new id", resume = "the last committed transcript is already
resumable", export = "walk `ConversationStore`" — all **later cards**. `/fresh` is a **no-change
now** item with one recorded obligation: if a future provider adapter gains server-side state, the
`Provider` contract must be able to drop it without touching the transcript (handoff 01 `M3d`).

---

## 5. Tool and capability registration

**Settled shape (verified).** The Rust idiom is a **typed trait with (name, description, JSON
Schema) plus an async call**, registered in a catalogue; schemas are JSON Schema everywhere;
effect/approval metadata is *not* part of the mainstream trait.

- **Rig** (`0xPlaygrounds/rig`, `rig-core` 0.48.0): a `Tool` trait yielding a definition
  (name/description/parameters JSON Schema) plus an async call, with a tool catalog/registry in
  `rig-agent`.
- **`llm-tool`** (`domenukk/llm-tool` 0.10.8): `#[llm_tool]` turns a Rust fn into a tool (doc
  comments become name/description/param descriptions), validated before call;
  `ToolRegistry::definitions()` (serialisable name/description/schema) + `dispatch(name, json,
  ctx)`; an optional MCP server exposes tools/prompts/resources over stdio/TCP/Unix socket.
- **`agent-framework-core`** (`codehalwell/agent-framework-rs` 0.18.1, a Microsoft Agent Framework
  re-implementation): tools as one of the core abstractions beside messages, chat clients, agents,
  threads, middleware.
- **Octos** (`octos-org/octos`, Apache-2.0, Rust): identity verified; not read in detail, so no
  trait-level claim is made here.

**innervate's `Tool`** (`src/contracts/tool.rs`) is exactly this shape and richer where it counts:
`id/name/description/input_schema` + async `execute`, **plus** `effect()` (R11: class, external
network, credential-bearing, idempotent), `resource_field()` (the canonicalise-then-authorise
argument, R14), and `execute` receives the host's `ResourceLimits` and a `CancellationToken` — so
authority comes from the snapshot, never the tool's guess. That extra is innervate's
differentiator, not a deviation to remove.

**Recommendation.** Keep the `Tool` trait and `ToolCatalog` as-is and re-export them as the
curated tool surface. Do **not** add approval/permission metadata to `Tool` (approval is per-call
policy, already in `Policy::authorize` + `ApprovalSource`); do **not** publish the internal tool
families (`fs.*`, `process.run`, `git.read`, `http.get`) as the crate API — they are the CLI/daemon
catalogue, the example host demonstrates the *shape*, and the crate API is the trait the host
implements.

---

## 6. Policy, budgets, audit, usage

**Settled shape (verified).** OTel GenAI conventions for usage (handoff 01 confirms oh-my-pi
implements `gen_ai.operation.name`/`gen_ai.usage.*`, and D39 already adopted the same field
semantics); budgets/approvals are host-owned policy at a layer *above* the loop; audit/replay is
engine-owned and append-only.

**innervate's existing types and their disposition for S18b:**

| Type | Where | S18b disposition |
|---|---|---|
| `PolicySnapshot`, `PolicyDecision`, `ResourceLimits` | `domain/policy.rs` | **public** (re-export) — the per-run snapshot is the embedder's policy boundary |
| `Policy` (trait) | `contracts/policy.rs` | **public** — the authorize hook |
| `ApprovalSource`, `ApprovalRequest`, `ApprovalOutcome` | contracts/domain | **public** — the answer hook + the request/answer pair (H1 kinded) |
| `ContextPolicy` (trait), `ContextOutcome`, `ContextPolicyMode`, `ContextWindowTable` | contracts/domain | **public** — already the S18a hook |
| `Budget`, `Limits`, `PricingTable` | `domain/budget.rs`, `domain/config.rs`, `domain/pricing.rs` | **public** (re-export) — budget stop is a typed `budget_exceeded`/`budget_unenforceable` `RunFailed` already |
| `Usage` | `domain/usage.rs` | **public** — OTel-GenAI-shaped; the host emits spans itself, the engine only reports the data |
| `SessionEntry`, `SessionEntryKind`, `SessionState`, `Session`/`SessionStore` | contracts/domain | **public** — audit/replay export is `SessionStore::replay` |
| `Error`, `ErrorCode`, `Exit`, `StopReason` | `domain/error.rs`, `domain/exit.rs`, `domain/event.rs` | **public** — the error taxonomy is the scripting contract |
| `RunEvent`, `RunEventKind`, `RunOutcome` | `domain/event.rs` | **public** — the event vocabulary |
| `ModelSelection`, `Effort` | `domain/request.rs`, `domain/effort.rs` | **public** — per-run selection |
| `Message`, `MessageContent`, `Role` | `domain/message.rs` | **public** — transcript + request input |
| `ToolId`, `ToolCall`, `ToolArguments`, `ToolResult`, `Effect`, `EffectClass` | `domain/tool.rs`, `domain/effect.rs` | **public** — the loop's neutral vocabulary |
| `Provider`, `ProviderEvent`, `ProviderIdentity` | `contracts/provider.rs` | **public** — a host that brings its own provider |
| `RunService` | `contracts/run_service.rs` | **public** — the run entry |
| `ConversationStore`, `SessionStore` | contracts | **public** — transcript/audit ownership |
| `registry`, `boot`, `components`, `facades`, `commands`, `testsupport` | `lib.rs` | **make private / doc-hidden** (H2) |
| `protocol` (socket wire), `transport`/`control`/`daemon` | `domain/protocol.rs`, contracts | **internal / `cli`-gated** — not the crate API |

**No new public type is needed for S18b.** Budget stop as a typed result, audit/replay export and
usage reporting already exist; S18b is *re-export + privacy*, plus the one kinded-envelope field
(H1).

---

## 7. Recommended S18b public-API minimum

**Entry points (curated, no internal imports):**

1. `run(request: RunRequest, cancel: CancellationToken) -> RunEventStream` — via a re-exported
   `RunService` implementor and a **public constructor**. The minimal honest shape is a curated
   `RunLoop::new(provider, policy, transform, approval, clock, session_store, conversations, fs)`
   re-export (it already exists at `components/run_loop.rs:69`), plus small convenience defaults
   for the collaborators a domain host does not care about (identity `Transform`, system `Clock`,
   memory `SessionStore`/`ConversationStore`, null `Fs`). Do **not** publish the registry/boot
   wiring: R7 keeps `boot` the only registrar for the *shipped* binary; the embed path uses the
   documented constructor, not the registry.

**Types re-exported:** the full list in §6's table ("public" rows) — contracts and domain types
only. Nothing from `boot`/`components`/`facades`/`registry`.

**Event/error enums:** `RunEventKind` (unchanged), `ErrorCode`/`Error` (unchanged), `StopReason`
(unchanged). No new event family. The D41 request/response reuses the existing
`ApprovalRequired`/`ApprovalResolved` events and the `approval.respond` method.

**Hooks (the "ContextPolicy, approvals/elicitation" set):** `Policy` (authorize), `ApprovalSource`
(in-process answer; `ApprovalRegistry` stays the cross-process half, `cli`-gated), `ContextPolicy`
(already), `Transform` (already), `Provider` (already). No new hook; the H1 change is a **kind
field** on the approval request/answer, not a new hook.

**Curated-surface mechanics (H2):** `lib.rs` must stop publishing `boot`, `components`, `facades`,
`registry`; re-export the curated set from a top-level API module (or a `pub use` prelude). The
conformance suite currently imports `innervate_rs::components::run_loop::RunLoop` and
`innervate_rs::components::session::MemorySession` (`tests/run_service.rs`) — those imports move to
the public constructor / a memory-store default, which is the concrete test-visible cost of D36 L3.

**Not in S18b — later cards (handoff 01 dispositions, unchanged):**

- stdio NDJSON run protocol (`M1`).
- pause gate + steering queue at the batch boundary, with `turn_start`/`turn_end` (`M2`+`L3`).
- fitted output cap to the remaining window (`H2`, on the `genai` adapter).
- superseded-tool-result pruning inside `PruneContextPolicy` (`M4`).
- session fork/branch, resume-interrupted-turn, export (`M3`).
- elicitation/`ask` as a shipped capability (the **envelope** is S18b-shaped; the **kind** is not).

**Never / out of scope:**

- provider live steering (`M2b`, provider feature; D37).
- `interruptible` tools / per-tool steering signal (`L4`, host-tool authoring).
- speculative execution (`L5` — the community builds it, but it dispatches from a partial call and
  R22 forbids it; recorded against adoption).
- speaking ACP as a protocol (its envelope *lessons* are adopted; ACP itself is a consumer).
- multimodal content, media/artifact stores, output manifests (D37).
- an OTel SDK/exporter dependency inside the engine (usage is a data type; emitting spans is the
  host's).
- HTTP/WebSocket transport now (the cross-OS card D35 names).

---

## 8. Verdict

**No line of the S18b acceptance changes.** The card's acceptance — *"domain-tool example host
(not shell/filesystem): allowed call, denied call returned to the model as a typed result with the
run continuing, budget stop, approval answered non-interactively and refused on expiry, `replay`
excerpt; `just check` + `just integration` green"* — is satisfied by the existing loop, types and
contracts, plus the curation and the domain-tool example host. Nothing in the prior art requires a
new acceptance criterion.

**One deliverable phrase needs a scoping note, not an acceptance change.** The deliverable
*"durable approval request/response (default-deny, expiry, reason)"* should be read — and ideally
annotated on the card — as **"a durable host-request/answer envelope (call-keyed, expiry,
default-deny, one audit path) whose first kind is approval"**, per handoff 01 H1 and §2 above.
This is the difference between a future elicitation being *an additive answer kind* and it being *a
second parallel protocol* that D41 clause 4 explicitly forecloses. It costs one `kind` field now.

**Two mechanics the card should carry internally so the work does not rediscover them:** (i) the
curated surface is not cosmetic — `lib.rs` currently publishes `boot`/`components`/`facades`/
`registry` and the conformance suite imports `components::run_loop::RunLoop` +
`components::session::MemorySession`, so S18b must introduce a public run-entry constructor and
re-point those imports (H2); (ii) the `Tool` trait already *is* the settled shape plus the effect
declaration — S18b should re-export it, not redesign it.

---

## Disposition table

| # | Surface | Disposition | Reference |
|---|---|---|---|
| H1 | Kinded host-request/answer envelope (approval first) | **S18b** — add a kind field to D41's pair | MCP `elicitation/create`; ACP `request_permission`; D41 |
| H2 | Curated public surface is not yet curated (lib.rs publishes internals; tests import `components::`) | **S18b** — make internals private + add a public run-entry constructor | D36 L3; `lib.rs`; `tests/run_service.rs` |
| M1 | stdio NDJSON run protocol | later card | ACP transports; oh-my-pi `--mode rpc` |
| M2 | Pause gate + steering queue + `turn_start`/`turn_end` | later card | oh-my-pi `pause.ts`; R22 untouched |
| M3 | Session fork/branch/resume/export; `/fresh` | later cards; `/fresh` no-change | D30 transcript already present |
| M4 | Superseded-tool-result pruning | later card | inside `PruneContextPolicy` |
| M5 | Fitted output cap | later card | `genai` adapter; D38 guard stays terminal |
| L1 | Elicitation/`ask` as a shipped capability | later card (kind, not envelope) | MCP form/url; H1 widens |
| L2 | Effect/approval metadata in the `Tool` trait | no change — keep in `Effect` + `Policy` | R11/R12/R13; Rig/llm-tool omit it |

---

## Verified vs inferred

**Verified by reading:** MCP `docs/specification/2026-07-28/client/elicitation.mdx` and the MRTR
pattern reference (`basic/patterns/mrtr` = Multi-Round Trip Requests); ACP
`docs/protocol/v1/{elicitation,tool-calls,transports}.mdx` (`elicitation/create` based on the
locked MCP 2026-07-28 RC; `session/request_permission` with `allow_once|allow_always|reject_once|
reject_always`; JSON-RPC 2.0 over stdio UTF-8, Streamable HTTP "being specified" in an RFD);
crates.io identities and repos for `rig-core` 0.48.0 (`0xPlaygrounds/rig`), `llm-tool` 0.10.8
(`domenukk/llm-tool`, `#[llm_tool]` + `ToolRegistry` + optional MCP server),
`agent-framework-core` 0.18.1 (`codehalwell/agent-framework-rs`), and `octos-org/octos`
(Apache-2.0, Rust); innervate's `lib.rs`, `contracts/*`, `domain/*`, `components/run_loop.rs`,
`tests/run_service.rs`, `docs/decisions.md`, `docs/reference.md`, `roadmap/ROADMAP.md`, and the
handoff-01 review (`reviews/2027-01-01-oh-my-pi-lessons-review.md`) including its verified oh-my-pi
read.

**Inferred / not source-verified this session:** the exact current tool/permission API shape of
the vendor SDKs (Anthropic Claude Agent SDK, OpenAI Agents SDK, Vercel AI SDK) — stated only at the
well-known run/stream/permission-hook level; Octos's trait-level details (identity verified, internals
not read); Rig's tool-trait field names (shape verified via the repo tree, exact signature not read).
**Unreachable:** nothing — network was available; all named sources resolved. (`octos-core` is not
a crates.io crate; the Octos identity is the `octos-org/octos` workspace, which is what "Octos"
resolves to.)
