# S16 — `config` subcommand + CLI mirrors every config option (D31) + provider feature (D32)

Status: done
Date: 2026-12-29
Model: v4-pro
Agent/Skill: developer
Project: /development/innervate
Source session: flash (innervate, 2026-12-29)

## Task

Implement D31 so handoff `12`'s tests go green.

1. **CLI config layer.** Extend the config loader path (`facades/config.rs`) to accept a CLI
   `ConfigOverrides` plus, behind `mcp`, a CLI `Vec<McpServerConfig>`, and resolve
   `(Cli, cli_overrides), (Env, env_overrides), (File, file_overrides)` through
   `AppConfig::resolve` (the `ConfigLayer::Cli` layer already exists and is unused). Missing
   default file keeps working (defaults + env + CLI); an explicit `--config` path that is missing
   stays a config error. `run`/client commands still never load config (`--config` stays global
   but is only honoured by `start`, `-p`, `config validate`, `mcp serve`).
2. **Mirror flags** — a shared clap `ConfigArgs` struct:
   - scalars: `--provider <demo|genai>`, `--model <MODEL>` (`provider_model_id`),
     `--provider-base-url <URL>`, `--effort <EFFORT>` (`provider_effort`), `--policy-profile <PATH>`,
     `--session-store <memory|file>`, `--confinement <off|landlock>`, and the 13 `[limits]`
     mirrors: `--max-turns`, `--max-tool-calls`, `--max-outstanding-calls`, `--approval-wait-ms`,
     `--run-deadline-ms`, `--tool-deadline-ms`, `--provider-retry-budget-ms`,
     `--max-total-tokens`, `--max-cost-micros`, `--max-bytes-in`, `--max-bytes-out`,
     `--max-subprocess-cpu-ms`, `--max-subprocess-memory-bytes` (all `Option<u64>`);
   - structured JSON (one object per repeated flag, same keys as the TOML table, unknown/missing
     fields invalid → usage error exit 2 naming the flag):
     `--price` → `{provider, model, input?, output?, cache_read?, cache_write?}`,
     `--expert` → one `[[expert]]` table, `--mcp-server` → `{name, command, args?}` (compiled
     only with `mcp`);
   - a set of repeated flags **replaces** the file's whole block for that option; duplicates
     (provider+model, expert name, mcp name) are a config error (exit 3).
   Placement: flatten `ConfigArgs` (and the existing `SelectionArgs`) into the `-p`/bare-prompt
   top-level `Cli` path **and** into the `start` subcommand args (`Command::Start(StartArgs)`).
   Top-level mirror flags given together with any subcommand (`innervate --max-turns 1 status`,
   `innervate --model x run …`) are a usage error (exit 2): they apply only where config is
   loaded. On `start`/`-p`, `--provider`/`--model`/`--effort` are config mirrors (`--provider
   genai` alone is legal; model from `--model` or config); on `run` they remain D29 per-run
   overrides forwarded in `runs.start` (`--provider` still requires `--model`).
3. **Consistency (`AppConfig::validate`).** Add to `domain/config.rs` (pure, unit-testable):
   - `provider = genai` requires `provider_model_id`;
   - `provider = demo` with `provider_model_id` set is refused;
   - keep the existing rules (pricing completeness `validate_pricing`, `max_outstanding_calls >= 1`,
     expert validation via the loader, strict schema).
   Call it at boot (`main`/`prepare_with_config`/one-shot) so a misconfigured `genai` fails with
   exit 3 instead of silently falling back to demo (`build_provider` `genai_provider` returning
   `None` for genai-without-model must no longer be reachable; keep the credential check as is).
   Policy consistency: when a policy profile is referenced, load it (`load_policy`) and run the
   same static checks start uses (e.g. `require_confinement` / a confinement mode with no
   `allowed_roots` → exit 3) without applying Landlock or probing the kernel.
4. **`innervate config` subcommand** (`commands/config.rs`, `Command::Config`):
   - `config init [--path <PATH>] [--force]` — target `--path` or the XDG default
     (`$XDG_CONFIG_HOME/innervate/config.toml`), parent dirs created; refuses to overwrite without
     `--force` (exit 3); writes a **valid**, fully commented example covering every option
     (provider/model/base-url/effort — commented genai example, `policy_profile_path`,
     `session_store`, `confinement`, all `[limits]`, commented `[pricing]` example, commented
     `[[expert]]`, commented `[[mcp_server]]`); prints the path, exit 0. The template must pass
     `config validate`.
   - `config validate [--config <PATH>]` — loads the file strictly at `--config`/XDG default (a
     missing file is an error here, exit 3); merges env + any mirror flags given on the command;
     runs `AppConfig::validate`, pricing completeness, referenced policy checks (and mcp server
     validation when the feature is on); warns on stderr (`INNERVATE_PROVIDER_KEY` unset with a
     real provider) but exits 0; prints `config ok: <path>`; invalid → exit 3 naming the offending
     key/model/path. Both honour the global `--json` with the standard result envelope
     (`{"schema_version":1,"type":"result","result":{…}}`; validate: `{valid, path, warnings}`).
5. **Tests.** Make `12` green; add owning-module unit tests: CLI > Env > File precedence through
   the new loader path, `AppConfig::validate` rules, JSON structured flag parsing (repeatable,
   duplicate, unknown-field), the init template round-trips through the loader.
6. **Docs.** `docs/reference.md`: the `config` subcommand; the precedence statement
   (CLI > env > file > default); the full mirror flag table + JSON structured flags; `start`/`-p`
   vs `run` semantics; the new consistency rules. `README.md`: zero-config real-provider recipe
   (`INNERVATE_PROVIDER_KEY=… innervate -p --provider genai --model open_router::<vendor>/<model>:free
   --provider-base-url https://openrouter.ai/api/v1/ "…"`) and `innervate config init` /
   `config validate`.
7. **Provider feature (D32 — implemented with this card).** `Cargo.toml`: `cli = ["dep:clap",
   "provider-genai"]`; optional `full = ["cli", "demo", "mcp"]`; `default = []` unchanged.
   `justfile`: `build` stays `cli,demo,mcp` (now includes genai via `cli`); `build-integration`
   drops the separate `target/genai` build and points `INNERVATE_PROVIDER_BIN` at the same
   `target/debug/innervate` (the demo build now carries the adapter — the demo/genai distinction
   is config `provider`, not adapter availability), keeping `target/nodemo` (`cli`) for the D26
   check; `integration`, `integration-llm` and `live` env vars follow; verify the provider suites,
   `just live` (skip without key) and the feature-split no-demo suite stay green. README build
   lines: engine only (default `[]`) / `--features cli` (binary + real genai adapter) /
   `cli,demo` (plus zero-key demo tools) / `cli,demo,mcp`. `docs/reference.md` dependency section:
   genai is optional and `cli` implies it. `--provider`/`provider` stay (adapter selector / routing
   key, not a vendor switch).
8. **Gate.** `just check`, `just integration`, `cargo build --locked`, `cargo test --locked
   --no-default-features` and `cargo build --locked --features cli` green; hygiene stays green.

## Why this model

v4-pro. Wide cross-cutting change over config resolution, boot validation, clap structure (two
scopes for the same flags), JSON structured mirrors and a new subcommand, with several
interactions with D25–D30; the operator offered pro for this card. The contract is fixed in D31;
the red tests are in `12`. If scope grows (e.g. MCP JSON mirror fights the feature gating), stop
and report rather than widen.

## Context gathered

- **D31** (`docs/decisions.md`) — the contract.
- Config: `domain/config.rs` (`AppConfig`, `Limits`, `ConfigOverrides`, `ConfigLayer::Cli` exists
  unused, `AppConfig::resolve`, `validate_pricing`); loader `facades/config.rs`
  (`FileConfig::load`/`load_bundle`, `LoadedConfig { config, mcp_servers }`, `env_overrides`,
  `load_policy`, `credential_missing`, strict `RawConfig`); `MCP specs stay out of AppConfig`
  (D28) — keep that.
- CLI: `commands/mod.rs` (`Cli`, `SelectionArgs`, `Command`, `RunArgs`; `Start` is a unit variant
  today), `commands/dispatch.rs`, `commands/oneshot.rs`, `commands/start.rs` (`prepare_with_config`
  — the confinement-without-roots check lives in `apply_confinement`/`ConfinementRules`, extract a
  pure policy check for `config validate`), `main.rs` (`load_host_config`).
- Tests are in handoff `12`: `tests/integration/src/config-command.test.ts` and
  `config-mirror.test.ts` (+ `startDaemon` `extraArgs`).

## Handoff to v4-pro

1. Implement D31 points 1–6 and D32 (point 7).
2. Make `12` green; add the owning-module unit tests; run the full gate and the feature builds.
3. Commit `feat(config): config init/validate + CLI mirror of every config option; cli implies provider-genai (S16, D31/D32)`.

## Result

Implemented D31 + D32 end to end. D31: `AppConfig::validate` consistency rules
(genai-requires-model, demo-refuses-model, `max_outstanding_calls >= 1`, pricing completeness)
wired into boot/`prepare_with_config`/one-shot; the loader's `load_bundle_with_cli` resolving
`Cli > Env > File > Default` with CLI `[[mcp_server]]` block replacement; a shared `ConfigArgs`
mirror struct (13 `[limits]` scalars + `--price`/`--expert`/`--mcp-server` JSON structured flags —
exit 2 parse errors, exit 3 duplicate keys) flattened into the top-level CLI and `start`; the
`config init`/`config validate` subcommand with a valid commented template that round-trips through
the loader; placement guards refusing mirror flags on client commands; docs updated
(`docs/reference.md`, `README.md`) and the D29/D30 one-shot assertions moved to the `run` surface.
D32: `cli = ["dep:clap", "provider-genai"]` + `full = ["cli", "demo", "mcp"]`; the justfile drops
the separate `target/genai` build and points `INNERVATE_PROVIDER_BIN` at `target/debug/innervate`.

Gates green: `just check`, `just integration` (177 tests), `cargo build --locked`,
`cargo test --locked --no-default-features`, `cargo build --locked --features cli`, `just live`
(skips without key), hygiene and panic-free.

Output: committed in `/development/innervate` as `ff7476e` (`feat(config): config init/validate +
CLI mirror of every config option; cli implies provider-genai (S16, D31/D32)`), covering
`src/commands/config.rs` (new), `src/commands/mod.rs`, `src/main.rs`,
`src/commands/{dispatch,start,oneshot}.rs`, `src/domain/config.rs`, `src/facades/config.rs`,
`src/boot.rs`, `Cargo.toml`, `justfile`, `tests/integration/src/{selection,sessions-continuation}.test.ts`,
and `docs/reference.md` + `README.md`.

Usage: 21072564 tokens total; $1.598726
