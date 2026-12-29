# S15 tests — long conversations (session transcript) red-first integration tests

Status: done
Date: 2026-12-29
Model: flash
Agent/Skill: developer
Project: /development/innervate
Source session: flash (innervate, 2026-12-29)

This is the **red-first tests handoff** for S15 (D30). Handoff `11` implements it. Do not implement
the feature here. **Run after `08`→`09`** (S14): the model/effort-switch case uses the S14 flags.

## Task

Write the black-box integration tests pinning D30 (`docs/decisions.md`) against the current
binaries. Today they are red for the right reason: `--session` is an unknown flag (clap exit 2).

### New file `tests/integration/src/sessions-continuation.test.ts` (`INNERVATE_BIN`, demo build)

Use `helpers.ts` (`runCliBin`, `startDaemon`, `stopDaemon`, `withTestEnv`, `writeConfig`,
`writePolicy`). A file-backed config is `provider = "demo"`, `session_store = "file"`, a sandbox
`policy_profile_path`. The demo provider's `TEXT <s>` answers `<s>`; a run's audit log is read
back with `replay <run_id> --json`, and a continued run's log records its whole input message
list as `"kind":"input"` entries (the stored history + the new user message).

Cases:

1. **One-shot continuation (file store).** Config at an explicit path with
   `session_store = "file"` (plus `--config`, S14).
   - `-p --config <cfg> --session alpha --json "TEXT first"` → exit 0; take `run_id` from the
     envelope(s).
   - `-p --config <cfg> --session alpha --json "TEXT second"` → exit 0; take `run_id2`.
   - `replay <run_id2> --json` contains the prior transcript as input entries: the run-1 user
     message (`"TEXT first"`), the run-1 assistant answer (`"first"`) and the run-2 user message
     (`"TEXT second"`). `replay <run_id> --json` does **not** contain `second`.
2. **Memory store refused for `-p --session`.** Config with `session_store = "memory"` (or the
   default, i.e. no `session_store` line): `-p --config <cfg> --session beta "TEXT x"` → exit
   **3** and stderr names `session_store` / `file` (a process-local transcript cannot continue an
   earlier invocation).
3. **Model/effort switch across a session (D29 × D30).** File-store config:
   - run 1: `-p --config <cfg> --session gamma --model demo-alt --effort high --json "TEXT one"`
     → exit 0; its replay `provider_selected` has `"model":"demo-alt"` and `"effort":"high"`.
   - run 2: `-p --config <cfg> --session gamma --json "TEXT two"` → exit 0; its replay
     `provider_selected` is back on the boot selection (model `demo-model`, **no** `effort`
     field) — overrides are per run, never sticky — while the input entries still carry run 1's
     messages (`"TEXT one"`, `"one"`).
4. **Daemon continuation (file store).** Start a daemon with a file-store config; `run --session
   delta --json "TEXT one"` then `run --session delta --json "TEXT two"` (both exit 0); the
   second run's replay contains run 1's input/answer and run 2's input.
5. **Daemon memory store accepts the session id.** Config without `session_store` (memory): two
   `run --session eps --json "TEXT a"` then `"TEXT b"` both exit 0 (the daemon keeps the
   transcript for its lifetime; the transcript itself is not inspectable — acceptance only).
6. **Malformed session id → usage error (exit 2), nothing written.** `-p --config <cfg>
   --session '../escape' "TEXT x"` exits 2 and stderr names the id rules; the daemon `run
   --session '../escape' "TEXT x"` also fails (client-side validation) with exit 2; assert no
   file appeared outside the conversations directory.
7. **One active run per session (`session_busy`).** With a daemon (file or memory store), start a
   slow run on session `zeta`: spawn `inv run --session zeta "TOOL slow {\"ms\":1500}"` (policy
   allowing `slow`; use async `spawn`/`runCliAsync`-style so the test does not block), wait until
   `status --json` shows a live run, then issue `inv run --session zeta "TEXT second"` → the
   second request fails closed with a protocol error containing `session_busy` (non-zero exit;
   assert the code appears in the output), never a second transcript write. Let the first run
   finish (or `stop` the daemon) afterwards.
8. **Conversation file privacy (optional).** After case 1: the transcript file under
   `$XDG_STATE_HOME/innervate/conversations/alpha.ndjson` exists with mode `0600` and its
   directory with `0700` (follows D30).

## Why this model

flash — black-box test writing over existing helpers; the contract is D30 and S14's flags.

## Context gathered

- **D30** (`docs/decisions.md`): `ConversationStore` load/save; memory + file under
  `$XDG_STATE_HOME/innervate/conversations/`; durability follows `session_store`; `-p --session`
  refuses memory; `RunRequest.session_id`; loop loads + prepends history, saves on a clean
  `RunFinished` only; `--session` on `-p` and `run`; `runs.start` optional `session_id`; daemon
  `session_busy`; the provider returns completion ids, not session handles.
- Existing patterns: `oneshot.test.ts` (`-p --json` envelopes, `run_id`), `sessions.test.ts`
  (file store, privacy modes, replay), `helpers.ts` (`startDaemon`/`stopDaemon`/`runCliBin`),
  `run.test.ts` (`--json` client output, `run_id` in the result envelope).
- Red today: `--session` unknown → clap exit 2.

## Handoff to flash

1. Add `sessions-continuation.test.ts`.
2. Run `just integration`: confirm each case fails for the right reason (unknown `--session`
   flag), not a harness error.
3. Commit red: `test(sessions): S15 long-conversation integration tests (red until implementation)`.
   Do not implement the feature — that is handoff `11`.

## Result

Added `sessions-continuation.test.ts` with 8 black-box integration cases covering D30 (one-shot
file-store continuation, memory-store refusal exit 3, model/effort per-run non-stickiness, daemon
file/memory continuation, malformed id exit 2 with nothing written, daemon `session_busy`, and
conversation transcript `0600`/`0700` privacy). Ran `just integration`: all 8 new cases fail for
the right reason (clap exit 2 on the unknown `--session` flag) and the other 147 tests pass; no
implementation was added.

Committed red as `1f7f358`.

Output: `/development/innervate/tests/integration/src/sessions-continuation.test.ts`

Usage: 2246002 tokens total; $0.075077
