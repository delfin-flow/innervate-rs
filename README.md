# innervate-rs

A Rust library + single binary that attaches an LLM to an application's **own** capability
registry: the host registers what exists, the host owns the policy for what is allowed, and every
tool call is validated, authorised, executed with the least authority available, transformed and
audited before the model sees a result.

> *Private project — the design is not yet for public release.*

## Requirements

- **Rust ≥ 1.85** (MSRV); the repo pins `1.100.1` via `rust-toolchain.toml`.
- **just** (optional, for the `just check` gate).
- **cargo-nextest** (optional — `just test` falls back to `cargo test` with a message when it is missing).

## What it is / is not

`innervate-rs` is a low-ceremony boundary that accepts a host's typed capabilities and policy, then
runs a provider-neutral model/tool loop without taking over the application's architecture. It is
not an agent framework (no planning, memory product, or workflow engine), not a second service
locator (it adapts the host's registry), and not a security product (in-process policy does not
replace OS isolation). The crate grants no capability the host has not registered.

## Shape

```
src/
  main.rs              thin: bootstrap → commands::dispatch
  lib.rs               pub mod … (the crate is the real API)
  domain/              message, tool call, catalogue, policy, budget, usage, error, exit, event, config, approval
  contracts/           Provider, Tool, Policy, Transform, Transport, Session, Clock, Fs, Config, ApprovalSource, RunService
  facades/             clock (OS seam); provider/fs/process/network land in a later milestone
  components/          run loop (state machine), fragment accumulator, session storage
  commands/            CLI surface (dispatch stub; the full surface lands next)
  registry.rs          the singleton registry (define_registry!)
  boot.rs              the only place that constructs and registers
tests/                 hygiene guard + in-process conformance suite
docs/                  proposal.md + index.md + decisions.md
roadmap/               ROADMAP.md + handoffs/
```

## Dependencies

| Crate | Why |
|---|---|
| `singleton-registry` | the JigsawFlow DI substrate — typed, thread-safe singleton registry (R8) |
| `serde` + `serde_json` | wire serialisation of domain types and the R5 error envelope |
| `tokio` | async runtime: channels (sync), deadlines (time), test macros |
| `tokio-util` | `CancellationToken`, threaded through provider, tool and deadlines (R23) |
| `futures-core` / `futures-util` | the `Stream` contract and its construction/consumption |
| `assert_cmd` + `predicates` (dev) | declared now so the binary test suite compiles from the start (R29) |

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

## For contributors

Design lives in `docs/proposal.md` (authoritative) and `docs/decisions.md` (the record); status in
`roadmap/ROADMAP.md`; the quality gate is `just check` (fmt + clippy `-D warnings` + hygiene + tests).
Read `AGENTS.md` for the working contract.
