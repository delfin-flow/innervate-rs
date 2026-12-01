# S3 — CLI surface + socket + TypeScript suite

Reconstructed 2026-12-02 from commits `a70dd35`, `422a1d1`, `0056c30` and the `README.md` surface
description; not written at delivery time.

## Delivered

- **Single binary, runtime and client in one** (R2): `run` (default command, prompt from positional
  / `--prompt` / stdin), `start` (canonical) with the hidden `--start` alias, `stop`,
  `cancel <run_id>`, `status`, `tools`, `sessions`. Read commands and `run` take `--json`;
  `run --json` emits NDJSON with `schema_version` in every envelope and never interleaves with
  human rendering (result on stdout, progress on stderr).
- **Socket (R3):** `$XDG_RUNTIME_DIR/innervate/v1/control.sock`, else a `0700` per-uid directory
  under `$TMPDIR`; directory ownership and symlink checks before use, `0600` socket, length-prefixed
  frames with a hard maximum rejected before allocation, `ENAMETOOLONG` refused rather than
  truncated.
- **Single instance (R4/D1):** bind-first, stale socket verified-then-reclaimed, clean exit unlinks,
  advisory `flock` on a lock file for the runtime's lifetime (never a PID file).
- **Versioned protocol (R5/R6):** handshake negotiates version, instance id, features and max frame
  (`unsupported_version` on mismatch); `runs.start`, `runs.attach { run_id, from_seq }`,
  `runs.cancel`, `runtime.stop`, `runtime.status`, `tools.list`, `sessions.list`,
  `approval.respond { run_id, call_id, token, outcome }`; per-run `seq` with attach replay;
  `run_not_found` as a protocol code outside R5's nine machine codes.
- **Approvals (R20) in the daemon path:** `ApprovalRequired` out, keyed `approval.respond` in, late
  or duplicate responses ignored deterministically, timeout or client disconnect fails closed with
  `approval_required` — never an implicit yes, never an interactive prompt.
- **Config/policy loader facade:** `$XDG_CONFIG_HOME/innervate/config.toml` (or `--config`) with
  flag > env > file > default precedence; credentials never in the file (R21), provider key from
  `INNERVATE_PROVIDER_KEY`.
- **Note-03 demo surface:** deterministic demo provider (`TEXT` / `TOOL` / fallback scripts) and a
  demo tool catalogue (`echo`, `secret`, `slow`, `spawn`) standing in for the later real adapter and
  tool set.
- **Verification:** Rust CLI surface lock (`tests/cli.rs`) and socket conformance re-run
  (`tests/socket.rs`), plus the pnpm/Vitest black-box suite under `tests/integration/` (R28/R29/R30,
  `pool: "forks"`, binary path injected via env) — 6 files / 30 tests covering cli, daemon, run,
  protocol, approval and process supervision.

## Decisions & deviations

- **`start` is the canonical spelling, `--start` a hidden alias** — kept so both the noun-shaped and
  the flag-shaped invocation work without advertising two commands.
- **The daemon is a thin adapter over `RunService`** (D6 foreclosed a second architecture for the
  socket path); the transport sits behind the `Transport` contract so socket specifics never reach
  command handlers.
- **Sessions stay in memory** for this milestone: `sessions` lists what the daemon knows and is empty
  after a restart, because file-backed sessions are R26 and belong to the next story.
- **The demo provider/tools are marked as stand-ins** in the README so nothing reads as a shipped
  provider or tool set.

## Known issues

- Only demo tools exist; `fs.*`, `process.run`, `git.read`, `http.get` and their process/network
  facades are not implemented, and no Landlock confinement exists yet.
- The `genai` adapter, the approval CLI and file-backed sessions with replay are still deferred.
- Windows is out of scope: the Unix-socket transport is the only `Transport` implementation.

## Hand-off to next story

S4 inherits a working process model and one open surface: the tool layer — concrete tools behind
facades, confinement, the real provider adapter, the approval CLI and file sessions (R12–R19, R26).
