# innervate-rs

A Rust library + single binary that attaches an LLM to an application's **own** capability
registry: the host registers what exists, the host owns the policy for what is allowed, and every
tool call is validated, authorised, executed with the least authority available, transformed and
audited before the model sees a result.

> *Early work — 0.1.0, pre-release API. Published as a readable reference implementation;
> the design may still change.*

## Requirements

- **Rust ≥ 1.85** (MSRV); the repo pins `1.100.1` via `rust-toolchain.toml`.
- **just** (optional, for the `just check` gate).
- **cargo-nextest** (optional — `just test` falls back to `cargo test` when it is missing).
- **Node.js ≥ 20 + pnpm** (for `just integration`; the TypeScript suite installs into
  `tests/integration/node_modules`, which is gitignored).

## What it is / is not

`innervate-rs` is a low-ceremony boundary that accepts a host's typed capabilities and policy, then
runs a provider-neutral model/tool loop without taking over the application's architecture. It is
not an agent framework (no planning, memory product, or workflow engine), not a second service
locator (it adapts the host's registry), and not a security product (in-process policy does not
replace OS isolation). The crate grants no capability the host has not registered.

**v1 is Linux/Unix-only** — the Unix-socket transport is the only `Transport` implementation.

## Commands

```sh
just check          # fmt + clippy -D warnings + hygiene + tests (the quality gate)
just integration    # builds the binary, then runs the TypeScript black-box suite
just lint           # clippy only
just test           # cargo-nextest, or cargo test
just hygiene        # the surface guard alone
just build          # release-ish build
```

## Using it

```sh
innervate start            # run the daemon in the foreground (--start is a hidden alias)
innervate run "TEXT hi"    # run a prompt against the running runtime, human rendering
innervate run --json "TEXT hi"
innervate run --auto-approve "TOOL echo {}"   # explicit, audited host decision
innervate status           # instance id, protocol version, runs
innervate tools            # tool catalogue for the daemon's policy profile
innervate cancel <run_id>  # cancel one run
innervate sessions         # the runs the daemon knows + the ones its session store recorded
innervate replay <run_id>  # re-emit a recorded run's session entries, in order (no provider)
innervate stop             # shut the runtime down
```

The shipped default is a deterministic **demo provider** (`TEXT <s>` / `TOOL <name> <json>` /
`TOOLS [{"name": … , "arguments": …}, …]` for a multi-call turn), selected by
`provider = "demo"`. The real **`genai` adapter** is available behind
`--features provider-genai` and selected in config (`provider = "genai"` +
`provider_model_id = "…"` + `INNERVATE_PROVIDER_KEY`); it also accepts a per-request model
selection for the reasoning-only expert seam (D10/R31). The demo tool catalogue (`echo`,
`secret`, `slow`, `spawn`) stays registered as the provider-free ground truth. The first real capability family is the narrow **`fs.*`** set (`fs.list`, `fs.stat`,
`fs.read`, `fs.write`, `fs.write_tmp`), executed through the `Fs` contract behind a dirfd-relative
facade; the run's policy profile decides its roots, byte/entry caps and symlink behaviour. The
process-backed pair `process.run` (argv only, never a shell) and `git.read` (closed verb set) runs
through the `Process` supervisor: executable allow-list, scrubbed environment, capped streams, a
deadline, and process-group termination on cancel so a grandchild never outlives the call.
`http.get` runs through the `Network` facade, which decides egress at connect time (resolve, refuse
any non-public answer, pin the approved address), never follows redirects, ignores proxy variables
and caps the body. Configured **`expert.<name>`** tools (D10/R31) are reasoning-only: each is one
provider request with an empty tool catalogue on the profile's cheaper model — no tools, no
recursion, no state carried between calls, and the parent authorises the call by name like any
other. A call the policy gates is decided by the attached client: `run` asks on the
terminal (`y` / `a` for the rest of the run / `n`), fails closed with exit 6 when it cannot ask
(`--json`, a pipe, `--non-interactive`), and `--auto-approve` is an explicit host opt-in whose
answer (`auto_approved`) is recorded in the session log (D13).
Sessions are memory-only by default; `session_store = "file"` (R26) writes one append-only NDJSON
audit log per run under `$XDG_STATE_HOME/innervate/sessions/` (`0600` in a `0700` directory), which
survives a restart and can be replayed deterministically — replay reproduces the recorded event
order, not the original timing or races.
Configuration lives in `$XDG_CONFIG_HOME/innervate/config.toml`; credentials are read from the
environment (`INNERVATE_PROVIDER_KEY`), never from the file. Every dependency is justified in
`docs/reference.md` (R10).

## Where to read next

| Question | Read |
|---|---|
| How does it work? | `docs/proposal.md` (authoritative design) |
| Why was it decided that way? | `docs/decisions.md` (D1–D16) |
| What is the exact CLI / protocol / config surface? | `docs/reference.md` |
| What is done and what is next? | `roadmap/ROADMAP.md` + `roadmap/handoffs/` |
| How do I contribute? | `AGENTS.md` (working contract), `docs/index.md` (topic map) |

## For contributors

Every capability is a contract with an implementation behind a facade; `boot.rs` is the only place
that constructs and registers, and the run loop is an explicit state machine that dispatches from
`ToolCallReady` only. The quality gate is `just check` (fmt + clippy `-D warnings` + hygiene +
tests) and the black-box gate is `just integration`.
