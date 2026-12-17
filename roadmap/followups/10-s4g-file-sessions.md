# S4g — File sessions + deterministic replay (R26)

## Delivered

- **Storage is two contracts, not one widened trait.** `Session` keeps its shape (`append`,
  `entries` — still synchronous, still not a database). A second contract,
  `contracts::session::SessionStore` (`open(run_id)`, `recorded()`, `replay(run_id)`), is what
  *opens a log per run* and reads recorded ones. The run loop now holds the store and opens the
  run's log when the run starts, so two concurrent runs never share a file and a restart finds each
  run under its own id. `MemorySession` implements both (one shared entry buffer — the unchanged
  default), `NullSession` implements both (the JigsawFlow null object), and the file store is a
  facade (`facades/session_file.rs`). `boot.rs` selects between them from `session_store`.
- **The run's identity moved into the request**: `RunRequest.run_id` (the runtime generates it as
  before, `instance_id-counter`). The log is filed under it; nothing infers identity from the
  transcript.
- **The file store** (`$XDG_STATE_HOME/innervate/sessions/<run_id>.ndjson`, fallback
  `~/.local/state/…`): directory `0700`, file `0600` created with
  `OpenOptions::create_new(true).mode(0o600)` and then append-only, one `write_all` of a complete
  newline-terminated line per entry. A run id is validated (`[A-Za-z0-9._-]`, bounded, no leading
  dot) before it becomes a filename — no user string is concatenated into a path. `prepare()`
  refuses a directory that cannot be made `0700`, is a symlink, is not a directory, or is owned by
  another uid (R21); boot calls it before a socket is bound. No `fsync` per entry — the policy is
  documented in the module header and in `docs/reference.md` (page cache is the horizon; a clean
  exit flushes).
- **Entry shape**: the entry enum is now internally tagged and flattened, so a line is
  `{"timestamp_ms":…,"kind":"tool_result","call_id":"c1","output":{…}}` instead of a nested tagged
  blob. That is what makes the log readable by a plain `jq` and what `replay` re-emits verbatim.
- **One domain extension, as the note allowed**: `SessionEntryKind::PolicyRecorded(PolicySnapshot)`
  — R26 names "policy decision + **snapshot**", and a decision whose rules are not in the log
  explains nothing after the host edits the profile. Appended once per run after
  `ProviderSelected`. *(R26 also names "tool schema versions": the toolbox model has no version
  field anywhere, and naming calls by id + tool in `PolicyDecision`/`ToolResult` is what exists.
  Inventing a schema-version field is left to the story that owns the real capability registry —
  recorded here as a finding, not patched over.)*
- **`sessions.list` reads from disk** (`runtime.rs::list_sessions`): the union of the live registry
  (authoritative for a run that is still going) and the store's recorded runs, with **additive**
  fields on the recorded rows (`entries`, `started_ms`, `updated_ms`, `storage`) and the existing
  `run_id`/`state` keys untouched for the TypeScript suite. A recorded run's `state` comes from its
  last entry: `finished`, `cancelled`, or `incomplete` when the log has no `Outcome` — a live run
  says `running` from the registry, never from a guess about the file.
- **`replay <run_id>`** (new subcommand, human + `--json` NDJSON): a **client-side read** of the
  log — no daemon, no provider, no tools, no clock. One envelope per entry in append order, `seq`
  from 0, `run_id`/`schema_version` stamped like the live stream. Missing run → exit **1**
  (`session_not_recorded`), malformed run id → exit **2** (usage); neither panics. A corrupt log
  (a hole in the middle) is a typed `session_corrupt` error — `entries()`/the listing stay tolerant
  and skip what they cannot read, `replay` refuses, because an audit read that silently shortens a
  run is a lie.
- **Config**: `session_store = "memory" | "file"` now *means* something — the enum gained the
  documented snake_case serde spelling (it had none, so `"memory"` would have failed TOML parsing)
  and was renamed `SessionStoreKind` to keep the selection distinct from the storage contract.
  Memory remains the default.
- **Docs**: `docs/reference.md` gained a `## Session storage and replay (R26)` section (layout,
  perms, durability policy, listing union, replay honesty: *deterministic event order, not a
  timing/race reproduction*), the CLI table + config snippet, and the shape listing; `README.md`
  shows `sessions`/`replay` and the `session_store` knob; `docs/decisions.md` records **D14**;
  `docs/index.md` points at both.

## Decisions & deviations

- **`Session` was not widened; a second contract was added** (D14). The alternative — a
  run-scoped `append(run_id, entry)` — would have put run identity into every call site of the one
  trait that should stay a plain log.
- **Replay re-emits *entries*, not wire events.** The log is the audit record: no `text_delta`
  fragments, no interleavings, no timings. So replay is deterministic by construction, and the
  docs say plainly that it does not reproduce real timing or races (R26).
- **`ToolCall` entries are still never appended by the loop** — the call's identity and tool name
  are already in `PolicyDecision { call_id, .. }` / `ToolResult { call_id, .. }` and in the
  assistant message's `tool_calls`. Persisting the log does not change that; noted, not changed.
- **A store read failure degrades the listing, never the request**: `recorded()` errors are folded
  to "nothing recorded" so `sessions` still answers with the live registry. The *replay* surface is
  where a storage error becomes an error.

## Verification

- `just check` green: fmt, clippy `-D warnings`, hygiene, **190 Rust tests** (was 175): the facade's
  create_new-on-collision / `0600`+`0700` / truncated-tail / corrupt-middle / round-trip-every-kind /
  run-id-validation / listing-state tests, the domain flat-record + every-kind + state-derivation
  tests, the memory-shared-log and null-object store tests, and the config spelling test.
- `just integration` green: TypeScript, 8 files / **49 tests** (was 43). `sessions.test.ts` adds:
  a recorded run visible after `stop`+`start` with modes `0700`/`0600` asserted on disk; replay
  output equal to the recorded entry kinds in order, `seq` `0..n`, byte-identical on a second run,
  human mode rendering; unknown run exit 1 and traversal id exit 2; a provider key injected into the
  daemon's environment never appearing in the log (R21 scrub); and memory-mode still forgetting the
  run on restart (the default is unchanged); and a `sessions` symlink in the state dir refusing to
  start (exit non-zero, no panic, nothing written through the link).
- `tests/integration/src/helpers.ts` now isolates `XDG_STATE_HOME` per test (a file-store daemon in
  a test never touches the host's state dir) and exposes `stopDaemon` for the clean-restart case.

## Known issues

- A recorded run whose daemon died mid-run lists as `incomplete` — honest, but it does not say
  *whether* the run failed or the process was killed: the loop appends no entry on the failure
  paths (`RunFailed` is an event, not an entry). Extending the audit to failed runs is a follow-up
  (it changes the entry vocabulary, which this story deliberately kept).
- A run started before the file store was selected leaves nothing; there is no backfill.
- `sessions` while the daemon is live reports the live rows (no `entries` count) for runs the
  registry holds; the richer recorded row appears once the registry forgets it (restart).

## Hand-off to next story

S4h (bounded parallel tool fan-out) inherits per-run logs: concurrent calls within a run write to
one log in declared commit order, so replay order stays meaningful; and concurrent *runs* each have
their own file, so nothing about the store blocks fan-out.
