# innervate-rs

[![status](https://img.shields.io/badge/status-in%20production%20use-brightgreen)](#status)
[![CI](https://github.com/delfin-flow/innervate-rs/actions/workflows/ci.yml/badge.svg)](https://github.com/delfin-flow/innervate-rs/actions/workflows/ci.yml)
[![version](https://img.shields.io/badge/version-0.1.0-blue)](#status)
[![rust](https://img.shields.io/badge/rust-1.85%2B-orange)](#quick-start)
[![platform](https://img.shields.io/badge/platform-linux%20%7C%20unix-lightgrey)](#status)
[![license](https://img.shields.io/badge/license-BSD--3--Clause-blue)](LICENSE)

**A Rust agent harness for native agentic applications.** innervate is the engine layer between a model and your
application's own capabilities: it runs the agent loop — model calls, streaming, tool dispatch, approvals — over a
typed capability registry the host owns. *The LLM proposes; deterministic code disposes; the host's policy governs
both.* Not an agent framework, chat UI or model proxy — the control plane an agentic application is built on, as a
crate or a small CLI/daemon.

## What it is

- **Engine, not a framework.** One provider-neutral explicit state machine; no planning graphs, memory/RAG product, workflow engine or multi-tenancy.
- **Host-owned capabilities.** The host registers what exists — `fs.*`, `process.run`/`git.read` (argv-only, allow-listed,
  group-killed), `http.get` (connect-time egress), `[[expert]]` reasoning tools, MCP tools (`[[mcp_server]]`), your own
  `Tool` impls — gated by a per-run policy snapshot (roots, tools, caps, egress, Landlock).
- **Policy, approvals, audit.** Fail-closed approvals (human `y`/`a`/`n` or audited auto-approve), transformed results, an
  append-only per-run session log with deterministic replay, and long-conversation transcripts (`--session`).
- **Budgets.** Turns, tool calls, fan-out, deadlines, provider retry budget, token and cost caps against a host-owned
  integer price table, bytes in/out, subprocess CPU/memory rlimits; provider rate limits and quota refusals are a
  recoverable state, not a crash.
- **Provider-neutral.** One shipped adapter (`genai`) reaches OpenAI, DeepSeek, OpenRouter, Anthropic, Gemini and local
  servers by model namespace + base URL; `Provider` stays a contract.
- **Surfaces.** Rust library (primary), `-p` one-shot, foreground daemon + Unix-socket client, stdio MCP server
  (`innervate mcp serve`), zero-key demo mode. Linux/Unix v1.

## Status

**In production use.** The v1 engine surface is complete; innervate runs in internal tools and real production
workflows. Version 0.1.0, API evolving, Linux/Unix only. Gate: fmt, clippy `-D warnings`, **329 Rust tests**,
**177 black-box integration tests** (CI), panic-free scan and hygiene guard; `just integration-live` exercises a real OpenRouter
endpoint when a key is present.

## Quick start

```sh
cargo build --release                          # engine library only (default features = [])
cargo build --release --features cli           # binary + real genai adapter (`cli` implies it)
cargo build --release --features cli,demo      # + zero-key demo provider/tools
cargo build --release --features cli,demo,mcp  # + MCP edge adapter
```

Demo smoke (no key, no daemon): `innervate -p "TEXT hi"`. Real provider — key from the environment
(`export INNERVATE_PROVIDER_KEY=...`, never in the file), config at `$XDG_CONFIG_HOME/innervate/config.toml` or `--config <path>`:

```toml
provider = "genai"
provider_model_id = "open_router::<vendor>/<model>"   # namespace required; also openai::, deepseek::
provider_base_url = "https://openrouter.ai/api/v1/"
provider_effort = "high"                              # off|minimal|low|medium|high|xhigh|max
[limits]
max_total_tokens = 100000
max_cost_micros = 5000000
[pricing."genai"."open_router::<vendor>/<model>"]     # host-owned, micro-units per 1M tokens
input = 1000000
output = 2000000
```

```sh
innervate config init                     # write a commented example config; config validate checks it
innervate -p "Explain the failing test"   # one-shot; --provider/--model/--effort are config mirrors
innervate start                           # daemon in the foreground
innervate run "Summarise the diff"        # one prompt through the daemon (per-run overrides)
innervate status; innervate sessions; innervate replay <run_id>
```

No config file at all? Every option is a CLI flag (D31) — with the key exported above:

```sh
innervate -p --provider genai --model open_router::<vendor>/<model>:free \
  --provider-base-url https://openrouter.ai/api/v1/ "Explain the failing test"
```

Read next: [`docs/proposal.md`](docs/proposal.md) · [`docs/reference.md`](docs/reference.md) · [`docs/decisions.md`](docs/decisions.md) ·
[`roadmap/ROADMAP.md`](roadmap/ROADMAP.md) · [`docs/use-cases.md`](docs/use-cases.md) · [`AGENTS.md`](AGENTS.md); dev: `just check`, `just integration`, `just integration-live`.
