# S14 — per-run model, provider and effort selection (D29)

Status: done
Date: 2026-12-29
Model: flash
Agent/Skill: developer
Project: /development/innervate
Source session: flash (innervate, 2026-12-29)

## Task

Implement D29 so handoff `08`'s tests go green.

1. **`Effort` domain type.** New `src/domain/effort.rs`:
   `pub enum Effort { Off, Minimal, Low, Medium, High, XHigh, Max }` — `Copy`, serde
   `rename_all = "snake_case"`, `Display` (lowercase words), `FromStr` case-insensitive accepting
   exactly `off|minimal|low|medium|high|xhigh|max`; export from `domain/mod.rs`.
2. **Config.** `AppConfig.provider_effort: Option<Effort>`, `ConfigOverrides.provider_effort`,
   `RawConfig.provider_effort: Option<Effort>` (strict schema stays `deny_unknown_fields`; an
   invalid word is a config error exit 3 via the existing TOML parse error path). Resolve like the
   other optional fields. `docs/reference.md` documents it.
3. **Selection types.** `ModelSelection` gains
   `#[serde(default, skip_serializing_if = "Option::is_none")] effort: Option<Effort>`;
   `ModelSelection::new` leaves it `None`; add `with_effort(Option<Effort>)`.
   `RunRequest` gains `model: Option<String>`, `provider: Option<String>`, `effort: Option<Effort>`
   (update all constructors — 20 sites in `src/` + `tests/`, plus test helpers).
4. **Loop resolution (`components/run_loop.rs`).** Once per run, before the ProviderSelected entry:
   - `provider = request.provider.clone().unwrap_or(identity.provider.clone())`;
   - `model = request.model.clone().unwrap_or(identity.model.clone())`;
   - `effective = ModelSelection::new(provider, model).with_effort(request.effort)`;
   - record `ProviderSelected(effective.clone())`;
   - use `effective.provider` / `effective.model` in the usage/pricing validation
     (`validate_usage_report` for the turn and the expert `$meta` fallback) — replacing `identity`;
   - each turn's `ModelRequest.selection`: `Some(effective.clone())` **only when** an override
     is present (`request.provider.is_some() || request.model.is_some() || request.effort.is_some()`),
     else `None` (default behaviour unchanged).
5. **`ProviderMap::resolve`** (`components/provider_map.rs`): when a selection names the default
   provider's own identity name, return the default (so a `ProviderMap::new(default)` works);
   otherwise look up `by_provider` and fail closed `capability_missing` as today.
6. **Adapter (`facades/provider_genai.rs`).** In `stream`: start from
   `ChatOptions::default().with_capture_usage(true)`, and when
   `request.selection.as_ref().and_then(|s| s.effort)` is `Some`, apply
   `.with_reasoning_effort(map_effort(effort))` — `Off → ReasoningEffort::Zero`, the rest
   one-to-one (`Minimal`, `Low`, `Medium`, `High`, `XHigh`, `Max`). Extract the mapping into a
   pure function with a unit test.
7. **CLI (`commands/mod.rs`, `dispatch.rs`, `oneshot.rs`, `main.rs`).**
   - `--config <PATH>` moves to a **global** arg on `Cli` (remove `StartArgs.config`; `Command::Start`
     may become a unit variant). `innervate start --config X` and `innervate -p --config X` both
     parse; `load_host_config` uses `cli.config` (for `-p` and `start`).
   - `--model <MODEL>`, `--provider <PROVIDER>`, `--effort <EFFORT>`: a shared `clap::Args`
     struct flattened into both top-level `Cli` (so `innervate -p … --model X --effort high` and
     the bare-prompt form work) and `RunArgs` (so `innervate run --model X …` works).
   - `--effort` parses through `Effort::from_str` as a clap `value_parser`, error listing the
     seven words; an invalid word exits 2.
   - `--provider` without `--model` is a usage error (exit 2) — validate in dispatch for both the
     one-shot and `run`.
   - One-shot: build the `RunRequest` with `model`/`provider` and
     `effort = cli.effort.or(config.provider_effort)`.
   - `Client::run` gains the overrides and sends optional `model`/`provider`/`effort` strings in
     the `runs.start` params; `run_prompt` passes them from `RunArgs`.
8. **Daemon (`components/runtime.rs`).** `handle_start` reads optional `model`, `provider`,
   `effort` params (malformed effort → `Envelope::error` protocol error, message names the field);
   add `provider_effort: Option<Effort>` to `RuntimeWiring`/`Runtime` (boot passes
   `config.provider_effort`); build the `RunRequest` with the overrides and
   `effort = param.or(default_effort)`.
9. **Audit / replay.** `ProviderSelected` serialisation now carries `effort` only when set
   (existing logs still parse). `replay` human rendering shows the effort when present; session
   file round-trip fixtures include an effort-bearing selection.
10. **Docs.** `docs/reference.md`: CLI flags, `--config` scope (start + `-p`; `run` uses the
    daemon's config), `provider_effort`, `runs.start` params, `--provider`-requires-`--model`.
11. **Tests.** Make handoff `08` green; add owning-module unit tests (`domain::effort`,
    `facades::config` effort parsing/strictness, `components::run_loop` selection recorded and
    effective-model pricing, `provider_genai` effort mapping, `provider_map` default resolution).
    Keep `just check` (fmt, clippy `-D warnings`, hygiene, tests), `cargo build --locked`,
    `cargo test --no-default-features` and `just integration` green.

## Why this model

flash. Bounded contract propagation over established seams; the contract is D29 and the red
tests are in `08`. If the `RunRequest` literal sweep or the clap flattening fights back, stop and
hand back rather than widening scope.

## Context gathered

- D29 (`docs/decisions.md`); `ModelRequest`/`ModelSelection`/`RunRequest`: `src/domain/request.rs`;
  loop: `src/components/run_loop.rs`; map: `src/components/provider_map.rs`; adapter:
  `src/facades/provider_genai.rs` (`chat_options`, `ChatOptions`); config: `src/domain/config.rs`,
  `src/facades/config.rs`; CLI: `src/commands/{mod,dispatch,oneshot}.rs`, `src/main.rs`;
  runtime: `src/components/runtime.rs` (`handle_start`, `RuntimeWiring`); client:
  `src/components/client.rs` (`Client::run`); boot: `src/boot.rs`.
- `genai` 0.7.6 `ChatOptions::with_reasoning_effort(ReasoningEffort)` and
  `ReasoningEffort::{Zero, Minimal, Low, Medium, High, XHigh, Max}` are in the dependency tree.
- 20 `RunRequest {` literal sites, 8 `ModelRequest {`, 19 `ModelSelection::new`/`ProviderSelected`
  sites — the sweep is mechanical.
- Red tests (handoff `08`): `tests/integration/src/selection.test.ts` + one provider pricing case.

## Handoff to flash

1. Implement D29 points 1–10.
2. Make `08` green; add the owning-module unit tests; run the full gate and the feature builds.
3. Commit `feat(cli): per-run model/provider/effort selection across crate, daemon and CLI (S14, D29)`.

## Result

Implemented D29 (S14) end to end across the crate, daemon and CLI, making handoff 08's selection
suite green:

- `src/domain/effort.rs` — new `Effort` domain enum with serde snake_case words, `Display`,
  case-insensitive `FromStr` naming the seven valid words, and unit tests.
- Config (`src/domain/config.rs`, `src/facades/config.rs`) — strict `provider_effort` at boot with
  resolved precedence and config-error exit 3 for an unknown word; documented in
  `docs/reference.md`.
- Selection contract (`src/domain/request.rs`, `src/components/run_loop.rs`) — `ModelSelection`
  effort (`with_effort`, optional `provider_selected.effort`), `RunRequest` model/provider/effort,
  effective selection resolved once per run and used for pricing/audit; per-turn `selection` only
  when an override is present.
- Provider routing and adapter (`src/components/provider_map.rs`,
  `src/facades/provider_genai.rs`) — default-identity resolution, `capability_missing` fail-closed
  for unknown providers, and pure `map_effort` → `ReasoningEffort` (off → Zero).
- CLI/daemon/client (`src/commands/{mod,dispatch,oneshot}.rs`, `src/main.rs`,
  `src/components/client.rs`, `src/components/runtime.rs`, `src/boot.rs`) — global `--config`,
  shared `--model`/`--provider`/`--effort` on `-p`, bare prompt and `run`, `--provider` requires
  `--model`, daemon `runs.start` overrides with boot-default effort, replay shows effort, and
  session-file fixtures include an effort-bearing selection.
- Tests added in the owning modules; all gates green: `just check`, `just panic-free`,
  `cargo build --locked`, `cargo test --no-default-features`, and `just integration` (147 tests,
  including `selection.test.ts` 9/9 and provider selection pricing 1/1).

Code and docs: `/development/innervate` commit
`6fecb49` (`feat(cli): per-run model/provider/effort selection across crate, daemon and CLI (S14, D29)`).
Handoff note: `/development/innervate/handoffs/done/2026-12-29-09-flash-innervate-s14-selection-impl.md`.

Usage: 7258071 tokens total; $0.143159
