# S10b — CI (R29) + roadmap/docs cleanup

Status: done
Date: 2026-12-28
Model: flash
Agent/Skill: developer
Project: /development/innervate
Source session: v4-pro (innervate, 2026-12-28)

## Task

1. **CI (R29).** A GitHub Actions workflow on push/PR that runs the full gate: `cargo fmt --check`,
   `clippy --all-targets --all-features -D warnings`, `just hygiene`, `just panic-free`,
   `cargo test --features cli,demo`, and the integration suite (pnpm install + both binary builds +
   vitest). The repo is private (no exposure concern). Decide `cargo-nextest` vs `cargo test`: R29
   names nextest, the `just test` recipe already falls back to `cargo test` when nextest is absent —
   installing nextest in CI is fine, or amend R29 to match the fallback.
2. **Roadmap/docs cleanup (the follow-up drift):**
   - Add the missing **S7 card row** (agentic-loop suite) and a followup log. Followups are numbered
     `01`–`17` and skip S7; insert S7 between S6c and S8 with a clean renumber (or append `18-s7`
     and note the gap — prefer the clean renumber).
   - Rewrite **"Current state"** to narrate through S9 with fresh counts (274 Rust / 112 TS) and the
     S10–S13 backlog (S10a/b, S11, S12, S13).
   - Fix the **"Follow-ups" queue paragraph** — it reads "No model note is queued … Queued now:
     … (delivered)", a contradiction.
   - Make the **S8/S9 delivered sections read delivered** (retitle, drop the forward-looking
     "Gap"/"Card (proposed)" voice, keep the observation as history).
   - Confirm "Known issues" stays empty.

## Why this model

flash — a standard CI workflow and documentation edits, no design work.

## Context gathered

- R29 (`docs/proposal.md`) says "`cargo-nextest` in CI"; the justfile's `test` recipe already falls
  back to `cargo test` when nextest is absent (verified — nextest is not installed on this host).
- The S7 work is real (commits `65d3f17`, `8ea618f`, `623da77`, `a17cb90`) but has **no card row and
  no followup log**; the story table jumps S6c → S8.
- `roadmap/ROADMAP.md` "Current state" narrates only through S6b and quotes old counts (205/233/198
  Rust, "8 files / 50 tests"); "Test coverage" says 275 Rust tests — actual is **274**.
- `tests/hygiene.rs` fails on any private path, private guideline filename, or client/sibling-project
  name in a tracked file — keep the repo clean of those while editing.

## Handoff to flash

1. Add `.github/workflows/ci.yml` mirroring the `just` gate; keep it green locally-equivalent.
2. Do the roadmap/docs edits above. Commit `chore: CI + roadmap cleanup (S10b)`.

## Result

Delivered S10b in /development/innervate (commit `chore: CI + roadmap cleanup (S10b)`):

- CI: `.github/workflows/ci.yml` runs on push/PR with Rust 1.100.1 (`rustfmt`, `clippy`),
  `just` and `cargo-nextest` (R29), pnpm 12.23.0 + Node 20, `pnpm install --frozen-lockfile`,
  `cargo build --locked`, fmt check, clippy `-D warnings`, `just hygiene`, `just panic-free`,
  `just test` (nextest, `--features cli,demo`) and `just integration` (all three binaries +
  Vitest).
- Docs/roadmap: added the S7 card row and `roadmap/followups/16-s7-agentic-loop-suite.md`;
  renumbered the followup logs (`17-s8-provider-limits.md`, `18-s9-spend-limits.md`); rewrote
  "Current state" through S10b with fresh counts (274 Rust / 25 files, 123 TS tests) and the
  S11–S13 backlog; removed the contradictory follow-up queue paragraph; recast S8/S9 as
  delivered with the observations kept as history; updated README quick-start for the engine +
  surfaces model with a real-provider + `[pricing]` example; fixed the stale `handoffs/` path in
  `docs/reference.md`. "Known issues" remains empty.
- Validation: `just check` (274 Rust tests), `just panic-free`, `cargo build --locked` and
  `just integration` (25 files / 123 tests) green locally.

Output location: /development/innervate (code/docs commit `chore: CI + roadmap cleanup (S10b)`,
plus this handoff note in `handoffs/done/`).

Usage: 1722931 tokens total; $0.070959
