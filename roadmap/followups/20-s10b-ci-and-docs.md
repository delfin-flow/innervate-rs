# S10b — CI (R29) + roadmap and docs cleanup

## Delivered

- **CI (`.github/workflows/ci.yml`, R29).** On push/PR: Rust 1.100.1 (`rustfmt`, `clippy`), `just`,
  `cargo-nextest`, pnpm 12.23.0 + Node 20, `pnpm install --frozen-lockfile`, `cargo build --locked`,
  fmt check, clippy `-D warnings`, `just hygiene`, `just panic-free`, `just test` (nextest
  `--features cli,demo`), `just integration` (all three binaries + Vitest).
- **Docs/roadmap cleanup.** Added the S7 story card row and `roadmap/followups/16-s7-agentic-loop-suite.md`;
  renumbered `17-s8-provider-limits.md`, `18-s9-spend-limits.md`; rewrote "Current state" through
  S10b with fresh counts; removed the contradictory follow-up queue paragraph; recast S8/S9 as
  delivered with observations kept as history; README quick-start rewritten for the engine +
  surfaces model with a real-provider + `[pricing]` example; fixed the stale `handoffs/` path in
  `docs/reference.md`. Known issues stays empty.

## Decisions & deviations

- R29 named `cargo-nextest` in CI; installed and used, with the `just test` fallback preserved.

## Known issues

- None.

## Follow-up for next story

S11 — R25 resource budgets (bytes in/out, subprocess CPU/memory).
