# S14 tests — per-run model/provider/effort selection (red-first integration tests)

Status: done
Date: 2026-12-29
Model: flash
Agent/Skill: developer
Project: /development/innervate
Source session: flash (innervate, 2026-12-29)

This is the **red-first tests handoff** for S14 (D29). Handoff `09` implements it. Do not implement
the feature here.

## Task

Write the black-box integration tests pinning D29 (`docs/decisions.md`) against the current
binaries (`INNERVATE_BIN` — the `cli,demo` build — and `INNERVATE_PROVIDER_BIN` — the genai
build). Today they are red for the right reason: clap rejects the new flags (exit 2) and strict
config rejects `provider_effort` (exit 3).

### New file `tests/integration/src/selection.test.ts` (demo build, `INNERVATE_BIN`)

Use `helpers.ts` (`runCli` / `runCliBin`, `startDaemon`, `stopDaemon`, `withTestEnv`,
`writeConfig`, `writePolicy`). Configs are written with `session_store = "file"` and an explicit
`--config` path (or the XDG env) so the run's audit log can be read back with
`runCli(["replay", runId, "--json"])` (same env). In `--json` output each event envelope carries
`run_id`; the audit `provider_selected` entry is `{"kind":"provider_selected","provider":…,"model":…}`
plus `"effort"` when set. The demo build's boot identity is provider `demo`, model `demo-model`.

Cases:

1. **`-p --config <path>` loads an explicit config.** Write a config at an arbitrary path (not
   under the XDG config dir): `provider = "demo"`, `session_store = "file"`, `[limits] max_turns = 1`.
   Run `-p --config <path> --json 'TOOL echo {"msg":"x"}'` with an empty `XDG_CONFIG_HOME` →
   exit **9** and a terminal `run_failed` with `error.code = "budget_exceeded"` (proves the config
   was applied; without it the run would finish at exit 0). Also confirm `start --config <path>`
   still works (regression: the flag became global).
2. **`-p --model <m>` records the effective model.** Config `provider = "demo"`,
   `session_store = "file"`; run `-p --config <cfg> --json --model demo-alt "TEXT hello"` → exit 0,
   transcript "hello"; `replay <run_id> --json` contains `"kind":"provider_selected"`,
   `"provider":"demo"` and `"model":"demo-alt"`.
3. **`-p --effort <e>` is recorded.** `-p --config <cfg> --json --effort high "TEXT hello"` →
   exit 0; replay's `provider_selected` carries `"effort":"high"`.
4. **Config default effort, overridden per run.** Config `provider_effort = "low"`:
   a plain `-p` run's replay shows `"effort":"low"`; the same config with `--effort high` shows
   `"effort":"high"` (the flag wins over the config default).
5. **Invalid effort → usage error (exit 2).** `-p --effort bogus "TEXT hi"` exits 2 and stderr
   names the valid words (assert it mentions `off` and `max`).
6. **`--provider` without `--model` → usage error (exit 2).**
7. **Unknown provider fails closed.** `-p --config <cfg> --json --provider nope --model m "TEXT hi"`
   → exit **7**, terminal `run_failed` with `error.code = "capability_missing"`.
8. **Daemon `run` forwards the overrides.** Start a daemon (config with `session_store = "file"`
   and a sandbox `policy_profile_path`); `run --json --model demo-alt --effort high "TEXT hi"` →
   exit 0; replay the run's `run_id` → `provider_selected` has provider `demo`, model `demo-alt`,
   effort `high`.
9. **Invalid config effort → config error (exit 3).** Config with `provider_effort = "bogus"`:
   `start --config <cfg>` exits 3.
10. **Override pricing uses the effective model.** In the provider harness,
    `tests/integration/src/provider/harness.ts` — extend `runPrompt` options with
    `extraArgs?: string[]` appended to the CLI args. Add one test (e.g.
    `tests/integration/src/provider/selection.test.ts`) over scenario `spend-cost-cap`
    (turn 1 tool call usage input 30 / output 5; turn 2 final answer): pricing table has
    `[pricing."genai"."openai::test-model"] input = 0, output = 0` (cost 0) and
    `[pricing."genai"."openai::alt-model"] input = 1000000, output = 2000000` (cost 40);
    `limits { max_cost_micros: 40 }`; run
    `runPrompt(fixture, "Read input.txt and report its contents.", { extraArgs: ["--model", "openai::alt-model"] })`
    → exit **9**, `run_failed` `budget_exceeded`, detail `{ cap: "max_cost_micros", limit: 40,
    used: 40 }`, one provider request, and replay records `"model":"openai::alt-model"` (if
    pricing used the boot model the cost would be 0 and the run would finish — the test fails).

## Why this model

flash — test writing over the existing harness; the contract is fixed in D29.

## Context gathered

- **D29** (`docs/decisions.md`) is the contract: `Effort` words `off|minimal|low|medium|high|xhigh|max`;
  top-level `provider_effort`; `--config` global (honoured by `start` and `-p`; `run` uses the
  daemon's config); `--model/--provider/--effort` on `-p` and `run`; `runs.start` optional params
  `model`/`provider`/`effort`; effective selection recorded in `ProviderSelected`; pricing/usage
  validation against the effective model.
- Existing patterns: `oneshot.test.ts` (`--json` envelopes with `run_id`, terminal codes),
  `strict-config.test.ts` (config refusal exit 3), `spend.test.ts` (scripted-server pricing,
  `budget_exceeded` detail), `tests/integration/src/provider/harness.ts` (`runPrompt`,
  `startProviderScenario`, `ScenarioOptions.pricing`).
- The unsupported cases today: clap unknown flag/option → exit 2; unknown TOML key → exit 3 (D27).

## Handoff to flash

1. Add `selection.test.ts` + the harness `extraArgs` option and the provider pricing test.
2. Run `just integration`: confirm every new case fails for the right reason (exit 2 unknown
   flag / exit 3 unknown key), not a harness error.
3. Commit red: `test(selection): S14 model/provider/effort selection integration tests (red until implementation)`.
   Do not implement the feature — that is handoff `09`.

## Result

Added the red-first S14/D29 selection integration suite:

- `tests/integration/src/selection.test.ts` — 9 demo-build cases covering `-p --config`,
  `--model`/`--effort` audit recording, config default effort with per-run override, invalid effort
  (exit 2), `--provider` without `--model` (exit 2), unknown provider (`capability_missing`, exit 7),
  daemon `run` forwarding, and invalid config `provider_effort` (exit 3).
- `tests/integration/src/provider/harness.ts` — `runPrompt` gained `extraArgs?: string[]`.
- `tests/integration/src/provider/selection.test.ts` — effective-model pricing over `spend-cost-cap`.

`just integration` was run: all 10 new tests fail for the expected pre-implementation reasons
(unknown CLI flags exit 2; `provider_effort` rejected as an unknown config key exit 3); the other
137 integration tests pass. Committed red as `796fa6b`
(`test(selection): S14 model/provider/effort selection integration tests (red until implementation)`).
No feature implementation was done (handoff `09`).

Usage: 1490754 tokens total; $0.115662
