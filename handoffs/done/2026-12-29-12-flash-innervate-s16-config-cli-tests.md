# S16 tests — `config` subcommand + CLI config mirrors (red-first integration tests)

Status: done
Date: 2026-12-29
Model: flash
Agent/Skill: developer
Project: /development/innervate
Source session: flash (innervate, 2026-12-29)

This is the **red-first tests handoff** for S16 (D31). Handoff `13` implements it. Do not implement
the feature here.

## Task

Write the black-box integration tests pinning D31 (`docs/decisions.md`) against the current binary
(`INNERVATE_BIN`, the `cli,demo,mcp` gate build). Today they are red for the right reasons: the
`config` subcommand does not exist (clap usage error exit 2), the config-mirror flags are unknown
on `start`/`-p`, and `-p --provider genai --model …` with no config runs the demo provider and
fails `capability_missing` (exit 7) instead of reaching the config layer.

### File 1 — `tests/integration/src/config-command.test.ts`

Use `runCli` / `runCliBin` from `helpers.ts`; for "missing file" cases pass an explicit `--config`
path that does not exist.

1. **`config init --path <tmp>/innervate/config.toml`** → exit 0; the file exists; stdout names
   the path; the file contains `[limits]`, a commented `# [pricing`, a commented `[[expert]]` and a
   commented `[[mcp_server]]` example; `config validate --config <that file>` → exit 0.
2. **Default location** — with `XDG_CONFIG_HOME=<tmp>/config-home`, `config init` creates
   `<tmp>/config-home/innervate/config.toml` (exit 0).
3. **Refuse overwrite** — `config init --path <existing>` without `--force` → exit **3**, the
   existing content is unchanged; with `--force` → exit 0 and the file is replaced.
4. **`config validate` on a valid config** — `provider = "demo"`, `session_store = "file"`,
   `[limits] max_turns = 5` → exit 0, stdout contains `config ok`.
5. **Unknown key** — a config with `max_turnz = 1` → exit 3, stderr names `max_turnz`.
6. **`provider = "genai"` without `provider_model_id`** → exit 3, stderr names `provider_model_id`.
7. **`provider = "demo"` with `provider_model_id` set** → exit 3, stderr names the inconsistency
   (demo does not use a model id / set `provider = "genai"`).
8. **Pricing gap** — `provider = "genai"`, `provider_model_id = "openai::x"`,
   `[limits] max_cost_micros = 100` and no `[pricing]` entry for `openai::x` → exit 3, stderr names
   the model.
9. **Broken policy reference** — `policy_profile_path` pointing at a nonexistent file → exit 3,
   stderr names the path (and a malformed policy TOML → exit 3).
10. **Missing file** — `config validate --config /nonexistent/config.toml` → exit 3.
11. **Credential is an environment warning, not an error** — a valid `provider = "genai"` +
    `provider_model_id` + pricing config evaluated with `INNERVATE_PROVIDER_KEY` absent from the
    env → exit **0** and stderr mentions `INNERVATE_PROVIDER_KEY`.
12. **`config validate --json`** → stdout is a result envelope
    (`{"schema_version":1,"type":"result","result":{"valid":true,"path":…,"warnings":[…]}}`).
13. **CLI mirror flags join the validation** — on a config that is otherwise invalid for a missing
    price, `config validate --config <cfg> --provider genai --model openai::x --max-cost-micros 1
    --price '{"provider":"genai","model":"openai::x","input":1000000,"output":2000000}'` → exit 0.
14. **Malformed structured flag** — `config validate --config <valid> --price '{oops'` → exit **2**
    and stderr names `--price`; an unknown field inside the JSON → exit 2.

### File 2 — `tests/integration/src/config-mirror.test.ts`

1. **Zero-config real-provider invocation reaches the config layer.** With a clean
   `XDG_CONFIG_HOME` (no config file) and `INNERVATE_PROVIDER_KEY` **unset**:
   `-p --provider genai --model open_router::perplexity/x:free --json "TEXT hi"` → exit **3** and
   stderr contains `INNERVATE_PROVIDER_KEY` (today: exit 7 `capability_missing`).
2. **A limits flag works with no config file.** `-p --max-turns 1 --json 'TOOL echo {"msg":"x"}'`
   → exit **9**, terminal `run_failed` `budget_exceeded`.
3. **CLI beats the file.** Config with `[limits] max_turns = 5`: `-p --config <cfg> --json 'TOOL
   echo {"msg":"x"}'` → exit 0; the same with `--max-turns 1` → exit 9.
4. **`provider = "demo"` + `--model` is refused.** `-p --provider demo --model anything --json
   "TEXT hi"` (no config) → exit **3** naming the inconsistency.
5. **`start` accepts the config mirrors too.** Extend `helpers.ts`'s `startDaemon` options with
   `extraArgs?: string[]` (appended to `start`). Start a daemon with `--config <cfg> --max-turns 1`
   where `<cfg>` says `max_turns = 5`; `run --json 'TOOL echo {"msg":"x"}'` through the client →
   exit 9.
6. **Client commands refuse config-mirror flags.** `innervate --max-turns 1 status` → exit **2**
   (a config option given to a client command is a usage error); `innervate run --max-turns 1 "x"`
   → exit 2 (unknown arg).
7. **Structured flag accepted on a run.** `-p --provider demo --price '{"provider":"genai",
   "model":"openai::x","input":0}' --json "TEXT hi"` → exit 0 (the flag parses and the config
   validates); `-p --price '{oops' "TEXT hi"` → exit 2 naming `--price`.
8. **`--session-store file` from the CLI satisfies `-p --session`.** With no config file (env
   `XDG_STATE_HOME` set by `withTestEnv`): `-p --session-store file --session s1 --json "TEXT one"`
   then `-p --session-store file --session s1 --json "TEXT two"` → both exit 0 and the second
   replay shows run 1's messages (D30 × D31).

## Why this model

flash — test writing over existing helpers; the contract is fixed in D31.

## Context gathered

- **D31** (`docs/decisions.md`) is the contract: `config init [--path] [--force]` /
  `config validate [--config]`; scalar mirror flags (`--provider`, `--model`,
  `--provider-base-url`, `--effort`, `--policy-profile`, `--session-store`, `--confinement`, the 13
  `[limits]` flags), JSON structured flags (`--price`, `--expert`, `--mcp-server`), CLI > env >
  file > default, `start`/`-p` vs `run` semantics, `AppConfig::validate` rules, exit codes 2/3.
- Existing patterns: `helpers.ts` (`withTestEnv`, `writeConfig`, `writePolicy`, `runCli`,
  `runCliBin`, `startDaemon`/`stopDaemon`), `strict-config.test.ts` (unknown-key exit 3),
  `oneshot.test.ts` (`--json` envelopes, exit 9 via `--json 'TOOL echo …'` with `max_turns = 1`),
  `sessions-continuation.test.ts` (file session replay).
- The gate build is `cli,demo,mcp`; `config validate` on a config containing `[[mcp_server]]`
  works under the gate binary.

## Handoff to flash

1. Add the two test files (+ `startDaemon` `extraArgs`).
2. Run `just integration`: confirm each new case fails for the right reason (unknown `config`
   subcommand / unknown flags → exit 2; zero-config genai → exit 7 today), not harness errors.
3. Commit red: `test(config): S16 config subcommand + CLI mirrors integration tests (red until implementation)`.
   Do not implement the feature — that is handoff `13`.

## Result

Added the two red-first integration test files and extended `startDaemon` in
`tests/integration/src/helpers.ts` with `extraArgs?: string[]` (appended to `start`). No feature
implementation was done.

Ran `just integration`: all existing suites stay green (31 files / 156 tests passed); the 21 new
contract cases fail red for the expected reasons (unknown `config` subcommand and unknown
config-mirror flags exit 2; zero-config `-p --provider genai --model …` still reaches the demo
provider with exit 7; demo + `--model` still exits 0), while the client-command refusal guard
already passes (exit 2).

Output paths:
- `/development/innervate/tests/integration/src/config-command.test.ts`
- `/development/innervate/tests/integration/src/config-mirror.test.ts`
- `/development/innervate/tests/integration/src/helpers.ts`

Red test commit: `e74df1e` (`test(config): S16 config subcommand + CLI mirrors integration tests (red until implementation)`).

Usage: 1322899 tokens total; $0.060065
