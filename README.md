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

```sh
cargo build --release
innervate start                        # daemon in the foreground
innervate run "TEXT hi"                # one prompt, human rendering
innervate status                       # instance id, protocol version, runs
```

Config lives in `$XDG_CONFIG_HOME/innervate/config.toml`; the provider key comes from
`INNERVATE_PROVIDER_KEY`, never from the file. Rust ≥ 1.85 (MSRV); `just check` runs the full gate
(fmt, clippy `-D warnings`, tests).

## Where to read next

| Question | Read |
|---|---|
| How does it work? | [`docs/proposal.md`](docs/proposal.md) (authoritative design) |
| Why was it decided that way? | [`docs/decisions.md`](docs/decisions.md) |
| Exact CLI / protocol / config / tool surface | [`docs/reference.md`](docs/reference.md) |
| What is done, what is next | [`roadmap/ROADMAP.md`](roadmap/ROADMAP.md) |
| Working rules (tests, structure, gates) | [`AGENTS.md`](AGENTS.md) |
