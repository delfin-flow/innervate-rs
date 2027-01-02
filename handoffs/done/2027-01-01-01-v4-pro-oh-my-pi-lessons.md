# oh-my-pi lessons review — loop/API surfaces, settled community interfaces, provider-level tricks

Status: done
Date: 2027-01-01
Model: v4-pro
Project: /development/innervate
Source session: flash (innervate, 2027-01-01)

## Task

Deep, read-only analysis of the oh-my-pi clone at `/development3/oh-my-pi` (MIT, fork of
pi-mono; cloned 2027-01-01). It is **not** a product to follow and **not** a Rust engine crate —
the analysis extracts **lessons** and the **loop/API interfaces settled in the community** that
innervate may be missing. Do not modify the clone; do not copy code into this repo.

Write one review file: `reviews/2027-01-01-oh-my-pi-lessons-review.md`, same family and shape as
the existing reviews (Verdict · What aligns · Lessons/gaps by severity · Scorecard · what it
implies for planning). Then commit it (`docs(reviews): add oh-my-pi lessons review`).

Read the boundaries, not the whole tree. Start from:

- `packages/agent/src/` — `agent-loop.ts`, `wire-tools.ts`, `sent-tool-definitions.ts`,
  `replay-policy.ts`, `output-budget.ts`, `live-steering.ts`, `pause.ts`, `compaction/`,
  `message-context.ts`, `tool-context.ts`, `tokenizer.ts`, `thinking.ts`, `speculative-execution.ts`,
  `types.ts`.
- `packages/ai/src/` — the provider-neutral seams (`types.ts`, `stream.ts`, `usage.ts`,
  `tool-effects.ts`, `provider-session-state.ts`, `dialect/`, `providers/` only for dialect-level
  patterns).
- `packages/coding-agent/src/` — only how the host exposes the runtime: RPC mode (`--mode rpc`,
  NDJSON frames), ACP, session manager (fork/branch/resume/export/`/fresh`), ask/elicitation.
- README sections: "Four entry points", "Prompt controls", "Session controls", "Primitives /
  Discovery / Extensibility", "Project inputs and trust". `packages/wire` for the wire protocol.

Answer these, with file/line evidence and a disposition for each lesson:

1. **Rust/TS boundary** — why accelerators there and the engine in TS; which parts are genuinely
   native (`crates/*`: shell, vfs, ast, edit, vcs, web, voice, predict); anything applicable to
   innervate's Rust choice.
2. **Engine seam / transport** — what the public surface is (Node SDK, RPC over stdio NDJSON,
   ACP, CLI), who owns loop/session/tool dispatch, and how a non-TS host drives it. Compare to
   innervate: Unix socket only + CLI + `mcp serve` (tool catalogue only); no stdio NDJSON run
   protocol, no ACP.
3. **Policy, approvals, budgets, audit, replay, telemetry** — what is present and at which layer
   (host TS vs agent loop). What is enforced vs left to the host.
4. **Host ↔ model interaction** — the `ask` tool / elicitation forms and ACP
   `session/elicit`/`session/request_permission`; innervate's only model→host interaction is
   per-call approval. What does a host-facing API need for host-input/elicitation?
5. **Mid-run control** — steering queue + provider live steering, the pause gate (where it polls),
   abort. innervate has cancel only. What is settled, what would it cost in innervate's explicit
   loop state machine (R22: `ToolCallReady` is the only dispatch point)?
6. **Session ops** — fork/branch/resume/export, restoring an interrupted turn, `/fresh` (reset
   provider stream state without changing the transcript). Compare to innervate D30/D39/D40.
7. **Context and wire hygiene** — compaction, tokenizer margins, output budget fitted to the
   remaining window (`output-budget.ts`), replay policy for provider errors/refusals
   (`replay-policy.ts`), wire-stable prefix commit (`wire-tools.ts`,
   `sent-tool-definitions.ts`: request head snapshot, standby/superseded withdrawn tool
   definitions, description-pruned tools), speculative execution (opposite of R22 — record the
   contrast, do not recommend adoption). innervate S18a landed D38–D40: a declared-window guard, a
   `ContextPolicy` seam (`prune`/`none`/host hook), per-turn `TurnUsage`, per-run system prompt.
   What is the gap, if any?
8. **Disposition table** — every lesson/item classified as: `S18b` (must shape the public API),
   `later card` (named), `out of scope` (per D37: media/capabilities outside the engine),
   `no change`. Reference innervate docs (`docs/reference.md`, `docs/decisions.md`) when claiming
   innervate lacks something — verify against the repo (S18a is implemented in `fa4f8f4`).
9. **Verdict** — what innervate actually learns; whether anything here changes S18b's public-API
   requirements; what was not read and why.

Constraints: analysis only — write and commit the review file; do not edit code, decisions,
roadmap or plan. No source-code dumps; name identifiers and describe behaviour in prose. State
what you verified versus what you inferred.

## Why this model

v4-pro: one-session synthesis across a ~1.3 GB TypeScript/Rust monorepo, extracting loop
semantics and API-shape lessons against innervate's R22 loop and D37–D41 decisions. The output is
design input to a public-contract freeze (S18b); flash is for mechanical edits, not this judgment.

## Context gathered

- `reviews/plan.md` — Focus 2 (oh-my-pi lessons, read-only; questions; "lessons only — not a new
  roadmap lane").
- `docs/decisions.md` — D37 (scope boundary: media/capabilities outside the engine), D38–D40
  (S18a, implemented), D41 (non-interactive approvals booked for S18b), D25 (crate is the engine),
  D30 (session transcript), D22 (refused call as typed result, loop continues).
- `docs/reference.md` — current surface: CLI, Unix-socket protocol, session storage/replay,
  conversation sessions, MCP edge, exit codes.
- `docs/proposal.md` — R7/R22 invariants.
- `/development3/oh-my-pi` — the clone (read-only). `Cargo.toml` workspace members;
  `packages/` = TS loop (`agent`, `ai`, `coding-agent`, `wire`, `tui`, `snapcompact`, …);
  `crates/natives` is the napi cdylib (`pi_natives.<platform>.node`).

## Handoff to v4-pro

Execute the task above against `/development/innervate` (project cwd `/development/innervate`).
Read-only on `/development3/oh-my-pi`; the only file you create is
`reviews/2027-01-01-oh-my-pi-lessons-review.md`. Commit the review, then complete this note per
`/development/llm_profiles/instructions/handoff/INSTRUCTION.md` (`Status: done`, `## Result`
naming the review path and commit, `git mv` to `handoffs/done/`, commit).

## Result

Analysis complete. Read the oh-my-pi boundaries (agent loop/host hooks, provider-neutral seams,
ACP/RPC/session surfaces, wire/context/tokenizer hygiene) and wrote the lessons review.

- **Output:** `/development/innervate/reviews/2027-01-01-oh-my-pi-lessons-review.md`
- **Commit:** `3af1e6b docs(reviews): add oh-my-pi lessons review`

Key verdict: nothing resizes S18b; one finding (H1) *shapes* it — D41's approval request/response
should be specified as a general host-request/answer envelope so a later elicitation card is
additive. Follow-ons cluster into one "host-driving surface" story (stdio NDJSON run protocol +
pause/steering at the batch boundary) and two context-hygiene cards (fitted output cap on the
genai adapter; superseded-tool-result pruning inside `PruneContextPolicy`). Speculative execution
and provider live steering recorded against adoption (R22/D37 stand).

Usage: 3755528 tokens total; $0.431230
