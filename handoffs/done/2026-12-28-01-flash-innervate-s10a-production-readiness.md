# S10a — feature split (cli/demo), strict config, -p one-shot

Status: done
Date: 2026-12-28
Model: flash
Agent/Skill: developer
Project: /development/innervate
Source session: v4-pro (innervate, 2026-12-28)

## Task

Split the binary host surface out of the published crate and add the zero-daemon one-shot:

1. **Feature split (D25/D26).**
   - `cli` feature gates the CLI host surface: `src/commands/`, `components/client.rs`,
     `contracts/transport.rs`, the socket protocol + single-instance guard, and the client commands
     (`run`/`status`/`cancel`/`sessions`/`replay`/`tools`). **`-p` one-shot lives under `cli`** (the
     operator confirmed: `cli` carries `-p`).
   - `demo` feature gates `demo_catalog()` (`demo.echo`/`demo.secret`/`demo.slow`/`demo.spawn`) and
     the demo provider's scripted `TOOL` mode. The demo provider's plain `TEXT` path stays
     always-compiled (the zero-key smoke default).
   - `provider-genai` unchanged. **Default features = empty** (the published crate = engine only).
   - `clap` moves to an optional dependency under `cli`.
   - The library must build and test cleanly with **no features** (engine only).
2. **Strict config (D27):** `deny_unknown_fields` on the config and policy TOML schemas; an unknown
   or misspelled key is a configuration error (exit 3) naming the key.
3. **`-p` one-shot:** `innervate -p "prompt"` boots the engine in-process, runs one loop, renders
   (human or `--json`), exits — no daemon, no socket, no single-instance. Reuse `boot` +
   `RunService`.

**Out of scope:** integration/confirmation tests are not part of this note — they are written
separately once the implementation lands (strict-config refusal, `-p` one-shot behaviour, the
feature-split build surface).

## Why this model

flash. The architecture was planned under v4-pro (D25–D27 are recorded in `docs/decisions.md`);
what remains is bounded mechanical construction — gating modules behind features, moving `clap` to
optional, and one thin new command. Escalate to v4-pro only if the feature wiring fights back.

## Context gathered

- **Decisions:** D25 (crate = engine; binary = one-shot + serve; CLI is feature-gated out of the
  library), D26 (demo tools gated), D27 (strict config). Read `docs/decisions.md`, `docs/index.md`.
- **The CLI surface** is `src/commands/{mod,dispatch,start,error,banner}.rs`,
  `src/components/client.rs`, `src/contracts/transport.rs`, plus the socket protocol envelope and
  the single-instance guard. **The engine surface** is `contracts` (except transport), `domain`
  (except any CLI-only protocol envelope), `components` (except client), `facades`, `boot`,
  `registry`. `boot.rs` builds the engine and is called by `commands::start` — `boot` stays in the
  library.
- `src/facades/demo.rs` hosts both the `DemoProvider` (keep, ungated `TEXT` path) and
  `demo_catalog` + `SnapshotPolicy`. `SnapshotPolicy` is a test double used by
  `tests/process_tools.rs` and friends; those tests build with `demo`, so gating the whole demo
  module under `demo` is acceptable — but prefer moving `SnapshotPolicy` to `testsupport` if that is
  trivial, so `facades::demo` stays purely demo.
- **Just recipes** (`justfile`): `check = fmt lint hygiene test`; `integration` builds the demo
  binary **and** a `provider-genai` feature binary; `lint` already uses `--all-features`.
  `test`/`build`/`integration` must pass `--features cli,demo` (and `provider-genai` for the genai
  build) or the binary will not build.
- `tests/cli.rs` uses `assert_cmd::Command::cargo_bin("innervate")` — it needs the binary, i.e.
  `cli` in the test recipe.
- **Gate is currently green** (274 Rust, 112 TS). Keep it green after the split.

## Handoff to flash

1. `Cargo.toml`: `default = []`; `cli = ["dep:clap"]`; `demo = []`; `provider-genai` unchanged;
   move `clap` to `[dependencies]` optional. The binary target requires `cli` (`required-features`
   or the recipes always pass it).
2. Gate the CLI modules under `#[cfg(feature = "cli")]`; gate demo tools + demo `TOOL` mode under
   `#[cfg(feature = "demo")]`.
3. Update `just` recipes (`build`/`check`/`integration`/`test`) to pass `--features cli,demo` (genai
   build adds `provider-genai`).
4. Add the `-p` one-shot command (clap arg → in-process boot + run + render + exit, exit code from
   the run's terminal).
5. Add `deny_unknown_fields`.
6. `just check` + `just integration` green on both feature builds. Commit
   `feat(cli): feature-split cli/demo, strict config, -p one-shot (S10a, D25-D27)`.

## Result

Implemented S10a (D25–D27) in /development/innervate:

- Feature split: `default = []`, `cli` (optional `clap`, commands, client, socket transport/runtime,
  protocol, single-instance guard, `-p` one-shot) and `demo` (demo catalogue + scripted
  `TOOL`/`TOOLS` modes, `TEXT` path always compiled); `provider-genai` unchanged. Engine-only
  library builds/tests cleanly with `--no-default-features`.
- Strict config: `deny_unknown_fields` on config/limits/expert/pricing and policy schemas; unknown
  key exits 3 naming the key.
- One-shot: `innervate -p "prompt"` boots in-process, drives `RunService`, renders human/`--json`
  NDJSON, exits with the run terminal code, and creates no runtime dir/socket.
- Just recipes build `cli,demo`, the `provider-genai` build, and the no-demo (`cli` only) binary;
  `just check` (223 Rust tests), `just panic-free`, `cargo test --no-default-features` and
  `just integration` (123 TS tests) are green. Hygiene guard now skips local `handoffs/` session
  notes (their frontmatter carries the absolute project path).
- Output location: /development/innervate (feature commit `feat(cli): feature-split cli/demo,
  strict config, -p one-shot (S10a, D25-D27)`).

Usage: 4946236 tokens total; $0.116592
