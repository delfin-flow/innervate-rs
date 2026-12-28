# S10a — Production readiness: surfaces (cli/demo features), strict config, -p one-shot

## Delivered

- **Feature split (D25/D26).** `default = []`; `cli` gates the host surface (commands, client,
  socket transport/runtime, protocol, single-instance guard, `-p` one-shot; optional `clap`);
  `demo` gates the demo catalogue and the demo provider's scripted `TOOL`/`TOOLS` modes (`TEXT`
  path stays always-compiled); `provider-genai` unchanged. The engine-only library builds and tests
  cleanly with `--no-default-features`; `just build`/`test` use `--features cli,demo`.
- **Strict config (D27).** `deny_unknown_fields` on the config, limits, expert, pricing and policy
  schemas; an unknown or misspelled key is a configuration error (exit 3) naming the key.
- **`-p` one-shot (D25).** `innervate -p "prompt"` boots in-process, drives `RunService`, renders
  human/`--json` NDJSON, exits with the run terminal's code, and creates no runtime dir or socket.
- **Tests (red-first, commit before the feat).** `tests/integration/src/{strict-config,oneshot,
  feature-split}.test.ts`; the gate builds three binaries (demo, genai, no-demo) and sets their
  env vars — nothing skipped.
- **Hygiene guard** now skips local `handoffs/` session notes (frontmatter carries the project path).
- **Validation.** `just check` green (223 unit + 51 Rust tests = 274), `just integration` green
  (26 files / 128 tests after S11).

## Decisions & deviations

- D25–D27 were recorded as the contract; no new decision. `cli` carries `-p` (operator decision).

## Known issues

- None.

## Follow-up for next story

S10b — CI + roadmap/docs cleanup.
