# Codex CLI lessons 1/2 — core loop, thread/turn/item model, app-server protocol

Status: done
Date: 2027-01-02
Model: v4-pro
Project: /development/innervate
Source session: flash (innervate, 2027-01-02)

## Task

Deep, read-only analysis of the Codex CLI clone at `/development3/codex` (Apache-2.0, cloned
2027-01-02). Do not modify the clone; do not copy code into this repo; do not copy Apache-2.0 code
into innervate (BSD-3). This is the **first of two** Codex handoffs: the core loop and the
app-server protocol. The sandbox/approval/security half is handoff `02` — do not duplicate it,
cross-reference it instead.

Write one review file: `reviews/2027-01-02-codex-core-app-server-review.md`, same shape as the
existing reviews (Verdict · what aligns · lessons/gaps by severity with file/line evidence ·
disposition table against innervate's cards · what was read and what was not). Then commit it
(`docs(reviews): add Codex core + app-server lessons review`).

Read the boundaries, not the whole tree. Start from:

- `codex-rs/app-server/README.md`, `codex-rs/app-server-protocol/README.md` and
  `codex-rs/app-server-protocol/src/` (`protocol/`, `rpc.rs`, `lib.rs`),
  `codex-rs/app-server-transport/`, `codex-rs/app-server/` (src + tests), and if relevant
  `app-server-daemon`/`app-server-client`.
- `codex-rs/protocol/src/` and `codex-rs/core/src/` — `codex_thread.rs`, the `agent` module, the
  turn/loop files, `compact*.rs`, `history`, `skills`, `client*`, tools.
- `codex-rs/thread-store`, `codex-rs/rollout`, `codex-rs/rollout-trace`, `codex-rs/history`,
  `codex-rs/user-input`, `codex-rs/turn-milestones`, `codex-rs/state` — session/thread persistence,
  replay/rollout, turn boundaries.

Answer these, each with file/line evidence and a disposition:

1. **Thread / Turn / Item model.** What are the three objects, their ids, item kinds and explicit
   lifecycle events (started / incremental update / completed)? How do tool calls, approvals,
   artifacts and user input map to items? What does innervate's `RunEventKind`/`RunEvent` +
   `session` entries (`docs/reference.md`) lack or name differently?
2. **App Server protocol.** Bidirectional JSON-RPC over stdio: message framing, method
   namespace, request ids, server-initiated requests (approvals, elicitation/questions) with turn
   suspension until the client answers, cancellation/interruption, resumption, thread/turn
   lifecycle methods, streaming item updates. Which parts are settled interface (threads + turns +
   items + approvals over a bidirectional channel) and which are Codex-specific product surface?
   Compare with innervate's versioned Unix-socket protocol (`runs.start/attach/cancel`, events) and
   with the S22 later card (stdio NDJSON run protocol) — does the app-server shape change S22's
   wording, or does it argue for JSON-RPC with server→client requests rather than one-way NDJSON?
3. **Core runtime as a library.** How `core` is factored as a library/runtime: entry points,
   constructors, what is public vs internal, how config/auth/sessions/tools are injected; how a
   host embeds it. Compare with innervate D25 (crate is the engine) and S18b's curated public
   surface + public run-entry constructor (`reviews/2027-01-01-embedding-api-settled-surfaces-review.md`).
4. **Loop semantics.** Where the loop is, its explicit-vs-implicit state, the dispatch point, turn
   boundaries, cancellation, pause/steering (if any), and how compaction is triggered
   (`compact*.rs`, `compact_token_budget.rs`, `compact_retained_tool_outputs.rs`). Compare with
   innervate R22 (`ToolCallReady` only) and D38–D40 (S18a).
5. **Session/thread persistence and replay.** Thread store / rollout / history: what is stored,
   what can be replayed or resumed, IDs and lifetimes, export/import. Compare with innervate D30
   (`ConversationStore`), the run session log (`SessionStore`/`replay`) and later cards S23
   (fork/branch/resume/export).
6. **What is product, not engine.** Codex is a coding-agent product: skills, prompts, TUI,
   cloud/connectors etc. Mark clearly what is out of scope per D37 (capabilities/media outside the
   engine) so it is not mistaken for a lesson.
7. **Disposition table** for every lesson/item: `S18b`, `S19`–`S24` (existing later cards — name
   which, and whether the card's wording should change), `new later card` (name it), `no change`,
   `out of scope`. Reference innervate files (`docs/reference.md`, `docs/decisions.md`,
   `roadmap/ROADMAP.md`) when claiming a gap — verify against the repo.
8. **Verdict** — what innervate should actually learn; whether the app-server shape changes any
   existing card (S18b / S22 especially); what was not read and why.

Constraints: analysis only — write and commit the review file; do not edit code, decisions,
roadmap or plan. No source-code dumps; name identifiers and describe behaviour in prose. State
verified vs inferred.

## Why this model

v4-pro: one-session synthesis across a large Rust workspace focused on protocol/API shape and loop
semantics; the output feeds S18b's public-contract freeze and the S21/S22/S23 card wording. flash
is for mechanical work, not this design judgment.

## Context gathered

- The two 2027-01-01 reviews: `reviews/2027-01-01-oh-my-pi-lessons-review.md` (lessons/dispositions)
  and `reviews/2027-01-01-embedding-api-settled-surfaces-review.md` (settled API shapes; S18b
  minimum; the kinded host-request/answer envelope).
- `roadmap/ROADMAP.md` — S18b (embedding seam + host-request/answer envelope), S19–S24 later cards
  (fitted output cap, superseded pruning, mid-run control, stdio NDJSON, session ops, elicitation
  kind), portability lane D42 (core OS-free/executor-agnostic).
- `docs/decisions.md` — D25, D30, D37, D38–D42 (D41/D42 relevant).
- `docs/reference.md` — current CLI, Unix-socket protocol, session/replay, conversation sessions.
- `/development3/codex` — the clone (read-only). Apache-2.0; `codex-rs/` is the Rust workspace.

## Handoff to v4-pro

Execute the task above with cwd `/development/innervate`. Read-only on `/development3/codex`. The
only file you create is `reviews/2027-01-02-codex-core-app-server-review.md`. Commit the review,
then complete this note per `/development/llm_profiles/instructions/handoff/INSTRUCTION.md`
(`Status: done`, `## Result` naming the review path and commit, `git mv` to `handoffs/done/`,
commit).

## Result

Review written and committed: `reviews/2027-01-02-codex-core-app-server-review.md` (commit
`5297096` — `docs(reviews): add Codex core + app-server lessons review`). Covers the Codex core
loop + app-server protocol: thread/turn/item model with ids and lifecycle events, bidirectional
JSON-RPC over stdio with server-initiated approval/elicitation/dynamic-tool requests, the
monolithic `codex-core` runtime, the `run_turn` loop + compaction phases, and thread-store/
rollout/state persistence. Dispositions: S22 re-worded to bidirectional JSON-RPC (not one-way
NDJSON); S21/S23 wording notes (first-class turn/item identity, fork-through-a-turn); S20 and
S24 confirmed; S18b unchanged; product surface (skills/hooks/guardian/plugins/connectors/
realtime/memory) marked out of scope per D37. Hygiene guard green.

Usage: 9245157 tokens total; $0.734699
