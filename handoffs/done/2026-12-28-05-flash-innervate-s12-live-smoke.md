# S12 — Live provider smoke (OpenRouter free tier, opt-in `just live`)

Status: done
Date: 2026-12-28
Model: flash
Agent/Skill: developer
Project: /development/innervate
Source session: flash (innervate, 2026-12-28)

This note **is** the integration-test handoff for S12 (the deliverable is the opt-in live suite
and its recipe — there is no product code to implement).

## Task

Add an opt-in live provider smoke suite against a real OpenRouter `:free` model, run through the
built binary and never part of `just check` or `just integration`.

1. **Recipe** `just live` in `justfile`: builds the provider binary (`target/genai`, already what
   `build-integration` does), sets `INNERVATE_PROVIDER_BIN`, runs the live Vitest config. When
   `INNERVATE_PROVIDER_KEY` is unset it must **skip (exit 0)** with an explicit
   "live smoke skipped: INNERVATE_PROVIDER_KEY not set" message — never fail.
2. **Live suite**: `tests/integration/src/live/*.test.ts` + `tests/integration/vitest.live.config.ts`
   (own include). The default `vitest.config.ts` must exclude `src/live/**` so `just integration`
   and CI never run it (R30: a live test never gates a PR).
3. **Config for the suite** (written into a temp sandbox per test):
   - `provider = "genai"`; `provider_model_id = "openrouter::<model>"`
     (`INNERVATE_LIVE_MODEL` overrides; default a currently available `:free` model, e.g.
     `google/gemma-4-26b-a4b-it:free`);
   - `provider_base_url = "https://openrouter.ai/api/v1/"`;
   - `policy_profile_path` to a sandbox policy allowing `fs.read` inside the sandbox only;
   - `[pricing."genai"."openrouter::<model>"]` with synthetic host rates (D24) so a cost cap can
     be exercised on real reported usage:
     `input = 1000000`, `output = 2000000`, `cache_read = 500000`, `cache_write = 0`;
   - key from `INNERVATE_PROVIDER_KEY` (the product env var; never from the file).
4. **Cases** (run via `runCliBin(providerBinary(), …)` — the genai binary):
   - **Happy path.** `--json -p "Reply with the single word: ok"` → exit 0; `run_finished`
     present; `outcome.usage.input_tokens > 0` and `output_tokens > 0` (real provider-reported
     usage); non-empty transcript.
   - **Token spend cap on real usage.** Prompt forces one tool turn: "Use the `fs.read` tool to
     read `input.txt`, then answer with its contents." with `[limits] max_total_tokens = 1,
     max_turns = 4`. After the tool-call turn's real usage (≥ 1) the run must stop before the
     next request: exit 9, `run_failed` `budget_exceeded`, detail `cap = "max_total_tokens"`,
     `used > 1`, `usage.input_tokens > 0`; assert the first turn produced a tool call
     (`tool_call_ready` in the event stream).
   - **Cost spend cap against real usage.** Same prompt with `max_cost_micros = 1`; exit 9,
     detail `cap = "max_cost_micros"`, and `detail.used` equals the D24 ceiling formula the test
     recomputes from `detail.usage` and the synthetic rates
     (`Σ ceil(tokens_class × rate_class / 1_000_000)` over input/output/cache_read/cache_write).
   - If the free model answers without calling the tool, the final-answer turn is exempt from the
     cap (D24 §3) and the cap case cannot fire: fail with a clear message naming the model and
     the missing tool call — do not silently pass.

## Why this model

flash — a single test suite + one just recipe; the contract (D24 caps, one-shot `-p`, D20 base
URL) is already fixed and tested.

## Context gathered

- `tests/integration/src/provider/harness.ts` exports `providerBinary()`; `helpers.ts` has
  `runCliBin`, `withTestEnv`, `writeConfig`, `writePolicy`.
- `justfile` `build-integration` builds `target/genai` with `cli,demo,provider-genai`; the live
  suite can reuse `INNERVATE_PROVIDER_BIN`.
- The OpenRouter free model ids live in the local models store; the models brief names
  `:free` models (e.g. `z-ai/glm-5.3:free`); `INNERVATE_LIVE_MODEL` keeps it swappable so the
  suite does not rot when a model disappears. Verification of the exact genai namespace
  (`openrouter::…`) against the real endpoint is the point of the happy-path case.
- D24 cost formula and terminal detail `{ cap, limit, used, usage }`;
  `docs/decisions.md`, `docs/reference.md` §Configuration. The `-p` one-shot is D25.
- Gate baseline: `just check` (274 Rust) and `just integration` (26 files / 128 tests) green.

## Handoff to flash

1. Add `vitest.live.config.ts` + `src/live/*.test.ts`; exclude `src/live/**` from the default
   `vitest.config.ts`.
2. Add the `just live` recipe (skip cleanly when no key; never wired into `check`/`integration`/CI).
3. Run `just live` without a key (must skip/exit 0) and, if a key is available, once against the
   real endpoint; record whether the run passed or skipped in the result.
4. Commit `test(live): opt-in live provider smoke on OpenRouter free tier (S12)`.

## Result

Added the opt-in S12 live provider smoke suite and `just live` recipe in commit `b210d5d`
(`test(live): opt-in live provider smoke on OpenRouter free tier (S12)`).

- `tests/integration/vitest.live.config.ts` + `tests/integration/src/live/provider-smoke.test.ts`:
  three sandboxed one-shot (`--json -p`) cases against a real OpenRouter `:free` model — happy
  path with provider-reported usage, token cap (`max_total_tokens = 1`) on a real tool turn, and
  cost cap (`max_cost_micros = 1`) checked against the recomputed D24 ceiling formula. A missing
  tool call fails with a message naming the model instead of passing silently. OpenRouter uses
  genai 0.7.6's actual `open_router::` namespace (the `openrouter::` override spelling is accepted
  as an alias), with `INNERVATE_LIVE_MODEL` and `INNERVATE_PROVIDER_KEY` from the environment.
- `tests/integration/vitest.config.ts` excludes `src/live/**` (R30: live tests never gate PRs).
- `justfile` adds `just live`: skips with `live smoke skipped: INNERVATE_PROVIDER_KEY not set`
  and exit 0 when the key is unset; otherwise builds via `build-integration` and runs the live
  config against `target/genai/debug/innervate`.
- `tests/integration/src/helpers.ts` lets `runCliBin` take a `cwd` so the one-shot sandbox resolves
  relative `input.txt` inside its temp root; `tests/integration/README.md` documents the recipe.
- Validation: `just live` without a key skipped (exit 0); live config without a key skipped all 3
  tests (exit 0); `just check` green (274 Rust tests); `just integration` green (26 files / 128
  tests, live suite excluded). No `INNERVATE_PROVIDER_KEY` was available on this host, so the
  live endpoint run was skipped, not executed.
- Output location: `/development/innervate` (source commit `b210d5d`) and this note in
  `handoffs/done/`.

Usage: 1953772 tokens total; $0.068888
