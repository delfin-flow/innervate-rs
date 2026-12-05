# innervate-rs

A Rust library + single binary that gives a Rust application its **own** LLM agent loop — model
calls, thinking, tool calls, approvals and audited run events — over the host's **own** capability
registry. It exists so a Rust engine or backend (an embedded/Tauri surface, a daemon, a CLI) can do
agentic operations **in-process**. Doing that today means driving a third-party agent harness from
the side — **pi.dev, over its `--rpc` interface** — so the loop, the thinking and the policy belong
to the harness rather than to the application. Here the host registers what exists, the host owns
the policy for what is allowed, and every tool call is validated, authorised, executed with the
least authority available, transformed and audited before the model sees a result.

> *Early work — 0.1.0, pre-release API. Published as a readable reference implementation;
> the design may still change.*

## Requirements

- **Rust ≥ 1.85** (MSRV); the repo pins `1.100.1` via `rust-toolchain.toml`.
- **just** (optional, for the `just check` gate).
- **cargo-nextest** (optional — `just test` falls back to `cargo test` when it is missing).
- **Node.js ≥ 20 + pnpm** (for `just integration`; the TypeScript suite installs into
  `tests/integration/node_modules`, which is gitignored).

## What it is

`innervate-rs` is the model/tool loop as a dependency: it accepts a host's typed capabilities and
policy, then runs a provider-neutral run loop without taking over the application's architecture.
The crate grants no capability the host has not registered.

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

The provider, the tool surface, the approval gate and the session store are configured in
`$XDG_CONFIG_HOME/innervate/config.toml`; credentials come from the environment
(`INNERVATE_PROVIDER_KEY`), never from the file. The exact surface is in `docs/reference.md`.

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
