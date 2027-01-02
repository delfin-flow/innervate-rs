# innervate-rs

[![status](https://img.shields.io/badge/status-in%20production%20use-brightgreen)](#status)
[![CI](https://github.com/delfin-flow/innervate-rs/actions/workflows/ci.yml/badge.svg)](https://github.com/delfin-flow/innervate-rs/actions/workflows/ci.yml)
[![crates.io](https://img.shields.io/crates/v/innervate-rs.svg)](https://crates.io/crates/innervate-rs)
[![rust](https://img.shields.io/badge/rust-1.85%2B-orange)](#quick-start)
[![platform](https://img.shields.io/badge/platform-linux%20%7C%20unix%20today%20%C2%B7%20embedded%20%2B%20wasm%20planned-lightgrey)](#status)
[![license](https://img.shields.io/badge/license-BSD--3--Clause-blue)](LICENSE)

**A Rust agent harness for native agentic applications.** innervate is the engine layer between a model and your
application's own capabilities: it runs the agent loop — model calls, streaming, tool dispatch, approvals — over a typed
capability registry the host owns. *The LLM proposes; deterministic code disposes; the host's policy governs both.* Not
an agent framework, chat UI or model proxy — the control plane an agentic application is built on, as a crate or a CLI/daemon.

## What it is

- **Engine, not a framework.** One provider-neutral explicit state machine; no planning graphs, memory/RAG product, workflow engine or multi-tenancy.
- **Host-owned capabilities.** The host registers what exists — `fs.*`, `process.run`/`git.read` (argv-only, allow-listed,
  group-killed), `http.get` (connect-time egress), `[[expert]]` reasoning tools, MCP tools (`[[mcp_server]]`), your own
  `Tool` impls — gated by a per-run policy snapshot (roots, tools, caps, egress, Landlock).
- **Policy, approvals, audit.** Fail-closed approvals (human `y`/`a`/`n` or audited auto-approve), transformed results, an
  append-only per-run session log with deterministic replay, long-conversation transcripts (`--session`), a per-run
  system prompt, and per-turn usage telemetry.
- **Budgets.** Turns, tool calls, fan-out, deadlines, provider retry budget, token and cost caps against a host-owned
  integer price table, bytes in/out, subprocess CPU/memory rlimits; provider rate limits and quota refusals are a
  recoverable state, not a crash; a host-declared model fallback chain moves a failing turn to the next model;
  a declared per-model context window with deterministic pruning and a typed pre-dispatch `context_window_exceeded`.
- **Provider-neutral.** One shipped adapter (`genai`) reaches OpenAI, DeepSeek, OpenRouter, Anthropic, Gemini and local
  servers by model namespace + base URL; `Provider` stays a contract.
- **Surfaces.** Rust library (primary), `-p` one-shot, foreground daemon + Unix-socket client, stdio MCP server
  (`innervate mcp serve`), zero-key demo mode. Linux/Unix host surface today; the core is OS-free by
  design (D42), with **ESP32-class embedded** and **browser/WASM** as the portability stress targets.

## Status

**In production use — v0.1.1.** Gate: fmt, clippy `-D warnings`, **354 Rust tests**,
**196 black-box integration tests** (CI), panic-free scan and hygiene guard. Release builds: Linux `x86_64` and
`aarch64` (Raspberry Pi 4 / Debian arm64); the crate publishes to crates.io. Windows and macOS are **not** built — the
transport, supervisor and confinement layers are Unix/Linux-specific and need real portability work, not just a target triple.
The direction is a multi-platform, OS-free core (D42): Windows/macOS host tiers, **ESP32-class embedded**
(firmware as the host, registered peripherals, gateway provider) and **browser/WASM** (host imports as the
capability set, browser sandbox as confinement, gateway provider). Queued as the portability lane; nothing
outside Linux/Unix is claimed until built and tested — analysis: `reviews/2027-01-02-cross-platform-and-embedded-core-review.md`.

## Install & quick start

```sh
cargo install innervate-rs --features cli,mcp   # the bin requires `cli` (crates.io's bare one-liner installs no binary); cli implies the genai adapter
# or a prebuilt archive from GitHub Releases (v<version>):
#   innervate-<version>-x86_64-unknown-linux-gnu.tar.gz    Debian/Ubuntu x86_64
#   innervate-<version>-aarch64-unknown-linux-gnu.tar.gz   Raspberry Pi 4 / Debian arm64
```

From source (`cli` implies the real `genai` adapter; `demo` adds zero-key stand-ins; `mcp` the MCP edge):

```sh
cargo build --release                       # engine library only (default features = [])
cargo build --release --features cli        # binary + real genai adapter
cargo build --release --features cli,demo   # + zero-key demo provider/tools
cargo build --release --features cli,mcp    # + MCP edge adapter
```

Real provider — key from the environment (`export INNERVATE_PROVIDER_KEY=...`), config at
`$XDG_CONFIG_HOME/innervate/config.toml` or `--config <path>`; the endpoint is required explicitly (D34):

```toml
provider = "genai"
provider_model_id = "open_router::meta-llama/llama-3.1-8b-instruct"  # namespace selects the adapter
provider_base_url = "https://openrouter.ai/api/v1/"                   # required when provider = "genai"
provider_effort = "off"                                              # off|minimal|low|medium|high|xhigh|max
[limits]
max_total_tokens = 100000
max_cost_micros = 5000000
[pricing."genai"."open_router::meta-llama/llama-3.1-8b-instruct"]    # host-owned, micro-units per 1M tokens
input = 1000000
output = 2000000
```

```sh
innervate config init                     # write a commented example config; config validate checks it
innervate -p "Explain the failing test"   # one-shot; every config option has a CLI mirror (D31)
innervate start                           # daemon in the foreground; innervate run "…" through it
innervate status; innervate sessions; innervate replay <run_id>
```

No config file? Every option is a CLI flag, e.g. `innervate -p --provider genai --model open_router::<vendor>/<model> --provider-base-url https://openrouter.ai/api/v1/ "…"` with the key exported.
Docs: [proposal](docs/proposal.md) · [reference](docs/reference.md) · [decisions](docs/decisions.md) · [roadmap](roadmap/ROADMAP.md) · [use-cases](docs/use-cases.md); dev: `just check`, `just integration`, `just integration-live` (opt-in, `integration-live.env`).
