# Use cases and future direction

Non-authoritative. `proposal.md` is the design contract; this file records intended uses beyond
the v1 engine surface so they are not lost (recorded 2026-12-29).

## Innervate's role, stated plainly

From the model provider's side, innervate is a host application that sends ordinary chat
completions requests. From the **host's** side, innervate is the engine that gives the model a
bounded set of real operations: the host registers capabilities (tools), the engine publishes
their catalogue with descriptions, gates each call through the host's policy, executes it in the
host's process/filesystem/network, transforms the result and audits the run. The model proposes;
the engine and the host's policy dispose.

Innervate is therefore the AI-assistant "control panel" only in the sense of the engine and
boundary — not a file-format toolkit. **Domain capabilities are host tools, not engine code:**

- processing a zip/PDF/etc. is done by a host tool (a `Tool` implementation registered via the
  crate) or by an allow-listed executable through `process.run` (argv-only); the host decides
  which exist, the model chooses from their descriptions, policy limits their resources/roots;
- "instructions to the model how to operate" live in the tool catalogue (name, description,
  schema, `[[expert]]` charter + required "Not for:" clause) — the engine publishes them with
  every request; a run-level system prompt is a per-run field (`--system-prompt` /
  `runs.start.system_prompt` / `RunRequest.system_prompt`; experts carry their own `system_prompt`).

Example (workstation assistant): a user asks for a project zip to be processed and returned with
fixed tests and updated docs. The host exposes the project root through `fs.*` with
`allowed_roots`, `process.run` with an allow-list (`git`, `cargo`, …) or a deterministic `zip` tool;
the model reads, edits, runs the checks and produces the archive; policy, budgets and approvals
bound what it can touch. The engine streams events back to the host/UI.

## 1. Internal expert service over private workspaces

**Vision.** An internal service lets colleagues ask an expert (agentic loop + a model) questions
about private workspaces without those workspaces ever being exposed wholesale. The model sees
the workspace only through declared tools and their results.

**Shape.** A host service embeds `innervate-rs` (or runs one daemon per workspace/tenant),
registers narrow workspace tools (or `fs.*` restricted by a per-run policy snapshot's
`allowed_roots`), publishes experts as `expert.<name>` tools, runs with a host-owned policy,
budgets and sessions, and returns the event stream/answer to an internal caller.

**What the engine gives today.** Run loop, tool registry and contracts, per-run policy snapshot,
fail-closed approvals (non-interactive), transformed results, per-run audit log + replay, budgets
(turns, tool calls, wall/tool deadlines, provider retries, tokens, cost, bytes, subprocess
rlimits), provider-limit handling, reasoning-only experts, long conversations (D30), MCP edge
adapters for tool import/export (D28).

**What a service must add.** HTTP/JSON transport (the `Transport` contract is the seam; only the
Unix socket transport exists), authn/authz and multi-tenancy (explicitly not engine goals),
per-request policy selection (today one policy profile per daemon boot; embedding the crate and
building a `PolicySnapshot` per request is the clean path), edge rate-limiting and deployment.
Embedding `RunService` in the service's HTTP handler is the natural shape; the daemon suits
long-lived local sessions.

**Relation to OpenRouter's Agent SDK** (`@openrouter/agent`: client-side multi-turn loops, tool
definitions, stop conditions, conversation state, MCP tools). Innervate is the Rust-native,
provider-neutral engine of the same loop shape with the host trust boundary built in: what the
model may never reach is decided by the host, not by the tool implementation. The differentiator
is the boundary, not the loop.

## 2. Long conversations and per-run model/effort switching

Delivered as S14 (D29) and S15 (D30): per-run model/provider/effort overrides across the crate,
daemon and CLI, and an engine-owned conversation transcript that a later run continues with
`--session <id>` — including switching the model/effort between runs of one conversation. The
provider returns completion ids, not conversation handles; the transcript is innervate's.

Future extensions (recorded 2026-12-29, not committed): **session forking** — branch a transcript
to a new session id (manual via the host, or automatic when a run diverges); **promoting repeated
work into experts** — extract a sub-transcript/topic into an `expert.<name>` charter so a later
run delegates to it; and **reusing previous sessions** as a cache-aware starting point (provider
prompt caching already rewards a stable prefix). All three build on the transcript store; none
changes the stateless provider contract.

## 3. A containerised agent service (docker + innervate)

A disposable container supplies the capability environment and OS isolation; innervate (library
or daemon) is the engine; a thin host HTTP service accepts a job — e.g. an uploaded zip — unpacks
it into a per-job workspace (`/work/<job>`), runs the loop with a policy snapshot whose
`allowed_roots` is that workspace, and returns the produced archive.

- Capabilities come from the image and the policy: `fs.*` scoped to the workspace; `process.run`
  allow-listing the image's tools (`zip`/`unzip`, `python3` with preinstalled libraries,
  `pandoc`/`libreoffice`); or deterministic `Tool` wrappers for the same operations registered
  through the crate. The tool descriptions and charters are the instructions the model sees.
- R17 note: a general interpreter (`python3 -c`, `sh -c`) is effectively script execution. In a
  disposable, workspace-scoped, network-limited container that is the intended sandbox, but a
  narrow wrapper tool is preferred where the operation is fixed.
- The chat-like web UI is a consumer: it streams `RunEvent`s over its own transport and does file
  upload/download outside innervate; long jobs use a conversation session (D30) and per-run
  model/effort overrides (D29). Multi-tenancy = one container per job/tenant, or per-tenant
  workspaces + policy snapshots — innervate itself has no auth, tenancy or HTTP transport.
- The host may supply a per-run system prompt (`RunRequest.system_prompt`, a `Message::system` in
  `RunRequest.messages`, `runs.start.system_prompt`, or `--system-prompt` on the CLI); it is
  placed at the front of each provider request and never stored in the conversation transcript (D40).

## 4. Other candidate directions (recorded, not committed)

- A thin CLI/assistant experience built as a **separate consumer** of `innervate-rs` (D25 — no
  TUI inside the engine crate).
- A hosted multi-tenant agent service (the expert service above, productised).
- MCP server/client adapter (S13) enabling the engine to sit in existing MCP ecosystems.
