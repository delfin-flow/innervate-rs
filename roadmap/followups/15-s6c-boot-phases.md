# S6c — Boot lifecycle: construct → register → run, lazy init, config read once

## Delivered

- **Construction is side-effect free** (`boot.rs`, `facades/fs.rs`, `facades/session_file.rs`).
  `boot` builds every collaborator in memory — no `get`, no file system, no socket — and registers
  it. The two construction-time side effects are gone:
  - `FileSessionStore` construction resolves the path only (`from_state_dir`). The `0700`/symlink/
    ownership verification (`prepare`) now runs on a run's **first append** and is cached in that
    run's `OnceLock`, before the first record is opened — the R21 guarantee ("nothing is written
    into a directory that failed the check") is unchanged, only its *when* moved. A refusal is
    reported once on stderr and the entries stay in memory; the daemon keeps serving. **Chosen:
    lazy (the guideline default), not an explicit pre-run fail-fast step** — no startup ordering
    depends on it, and D17 already prefers the degraded-but-serving outcome.
  - `RealFs::new` returns `Self` and only records the configured run-scoped temp root; the
    directory is created on the facade's **first call** (`OnceLock`), the Lightweight
    Initialization Pattern. The canonicalising `create_dir_all` in the constructor is gone.
- **One explicit pre-run step, and only one** (`commands/start.rs`):
  `prepare_with_config(&AppConfig)` replaces `prepare(config_path)` and no longer reads the config
  file. It loads the policy and applies Landlock on the startup thread, before the tokio runtime
  exists (`main`), and — because a Landlock rule can only grant a path that exists — it creates the
  run-scoped temp root there (the runtime directory was already created there). No blanket
  `init()` phase was added; everything else initialises on first access.
- **Config is read once** (`main.rs`): `load_daemon_config(&cli)` loads `AppConfig` once, and the
  same value goes to `boot::bootstrap_with_config(&config)` and
  `start::prepare_with_config(&config)`. The config-load error is mapped to the CLI's config class
  (exit 3) at load time; the `is_config` re-classification of a boot error is gone.
  `bootstrap_with_config_path` stays as the path convenience for embedders/tests (no daemon uses
  it). The library path `bootstrap()` is unchanged.
- **Phases named in the docs**: `boot.rs` module docs state construct → register → run, lazy init
  and the single pre-run confinement step; `docs/reference.md` gains a § Runtime
  "Startup lifecycle" bullet, and § Session storage, § Kernel confinement and § Shape were updated
  from "the store is constructed (or refused) at boot" to the lazy contract.
- **Tests.** New: `facades::fs::tests::construction_does_no_io_and_the_first_access_creates_the_temp_root`;
  `facades::session_file::tests::construction_resolves_the_path_and_the_first_append_creates_the_directory`
  and `an_unprepared_directory_keeps_the_entries_in_memory_instead_of_writing_through`;
  `boot::tests::boot_constructs_the_file_store_without_creating_its_directory`.
  Adjusted: `tests/containment.rs` case 5 now makes the store fail **at construction** (no
  `XDG_STATE_HOME` and no `HOME` → the path cannot resolve), keeping its D17 claim; the TS
  `sessions.test.ts` symlink case asserts the new contract (store constructed and healthy, the run
  served, nothing recorded, the refusal reported on the daemon's stderr, nothing written through
  the symlink).
- **Validation.** `just check` green (fmt + clippy `-D warnings` + hygiene + 202 lib/integration
  Rust tests) and `just integration` green (8 files / 50 tests).

## Notes

- **No new decision.** This is compliance with the existing JigsawFlow rules (§0 shape, §3.3
  registration never resolves, §5 lazy initialisation), not a trade-off; nothing was added to
  `docs/decisions.md`.
- **Behaviour delta, deliberate:** a state directory that exists but cannot be made private is no
  longer reported by `runtime.status` as `session_store` unhealthy (the module *is* constructed).
  The failure is per-run: one stderr line, the run's entries kept in memory, `sessions` unchanged.
  The privacy guarantee is unaffected — the check still precedes the first write.
- **Sequencing:** S6b had already landed (commit `87f5afa`) when this ran, so this note builds on
  the null-first `module!` boot; no conflict. S6b's boot-time `session_store` degradation test was
  moved to a construction-time failure so it keeps testing what it claims.
