# S17 — Model fallback chain (D33)

Status: done
Date: 2026-12-29
Model: v4-pro
Agent/Skill: developer
Project: /development/innervate
Source session: flash (innervate, 2026-12-29)

## Task

Implement D33 (`docs/decisions.md`) to make the red-first tests green:
`tests/integration/src/provider/fallback.test.ts` (provider harness) and
`tests/integration/src/fallback-config.test.ts` (config validation). The red test commit is on
the local branch (do not push until the implementation is committed and the gate is green).

1. **Config.** Top-level `provider_fallback_models: Vec<String>` (`AppConfig`, `ConfigOverrides`
   `Option<Vec<String>>`, strict `RawConfig`); CLI config mirror `--fallback-model <MODEL>`
   repeatable on `start`/`-p`/`config validate` (a set of flags replaces the file list, D31);
   per-run override on `run` forwarded in `runs.start` as optional `fallback_models: [String]`;
   `RunRequest.fallback_models: Vec<String>` (update all constructors). `config init` template
   shows a commented example. `docs/reference.md` documents the option, the flag, the param and
   the semantics.
2. **Validation (`AppConfig::validate` / `validate_pricing`).** Non-empty entries; no duplicates;
   the primary model must not repeat in the chain; non-empty chain with `provider = "demo"` is
   refused (like `provider_model_id`); when `max_cost_micros` is set every chain model must have a
   `[pricing."genai"."<model>"]` entry. Config errors exit 3 naming the offending model/key.
   Malformed `--fallback-model` (empty) is a config error; unknown flags stay usage errors (exit 2).
   Config-mirror flags on a client command keep the D31 usage-error rule.
3. **Loop (`components/run_loop.rs`).** Track the current model (primary = effective selection,
   D29). When the provider turn fails on the `Err` path (before any neutral event):
   - if a fallback model remains: advance (`from` = current, `to` = next), emit
     `RunEventKind::ProviderFallback { from, to, reason }`, append `SessionEntryKind::ProviderFallback
     { from, to, reason }`, set the current model to the next one, and retry the **same turn**
     immediately — no wait, no retry-budget consumption, `turns` not incremented;
   - `reason`: the D23 limit reason (`rate_limited`, `in_flight_budget_exhausted`,
     `insufficient_credits`) when the error classifies as a provider limit, else `"provider_error"`;
   - if no fallback remains: the existing D23 behaviour (recoverable limit → wait within
     `provider_retry_budget_ms` and retry; otherwise `provider_limited` terminal for limits, or
     the existing error for non-limits);
   - `ProviderSelected` records the initial selection; usage pricing / expert `$meta` fallback use
     the **current** model from that point on; a mid-stream in-band `provider_error` keeps the
     existing `internal` terminal (no fallback); tool/policy/approval/cancel/budget errors never
     fall back; each model tried at most once per turn (chain never resets/loops).
4. **Events/session/replay.** New `RunEventKind::ProviderFallback { from, to, reason }` and
   `SessionEntryKind::ProviderFallback { from, to, reason }` (tag `provider_fallback`, model ids as
   configured e.g. `openai::test-model` → `openai::alt-model`); human rendering (client + one-shot)
   prints the switch; `replay` summarises the entry; session-file round-trip fixture includes it.
5. **Docs.** `docs/reference.md`: config option + CLI flag + `runs.start` param, the
   `provider_fallback` event/entry, the retry-budget-only-on-last-model rule, pricing validation.
6. **Tests.** Make the two red suites green; add owning-module unit tests: `domain::config`
   validation rules, `components::run_loop` (fallback before wait; budget only on last model;
   reason mapping; pricing with switched model; no fallback on mid-stream/tool errors),
   session-entry round-trip. Keep `just check`, `just integration`, `cargo build --locked`,
   `cargo test --no-default-features`, `cargo test --locked --no-default-features` and hygiene
   green (counts change: update `roadmap/ROADMAP.md` counts/current state — the red tests add 13
   TS tests; update the numbers after running the gate).

## Why this model

v4-pro: the change reaches into the loop's retry state machine (D23 waits, D24 pricing, D30
session transcripts) plus config/CLI/protocol/session surfaces. The contract is D33 and the red
tests are committed; stop and report rather than widening if a source surface fights.

## Context gathered

- D33 (`docs/decisions.md`); red tests `tests/integration/src/provider/fallback.test.ts` +
  scenarios `provider-fallback-{429,500,exhausted,cost}.json`, and
  `tests/integration/src/fallback-config.test.ts`.
- Existing seams: `components/run_loop.rs` (S8 `ProviderLimit` + wait loop, S9/S11 caps, S14
  effective selection, D30 session save), `domain/config.rs` (`AppConfig`, `ConfigOverrides`,
  `validate_pricing`), `facades/config.rs` (strict `RawConfig`, loader, CLI layer from S16),
  `commands/mod.rs` (D31 `ConfigArgs` + `SelectionArgs`), `components/runtime.rs` (`handle_start`
  params), `components/client.rs` (`Client::run` params), `domain/event.rs`,
  `domain/session.rs`, `facades/session_file.rs`, `commands/oneshot.rs` rendering.
- `genai` strips the model namespace on the wire (`model` body = model name only), so the tests
  assert `body.model == "test-model"` / `"alt-model"`.

## Handoff to v4-pro

1. Implement D33 points 1–5.
2. Make both red suites green; add the owning-module tests; run the full gate and the feature
   builds.
3. Commit `feat(provider): model fallback chain — retry the turn on the next model (S17, D33)`.

## Result

Implemented D33 end to end: `provider_fallback_models` config (`AppConfig` + strict `RawConfig` +
`ConfigOverrides.fallback_models`), the repeatable `--fallback-model` mirror on
`start`/`-p`/`config validate` (replaces the file list) and per-run override on `run` (forwarded as
`runs.start.fallback_models`), and `RunRequest.fallback_models` across every constructor. The loop
now tracks the current model; a pre-event provider-turn failure (the `Provider::stream` `Err` path)
advances to the next chain model and retries the same turn immediately — no wait, no retry-budget
spend, `turns` untouched — emitting `RunEventKind::ProviderFallback { from, to, reason }` and a
`SessionEntryKind::ProviderFallback` entry (`reason` = the D23 limit reason, else `provider_error`);
the D23 wait/terminal applies only on the last model. Usage pricing and expert `$meta` defaults
follow the switched model. Validation refuses empty/duplicate/primary-repeating entries and a
non-empty chain with `provider = "demo"` (exit 3 naming the model), and `validate_pricing` requires
a price entry for every chain model under `max_cost_micros`. Human rendering and replay summarise
the switch; the session round-trip fixtures include the entry; the `config init` template and
`docs/reference.md` document the option, flag, param and semantics.

Both red suites are green (13 TS tests: 5 provider + 8 config), plus 13 owning-module Rust tests
(6 `domain::config`, 7 `components::run_loop`) and the session-entry round-trip fixture.

Gates green: `just check` (342 Rust tests), `just integration` (35 files / 190 tests),
`cargo build --locked`, `cargo test --no-default-features`, `cargo test --locked
--no-default-features`, hygiene and panic-free.

Output: committed in `/development/innervate` as `9dd4041`
(`feat(provider): model fallback chain — retry the turn on the next model (S17, D33)`).

Usage: 19895113 tokens total; $1.332425
