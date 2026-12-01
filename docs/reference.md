# Reference

Detailed surface reference for `innervate-rs`: the CLI, the runtime and wire protocol, configuration,
the demo milestone surface, the tree, dependencies and exit codes. The summary and the working
commands live in `README.md`; the design is `docs/proposal.md`.

## CLI surface

The single binary is both the runtime and the client (R2). `-h`/`--help` and `--version` always
work; every action is reachable from the CLI.

| Command | What it does |
|---|---|
| `innervate run [PROMPT]` | Run a prompt (the primary command — also the default when no subcommand is given). Prompt from the positional argument, `--prompt`, or stdin; a run with no prompt is a usage error, never a hang. |
| `innervate start` (`-s`, `--start`) | Run the runtime in the foreground (the daemon). Canonical spelling is `start`; `--start` is a hidden alias. |
| `innervate stop` | Shut the runtime down, cancelling in-flight runs. |
| `innervate cancel <run_id>` | Cancel one run (distinct from `stop`: same event outcome, smaller blast radius). |
| `innervate status` | Show the runtime status (instance id, protocol version, runs). |
| `innervate tools` | List the tool catalogue for the daemon's policy profile. |
| `innervate sessions` | List the runs the daemon knows (in-memory only; empty after a restart). |

Read commands (`status`, `tools`, `sessions`) and `run` take `--json`. `run --json` emits NDJSON —
one event or result per line, `schema_version` in every envelope — and never interleaves with human
rendering. Human mode puts the rendered result on stdout and progress on stderr; stdout stays
pipeable.

## Runtime and protocol

- **Single instance (R4/D1).** `start` binds the control socket first: a live listener → an
  explanatory error, a stale socket → verified-then-reclaimed (connect, check path type/ownership,
  then unlink), a clean exit → unlink. It also holds an advisory `flock` on a lock file for its
  lifetime (never a PID file).
- **Socket (R3).** `$XDG_RUNTIME_DIR/innervate/v1/control.sock` when `XDG_RUNTIME_DIR` is set, else
  a `0700` directory under `$TMPDIR` keyed by the effective uid. The directory is verified to be
  owned by the current user and not a symlink before use; the socket is `0600` in a `0700` dir. A
  too-long socket path is refused with an `ENAMETOOLONG`-shaped error rather than truncated.
- **Framing (R3).** Length-prefixed frames with a hard maximum; an oversized length is rejected
  before any buffer of that size is allocated.
- **Handshake (R6).** Negotiates protocol version, instance id, features and max frame at connect.
  A protocol version mismatch returns `unsupported_version`.
- **Requests (R5).** `runs.start`, `runs.attach { run_id, from_seq }`, `runs.cancel`,
  `runtime.stop`, `runtime.status`, `tools.list`, `sessions.list`, `approval.respond
  { run_id, call_id, token, outcome }`. Every run event carries the per-run `seq`; `runs.attach`
  replays from `from_seq` so a client resumes mid-run or receives the terminal snapshot. An
  unknown run id returns `run_not_found` (a protocol code, not one of R5's nine machine codes).
- **Approvals (R20).** `ApprovalRequired` goes out, an `approval.respond` comes in, keyed by run id
  + call id + token. A late/duplicate response is ignored deterministically; a timeout or a client
  disconnect while a run awaits approval is fail closed (the run fails with `approval_required`,
  never an implicit yes). A non-interactive client never prompts for input.

The transport is behind the `Transport` contract, so socket specifics never reach command handlers.

## Configuration

`start` reads `$XDG_CONFIG_HOME/innervate/config.toml` (or `~/.config/innervate/config.toml`), or a
path given with `--config`. Precedence is CLI flag > env > file > default. Credentials are **never**
in the file (R21): a real provider's key is read from the environment (`INNERVATE_PROVIDER_KEY`) by
the component that needs it.

```toml
# innervate/config.toml — all fields optional
provider_model_id = "claude-sonnet"   # a real model id requires INNERVATE_PROVIDER_KEY in the env
policy_profile_path = "/path/to/policy.toml"

[limits]
max_turns = 20
max_tool_calls = 40
approval_wait_ms = 60000
run_deadline_ms = 300000
tool_deadline_ms = 30000
```

The policy profile (referenced above) is the host-owned, immutable-for-the-run snapshot (R13):

```toml
# policy.toml — all fields optional
read_only = false                    # true denies every non-read-only tool
allowed_tools = ["fs.read", "fs.list"]   # absent = all registered tools allowed
require_approval = false
network_allowed = false
credentials_allowed = false

# Resource rules for the `fs.*` tools (R13/R15). Absolute paths only: a relative root never
# matches a canonical resource, so it denies (fail closed).
allowed_roots = ["/srv/work"]        # absent = no resource rule
max_read_bytes = 262144              # a larger read fails with `read_cap_exceeded`
max_write_bytes = 262144             # a larger write fails with `write_cap_exceeded`
max_list_entries = 200               # default 1000 when unset
follow_symlinks = false              # default false: a symlink component is refused
```

The rules are applied in the loop **before** the tool runs: the resource path is canonicalised
against the run's base directory, a `..` that escapes it is refused, then the snapshot decides
(`policy_denied` is a different outcome from a tool failure, R5/R20).

## Provider and tools

This milestone still ships the deterministic **demo provider** — the stand-in for the real `genai`
adapter — and keeps the **demo tool catalogue** (`echo`, `secret`, `slow`, `spawn`) registered
beside the first real family. The demo provider maps the prompt to a script:

| Prompt | Behaviour |
|---|---|
| `TEXT <s>` | one `text_delta` of `<s>`, then `run_finished` |
| `TOOL <name> <json>` | one tool call to `<name>`, then (after the result) `text_delta("done")` and `run_finished` |
| anything else | `text_delta("demo")`, then `run_finished` |

### `fs.*` (the first real tool family)

One verb over one resource domain each, executed through the `Fs` contract behind the
`facades/fs.rs` facade (dirfd-relative `cap-std` access — R15):

| Tool | Effect | Arguments | Result |
|---|---|---|---|
| `fs.list` | read-only | `path` | `path`, `entries` (sorted), `count` |
| `fs.stat` | read-only | `path` | `path`, `exists`, `is_file`, `is_dir`, `size_bytes` |
| `fs.read` | read-only | `path` | `path`, `contents` (UTF-8, lossy), `size_bytes` |
| `fs.write` | write | `path`, `contents` | `path`, `bytes_written` |
| `fs.write_tmp` | write | `contents` | `path` (inside the run temp dir), `bytes_written` |

Schemas are strict: a missing or unknown field is `tool_invalid_input`. The run loop canonicalises
the `path` argument and authorises the result before the tool executes, and hands the tool the
canonical path. `process.run`, `git.read`, `http.get` and Landlock confinement are still to come.

## Platform

**v1 is Linux/Unix-only.** The Unix-socket transport is the current `Transport` implementation; the
`Transport` contract is the seam for a later named-pipe/HTTP transport. Nothing in this milestone
claims Windows support.

## Shape

```
src/
  main.rs              thin: bootstrap → commands::dispatch
  lib.rs               pub mod … (the crate is the real API)
  domain/              message, tool call, catalogue, policy, budget, usage, error, exit, event,
                       config, approval, protocol (the versioned wire envelopes)
  contracts/           Provider, Tool, Policy, Transform, Transport, Session, Clock, Fs, Config,
                       ApprovalSource/ApprovalRegistry, RunService
  facades/             clock, socket (transport + runtime dir + lock), config/policy loader,
                       fs (cap-std, the only file-system touch), demo provider + tools, random
                       (the OS seam; `unsafe` lives only here)
  components/          run loop (state machine), fragment accumulator, session storage,
                       approval bridge, runtime (daemon), client, tools (`fs.*`)
  commands/            CLI surface, one module per subcommand, thin handlers
  registry.rs          the singleton registry (define_registry!)
  boot.rs              the only place that constructs and registers
tests/                 hygiene guard + in-process conformance suite + CLI surface lock +
                       socket conformance re-run; tests/integration/ = TypeScript black-box suite
docs/                  proposal.md + index.md + decisions.md + reference.md
roadmap/               ROADMAP.md + handoffs/
```

## Dependencies

| Crate | Why |
|---|---|
| `singleton-registry` | the JigsawFlow DI substrate — typed, thread-safe singleton registry (R8) |
| `serde` + `serde_json` | wire serialisation of domain types and the R5 error envelope |
| `tokio` | async runtime: channels, deadlines, Unix sockets, signals, process supervision |
| `tokio-util` | `CancellationToken`, threaded through provider, tool and deadlines (R23) |
| `futures-core` / `futures-util` | the `Stream` contract and its construction/consumption |
| `clap` | the CLI surface (R1): derive-based parsing of the full command set |
| `toml` | the config file and policy profile (R13/R21) |
| `libc` | `flock` (advisory lock) and process-group signalling — std exposes neither |
| `cap-std` | dirfd-relative (capability-relative) file-system access for the `fs.*` tools — the checks apply to the object actually opened (R15) |
| `assert_cmd` + `predicates` (dev) | the Rust binary surface lock (R29) |

## Exit codes (R1)

| Code | Meaning |
|---|---|
| 0 | ok |
| 1 | internal / other |
| 2 | usage |
| 3 | config |
| 4 | runtime not running |
| 5 | policy denied |
| 6 | approval required |
| 7 | tool failure |
| 8 | cancelled |
