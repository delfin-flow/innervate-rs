# S15 — long conversations: engine-owned session transcript (D30)

Status: done
Date: 2026-12-29
Model: flash
Agent/Skill: developer
Project: /development/innervate
Source session: flash (innervate, 2026-12-29)

## Task

Implement D30 so handoff `10`'s tests go green. Run after `09` (S14) — the switch case uses the
per-run `--model`/`--effort` overrides.

1. **Contract + store.** `src/contracts/conversation.rs`:
   `ConversationStore { fn load(&self, session_id: &str) -> Result<Vec<Message>, Error>; fn save(&self, session_id: &str, messages: &[Message]) -> Result<(), Error>; }`.
   - memory implementation (`components/conversation.rs`, alongside `MemorySession`) — per-process
     map, survives between runs while the process lives;
   - file facade (`facades/conversation_file.rs`) mirroring `facades/session_file.rs`:
     `$XDG_STATE_HOME/innervate/conversations/<id>.ndjson`, id validated `[A-Za-z0-9._-]` before
     it becomes a filename (invalid → typed `session_invalid_id`-style error), `0700` dir / `0600`
     file, symlink/ownership refusal, NDJSON of `Message`, atomic whole-transcript write
     (temp + rename), a torn trailing line dropped on read, middle corruption refused as a typed
     error. A `load` of a missing transcript returns an empty vector.
2. **Wiring.** `RunLoop` holds `conversations: Arc<dyn ConversationStore>` (add the constructor
   parameter; update every `RunLoop::new` call site in `src/` and `tests/`). Boot wires file vs
   memory from `session_store` (file → `conversation_file`; memory → memory store).
   `RunRequest` gains `session_id: Option<String>` (update all constructors — 20 sites).
3. **Loop behaviour (`components/run_loop.rs`).** At run start:
   - `session_id = Some(id)`: validate the id (invalid → `RunFailed` `internal`, detail
     `{"kind":"session_invalid_id"}`); `load(id)` (error → `RunFailed` `internal`, detail
     `{"kind":"conversation_unreadable"}`, never a truncated start); `messages = history ++ request.messages`;
   - the run then proceeds unchanged (the audit log records the whole input list as today);
   - on the clean final-answer branch, after appending the final assistant message and before
     emitting `RunFinished`: `save(id, &messages)` (error → `RunFailed` `internal`, detail
     `{"kind":"conversation_save_failed"}` — fail closed, the caller must know it was not stored);
   - failed / cancelled runs never save; `session_id: None` behaves exactly as today.
4. **CLI (`commands/mod.rs`, `dispatch.rs`, `oneshot.rs`, `client.rs`).**
   - `--session <id>` on top-level `Cli` (so `-p --session id` works) and on `RunArgs`
     (`run --session id`); validate the id client-side `[A-Za-z0-9._-]` → usage error exit 2.
   - `-p --session` with a non-file `session_store` → config error exit 3 naming
     `session_store = "file"`.
   - one-shot passes `session_id` into the `RunRequest`.
   - `Client::run` sends `"session_id"` in the `runs.start` params when set.
5. **Daemon (`components/runtime.rs`).** `handle_start` parses optional `session_id`
   (malformed → protocol error); passes it into the `RunRequest`. Enforce one active run per
   session: a map of live session ids (insert on start, remove on the terminal event); a start
   for a session already live returns `Envelope::error(id, ProtocolError::new("session_busy", …))`
   and does not start a second run.
6. **Docs.** `docs/reference.md`: the conversation transcript (layout, privacy, durability,
   save-only-on-clean-finish, no compaction), `--session` on `-p`/`run`, `runs.start` `session_id`,
   the `session_busy` protocol code, and the distinction from the per-run audit log / `sessions`
   command (conversation listing is not in scope).
7. **Tests.** Make handoff `10` green; add owning-module unit tests: the conversation store
   (round-trip, modes/privacy, missing = empty, corrupt refusal, id validation), the loop
   (second run's first `ModelRequest.messages` include the stored history; save only on
   `RunFinished`; a failed/cancelled run leaves the transcript unchanged; switching selection
   between runs of a session keeps the transcript model-neutral), the runtime (`session_busy`).
   Keep `just check` (fmt, clippy `-D warnings`, hygiene, tests), `cargo build --locked`,
   `cargo test --no-default-features` and `just integration` green.

## Why this model

flash. The design is fixed in D30; the seams (`SessionStore`, `MemorySession`, `session_file`,
`RunLoop`, runtime, client) are established. If the store/loop split runs long, split the CLI/
daemon surface into a follow-up note rather than widening one run.

## Context gathered

- D30 (`docs/decisions.md`); `contracts/session.rs` (pattern for a per-run store), `facades/session_file.rs`
  (privacy/id/round-trip), `components/session.rs` (memory), `components/run_loop.rs`
  (`input_entries`, final-answer branch, terminal emission), `components/runtime.rs`
  (`handle_start`, terminal event handling), `commands/{mod,dispatch,oneshot}.rs`,
  `components/client.rs`, `boot.rs` (store wiring), `src/testsupport.rs` (fake provider for loop
  unit tests).
- Provider APIs are stateless: no provider "session id" exists — the transcript is innervate's
  (D30 context).
- Red tests (handoff `10`): `tests/integration/src/sessions-continuation.test.ts`.

## Handoff to flash

1. Implement D30 points 1–6.
2. Make `10` green; add the owning-module unit tests; run the full gate and the feature builds.
3. Commit `feat(session): long conversations — engine-owned session transcript (S15, D30)`.

## Result

Implemented D30 end to end: `ConversationStore` with the per-process memory store and the atomic/private NDJSON file facade, `RunLoop` session load/save with fail-closed typed errors (save only on clean `RunFinished`), CLI `--session` on `-p`/`run` (client-side id validation, memory-store config refusal for `-p`), daemon `runs.start.session_id` with one-active-run-per-session `session_busy`, boot wiring from `session_store`, `docs/reference.md` coverage, and owning-module unit tests (store, loop, runtime). All checks green: `just check`, `cargo build --locked`, `cargo test --no-default-features`, `just integration` (155 tests including `sessions-continuation.test.ts`), and `just panic-free`.

Output: committed in `/development/innervate` as `03b03e7` (`feat(session): long conversations — engine-owned session transcript (S15, D30)`), covering `src/contracts/conversation.rs`, `src/components/conversation.rs`, `src/facades/conversation_file.rs`, the loop/runtime/CLI wiring, tests and `docs/reference.md`.

Usage: 7136277 tokens total; $0.144132
