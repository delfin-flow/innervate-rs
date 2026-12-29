# S15 — Long conversations: engine-owned session transcript (D30)

## Delivered

- **`ConversationStore` contract** (`contracts/conversation.rs`): `load` / `save`; a per-process
  memory implementation (`components/conversation.rs`) and a file facade
  (`facades/conversation_file.rs`) at `$XDG_STATE_HOME/innervate/conversations/<id>.ndjson`
  (id validated `[A-Za-z0-9._-]`, `0700` dir / `0600` file, symlink/ownership refusal, atomic
  whole-transcript write, torn tail dropped, middle corruption refused). Durability follows
  `session_store`.
- **Loop:** `RunRequest.session_id` — with an id the loop loads the transcript and prepends it to
  the request messages; on a clean `RunFinished` only it saves the extended transcript (a failed,
  cancelled or save-failed run leaves it untouched; fail-closed typed details for invalid id /
  unreadable / save failure).
- **Surfaces:** CLI `--session <id>` on `-p` and `run` (client-side id validation, exit 2 on a
  malformed id; `-p --session` refuses a memory store as a config error exit 3); daemon
  `runs.start.session_id` with one-active-run-per-session and the `session_busy` protocol error;
  per-run model/effort overrides apply to a continuing session (D29 × D30).
- **Tests (red-first `1f7f358` → `03b03e7`).** `sessions-continuation.test.ts` (8 black-box cases);
  owning-module unit tests for the store, the loop and the runtime.
- **Validation.** `just check` green (**301 Rust tests** with `cli,demo,mcp`), `cargo build
  --locked`, `cargo test --no-default-features`, `just integration` green (31 files / **155 tests**).

## Decisions & deviations

- D30 implemented as recorded; no new decision.

## Known issues

- None. Future (recorded in `docs/use-cases.md`): transcript compaction, session forks, expert
  extraction, a `conversations` listing command.

## Follow-up for next story

No card remains queued in the roadmap.
