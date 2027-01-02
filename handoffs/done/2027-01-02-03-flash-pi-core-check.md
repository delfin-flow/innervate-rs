# pi.dev core check — the minimal harness behind the oh-my-pi fork

Status: done
Date: 2027-01-02
Model: flash
Project: /development/innervate
Source session: flash (innervate, 2027-01-02)

## Task

Short, read-only check of the installed pi.dev release (the upstream minimal harness before the
oh-my-pi fork) to see what the *minimal* core looks like and whether it adds anything the
2027-01-01 oh-my-pi lessons review missed. No code copied; nothing modified.

Write one short review file: `reviews/2027-01-02-pi-core-check-review.md` (≤ ~120 lines):
what the minimal core packages expose, what differs from the oh-my-pi fork, and whether anything
changes innervate's existing dispositions. Then commit it
(`docs(reviews): add pi.dev core check`).

Sources (local, installed release 1.10.0):

- `/home/dominik/.pi/agent/install/releases/1.10.0/node_modules/@earendil-works/` — packages
  `pi-coding-agent`, `pi-agent-core`, `pi-ai`, `pi-codemode`, `pi-mcp`, `pi-schema`,
  `pi-telemetry`, `pi-tui`; `pi-coding-agent/docs/` (`how-pi-works.md`, `cli.md`, `rpc.md`,
  `sdk.md`, `extensions.md`, `mcp.md`, `compaction.md`, `codemode.md`, `containerization.md` if
  present).
- `reviews/2027-01-01-oh-my-pi-lessons-review.md` — the lessons and dispositions already found;
  read the verdict and disposition table first, do not repeat them.
- `roadmap/ROADMAP.md` — S18b and S19–S24; `docs/decisions.md` D37/D41 (context only).

Answer briefly:

1. **Package surface** — what each `@earendil-works/pi-*` package is for; where the loop, the
   provider seam, the tool seam and the host surface live (SDK / RPC / CLI / extensions).
2. **Minimal vs fork** — what the operator values in pi (minimalism, context control) is actually
   in the code/docs here; what oh-my-pi added (sub-agents, skills, LSP/DAP, etc.) that pi leaves
   out; anything in pi that the oh-my-pi review's dispositions missed or would change
   (`S18b`, `S19`–`S24`, `no change`, `out of scope`).
3. **Newer packages** — anything about `pi-codemode`, `pi-mcp`, `pi-schema`, `pi-telemetry` worth a
   note for innervate's S18b/S22/S24 cards or the D37 boundary.
4. **Verdict** — one paragraph: does pi.dev change any card or disposition, or does the oh-my-pi
   review stand as-is?

Constraints: analysis only — write and commit the review file; do not edit code, decisions, roadmap
or plan. Prose only, no source dumps; state verified vs inferred. If any path above does not exist,
say so and work from what does.

## Why this model

flash: bounded static read of one installed package tree, mostly summarising docs and package
boundaries; no design judgement expected beyond "does this change the existing dispositions".

## Context gathered

- The 2027-01-01 oh-my-pi lessons review (`reviews/2027-01-01-oh-my-pi-lessons-review.md`) —
  dispositions already cover stdio NDJSON, pause/steering, session ops, fitted output cap,
  superseded pruning, host-request envelope, elicitation kind.
- The 2027-01-01 embedding-API prior-art review (S18b minimum).
- Roadmap: S18b + S19–S24; `docs/decisions.md` D37/D41.

## Handoff to flash

Execute the task above with cwd `/development/innervate`. The only file you create is
`reviews/2027-01-02-pi-core-check-review.md`. Commit the review, then complete this note per
`/development/llm_profiles/instructions/handoff/INSTRUCTION.md` (`Status: done`, `## Result` naming
the review path and commit, `git mv` to `handoffs/done/`, commit).

## Result

Wrote `reviews/2027-01-02-pi-core-check-review.md` (82 lines) comparing installed pi.dev 1.10.0
packages/docs against the 2027-01-01 oh-my-pi review. Verdict: no card or disposition changes;
pi.dev confirms steering/follow-up and a provider-seam fitted output cap (`clampMaxTokensToContext`),
while pause gate, ACP, superseded pruning, replay policy, speculative execution and `ask` are
absent from upstream 1.10.0. Noted two implementation nuances (S22 run-settle vs acceptance; S24
MCP `input_required` retry semantics) and corrected the premise that skills are fork-only (pi
ships skills; sub-agents/plan mode are examples). Review commit: `274bec4`
(`docs(reviews): add pi.dev core check`).

Usage: 1904447 tokens total; $0.077254
