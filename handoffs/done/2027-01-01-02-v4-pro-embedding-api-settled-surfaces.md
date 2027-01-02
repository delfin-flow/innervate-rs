# Embedding-API prior art — loop/API surfaces settled in the community, input for S18b

Status: done
Date: 2027-01-01
Model: v4-pro
Project: /development/innervate
Source session: flash (innervate, 2027-01-01)

## Task

Second analysis in the batch, **after** handoff `01`. Write one review file:
`reviews/2027-01-01-embedding-api-settled-surfaces-review.md` — what the public ecosystem has
settled for embedding an agent engine behind a host API, and the recommended public-API minimum
for **S18b** (`roadmap/ROADMAP.md`), with an explicit "not in S18b" list. Then commit it
(`docs(reviews): add embedding-API prior-art review`).

Read first, in this order:

- `reviews/2027-01-01-oh-my-pi-lessons-review.md` (handoff 01 output — the dispositions and
  lessons it found, especially the items classified `S18b`).
- `reviews/plan.md` — Focus 1 item 1 (S18b scope: host-registered typed `Tool`s, per-run
  `PolicySnapshot`, run entry, events, errors; curated public surface — internal layers not the
  published API; blocking findings; domain-tool example host).
- `docs/decisions.md` — D37 (engine + API shape; capabilities/media outside), D41 (durable
  non-interactive approvals), D25 (crate is the engine, binary a thin host), D22 (refused call as
  typed result), D30 (session transcript), D36 (JigsawFlow compliance; L3 curated surface belongs
  to S18b).
- `docs/reference.md` — current CLI/socket protocol, session/replay, conversation sessions.
- `/development3/oh-my-pi` — only where the review in 01 needs a closer look.

External sources: use the network if available (clone read-only into `/development3/` for
third-party code, never into `/development/innervate`), otherwise work from what is locally
readable; **record which sources were verified and which were not reachable**. Candidate prior
art: MCP spec (elicitation / MRTR, 2026-07-28 stable), ACP (agent-client-protocol, Zed), pi-mono
(`badlogic/pi-mono`), Rig, Octos, vendor SDKs (Anthropic Claude Agent SDK, OpenAI Agents SDK),
Vercel AI SDK, `agent-framework-core`, `llm-tool`. Verify repository/crate identity before
relying on a claim — do not cite unverified facts.

Questions:

1. **Run entry and lifecycle** — request in → stream of events → terminal result; cancellation;
   pause/resume; steering. What is the common shape across the prior art? What does a
   host-facing Rust API need to expose so a caller can drive one run without reading internals?
2. **Host ↔ model interaction** — elicitation/question (`ask`, MCP MRTR, ACP `session/elicit`),
   approvals/permissions (`session/request_permission`), default-deny, expiry, reason. S18b
   already books durable approval request/response (D41); is host-input/elicitation part of the
   S18b API or a later card? Justify.
3. **Transport** — Unix socket vs stdio NDJSON RPC vs HTTP/WebSocket vs ACP. innervate has a
   Unix socket only; D25 keeps the crate primary and the binary a thin host. Is a
   language-agnostic stdio/NDJSON run protocol part of S18b, a later card, or out of scope? What
   does a compose-deployed service or a non-Rust host need minimally?
4. **Session** — transcript ownership, fork/branch, resume after interruption, export, provider
   stream reset (`/fresh`). What must the public API express now (D30 + D39/D40 exist)?
5. **Tool and capability registration** — typed trait, schema, effect class, approval metadata,
   resource declaration, read-only/idempotent flags; what is idiomatic and settled in Rust
   engines (Rig, Octos, `agent-framework-core`, `llm-tool`) and what should innervate's public
   `Tool` surface look like as a curated crate API?
6. **Policy, budgets, audit, usage** — the surfaces an embedder expects: per-run policy snapshot,
   usage/cost reporting (OTel GenAI conventions), audit/replay export, budget stop as a typed
   result. Check innervate's existing types (`domain/`, `contracts/`) for what should be public,
   re-exported, or kept internal.
7. **Recommended S18b public API minimum** — a concrete list: entry points, types re-exported,
   event/error enums, hooks (`ContextPolicy`, approvals/elicitation), plus `not in S18b / later
   card / never` lists. Keep to the curated-surface rule (internal modules private; D36 L3) and
   innervate's invariants (R7 contracts pure, R22 explicit state machine, R20 fail-closed).
8. **Verdict** — does anything here change the S18b card's acceptance as written in
   `roadmap/ROADMAP.md`? If yes, say exactly which line and why.

Constraints: analysis only — write and commit the review file; no code, no edits to decisions,
roadmap or plan. No source-code dumps. State verified vs inferred, and what was unreachable.

## Why this model

v4-pro: cross-project API synthesis plus a public-contract recommendation (what to publish,
what to keep internal, what to defer) — judgment with lasting cost if wrong. Runs on the output
of handoff 01 and feeds the S18b story card; flash is not appropriate for the design call.

## Context gathered

- `reviews/plan.md` Focus 1 (S18b scope, acceptance) and Focus 2 (handoff 01).
- `docs/decisions.md` D36/D37/D41/D25/D30/D22; `docs/reference.md` current wire protocol and
  session surfaces; `roadmap/ROADMAP.md` S18b card.
- Existing review family in `reviews/` (method and verdict shape).
- Similar earlier code+docs review (`reviews/2026-12-31-llm-agent-architecture-review.md`) shows
  the "engine-owned vs host-owned" split style expected.

## Handoff to v4-pro

Execute the task above with cwd `/development/innervate`. Run after handoff `01` (read its review
first). The only file you create is
`reviews/2027-01-01-embedding-api-settled-surfaces-review.md`. Commit the review, then complete
this note per `/development/llm_profiles/instructions/handoff/INSTRUCTION.md` (`Status: done`,
`## Result` naming the review path and commit, `git mv` to `handoffs/done/`, commit).

## Result

Wrote `reviews/2027-01-01-embedding-api-settled-surfaces-review.md` (356 lines) and committed it
as `68797cc` (`docs(reviews): add embedding-API prior-art review`).

Verdict: no S18b acceptance line changes; one deliverable phrase ("durable approval
request/response") should be read as a general host-request/answer envelope whose first kind is
approval (handoff 01 H1), and the curated-surface work (D36 L3) is concrete — `lib.rs` still
publishes `boot`/`components`/`facades`/`registry` and the conformance suite imports
`components::run_loop::RunLoop`, so S18b needs a public run-entry constructor. Verified sources:
MCP 2026-07-28 elicitation + MRTR, ACP (elicit/request_permission/transports), Rig, `llm-tool`,
`agent-framework-core`, Octos; vendor SDKs noted as inferred/not source-verified. Output path:
`/development/innervate/reviews/2027-01-01-embedding-api-settled-surfaces-review.md`.

Usage: 3540621 tokens total; $0.409000
