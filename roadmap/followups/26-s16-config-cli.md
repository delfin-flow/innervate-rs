# S16 — `config` subcommand, CLI mirror of every config option, `cli` implies `provider-genai`

## Delivered

- **D31 — `config` subcommand + CLI config layer.**
  - `innervate config init [--path <PATH>] [--force]` writes a valid, fully commented example
    config (every option; commented `[pricing]`, `[[expert]]`, `[[mcp_server]]` examples); refuses
    to overwrite without `--force`.
  - `innervate config validate [--config <PATH>]` loads the file strictly (missing file = exit 3),
    merges env + CLI mirror flags, runs the consistency rules, the referenced policy profile and
    pricing completeness; prints `config ok: <path>` (exit 0) or exit 3 naming the offender; warns
    on stderr when `INNERVATE_PROVIDER_KEY` is unset for a real provider; `--json` result envelope.
  - **CLI config layer** (CLI > env > file > default): scalar mirrors (`--provider`, `--model`,
    `--provider-base-url`, `--effort`, `--policy-profile`, `--session-store`, `--confinement`, the
    13 `[limits]` flags) and JSON structured flags (`--price`, `--expert`, `--mcp-server`); on
    `start`/`-p` they are config mirrors (`--provider genai --model …` works with no config file);
    on `run` they stay per-run overrides; config-mirror flags given to a client command are a
    usage error (exit 2).
  - `AppConfig::validate`: `provider = genai` needs `provider_model_id`; `provider = demo` with a
    model id is refused; strict schema, pricing completeness and policy checks as before.
- **D32 — `cli` implies `provider-genai`.** `cli = ["dep:clap", "provider-genai"]`,
  `full = ["cli", "demo", "mcp"]`; `default = []` stays the engine-only library;
  `build-integration` drops the separate provider binary; README/reference build matrix updated.
- **Tests (red-first `12` → impl `13`).** `config-command.test.ts`, `config-mirror.test.ts`;
  owning-module unit tests for precedence, validation rules and structured flags.
- **Validation.** `just check` green (**329 Rust tests** with `cli,demo,mcp`), `just integration`
  green (33 files / **177 tests**), `cargo build --locked`, `cargo test --no-default-features`,
  `cargo build --locked --features cli` and hygiene green.

## Decisions & deviations

- D31 and D32 implemented as recorded. The CI pnpm fix (`pnpm-workspace.yaml` `allowBuilds`) landed
  alongside.

## Known issues

- None.

## Follow-up for next story

No card remains queued in the roadmap.
