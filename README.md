# innervate-rs

[![status](https://img.shields.io/badge/status-in%20development-orange)](#status)
[![production ready](https://img.shields.io/badge/production-not%20ready-red)](#status)
[![license](https://img.shields.io/badge/license-BSD--3--Clause-blue)](LICENSE)

A Rust library + single binary that gives a Rust application its **own** LLM agent loop — model
calls, thinking, tool calls, approvals, audited run events — over the host's **own** capability
registry. So a Rust backend can do agentic operations in-process instead of driving a third-party
agent harness (pi.dev, over its `--rpc` interface) from the side. The host registers what exists,
the host owns the policy, and no capability is granted that the host has not registered.

## Status

**In development — not production ready.** Version 0.1.0, pre-release API, the design still moves,
and `v1` is Linux/Unix-only. Published as a readable reference: real code, tests and a decision log
rather than a supported library.

## Quick start

The default build is the **engine library** (no CLI, no demo tools, no provider dependency tree);
the binary host surfaces are opt-in features:

```sh
cargo build --release                                 # engine library only (default features = [])
cargo build --release --features cli,demo             # binary + zero-key demo provider and tools
cargo build --release --features cli,provider-genai   # binary + real genai adapter, no demo tools
```

With the demo build, no key and no daemon are needed for a one-shot smoke:

```sh
innervate -p "TEXT hi"                 # in-process one-shot, no daemon or socket
innervate start                        # daemon in the foreground
innervate run "TEXT hi"                # one prompt through the daemon, human rendering
innervate status                       # instance id, protocol version, runs
```

For a real provider, build with `cli,provider-genai`, select `genai` in config, and supply the key
from the environment (never from the file):

```sh
export INNERVATE_PROVIDER_KEY=...
```

```toml
# $XDG_CONFIG_HOME/innervate/config.toml
provider = "genai"
provider_model_id = "claude-sonnet"

[limits]
max_total_tokens = 100000
max_cost_micros = 5000000

# Host-owned price table (integer micro-units per million tokens); required when a cost cap is set.
[pricing."genai"."claude-sonnet"]
input = 3000000
output = 15000000
```

Config lives in `$XDG_CONFIG_HOME/innervate/config.toml`; the provider key comes from
`INNERVATE_PROVIDER_KEY`, never from the file. `innervate -p` runs one loop in-process; `start`
serves the daemon/socket surface. Rust ≥ 1.85 (MSRV); `just check` runs the gate (fmt, clippy
`-D warnings`, hygiene, tests), `just panic-free` scans production panic points, and
`just integration` runs the TypeScript black-box suite.

## Where to read next

| Question | Read |
|---|---|
| How does it work? | [`docs/proposal.md`](docs/proposal.md) (authoritative design) |
| Why was it decided that way? | [`docs/decisions.md`](docs/decisions.md) |
| Exact CLI / protocol / config / tool surface | [`docs/reference.md`](docs/reference.md) |
| What is done, what is next | [`roadmap/ROADMAP.md`](roadmap/ROADMAP.md) |
| Intended uses / future direction | [`docs/use-cases.md`](docs/use-cases.md) |
| Working rules (tests, structure, gates) | [`AGENTS.md`](AGENTS.md) |
