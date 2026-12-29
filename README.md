# innervate-rs

[![status](https://img.shields.io/badge/status-in%20production%20use-brightgreen)](#status)
[![version](https://img.shields.io/badge/version-0.1.0-blue)](#status)
[![rust](https://img.shields.io/badge/rust-1.85%2B-orange)](#quick-start)
[![platform](https://img.shields.io/badge/platform-linux%20%7C%20unix-lightgrey)](#status)
[![surface](https://img.shields.io/badge/surface-library%20%7C%20CLI%20%7C%20daemon-informational)](#what-it-is)
[![license](https://img.shields.io/badge/license-BSD--3--Clause-blue)](LICENSE)

**A Rust agent harness for native agentic applications.** innervate is the engine layer between a
model and your application's own capabilities: it runs the agent loop — model calls, streaming,
tool dispatch, approvals — over a typed capability registry the host owns. *The LLM proposes;
deterministic code disposes; the host's policy governs both.* Not an agent framework, not a chat
UI, not a model proxy — the control plane an agentic application is built on. Embed it as a crate
or run it as a small CLI/daemon.

## What it is

- **Engine, not a framework.** One provider-neutral run loop (an explicit state machine); no
  planning graphs, memory/RAG product, workflow engine or multi-tenancy.
- **Host-owned capability surface.** The host registers what exists: `fs.*` (dirfd-relative),
  `process.run`/`git.read` (argv-only, allow-listed, group-killed), `http.get` (connect-time
  egress), reasoning-only `[[expert]]` tools, MCP tools (`[[mcp_server]]`), or your own `Tool`
  impls. Nothing the host did not register can be granted.
- **Policy, approvals, audit.** Per-run policy snapshot (roots, tools, caps, egress, kernel
  confinement), fail-closed approvals (human `y`/`a`/`n` or explicit audited auto-approve),
  transformed results, an append-only per-run session log with deterministic replay, and
  long-conversation transcripts (`--session`).
- **Budgets.** Turns, tool calls, fan-out, wall/tool deadlines, provider retry budget, token and
  cost caps against a host-owned integer price table, bytes in/out, subprocess CPU/memory
  rlimits; provider rate limits and quota refusals are a recoverable state, not a crash.
- **Provider-neutral.** One shipped adapter (`genai`) reaches OpenAI, DeepSeek, OpenRouter,
  Anthropic, Gemini and local servers by model namespace + base URL; `Provider` stays a contract.
- **Surfaces.** Rust library (primary), `-p` one-shot, foreground daemon + Unix-socket client,
  stdio MCP server (`innervate mcp serve`), zero-key demo mode, opt-in live smoke. Linux/Unix v1.

## Status

**In production use.** The v1 engine surface is complete; innervate runs in internal tools and
real production workflows. Version 0.1.0, API still evolving, Linux/Unix only. Gate: fmt, clippy
`-D warnings`, **301 Rust tests**, **155 black-box integration tests** (CI), panic-free scan and
hygiene guard; `just live` exercises a real OpenRouter endpoint when a key is present.

## Quick start

```sh
cargo build --release                                   # engine library only (default features = [])
cargo build --release --features cli,demo               # binary + zero-key demo provider/tools
cargo build --release --features cli,provider-genai     # binary + real genai adapter
cargo build --release --features cli,provider-genai,mcp # + MCP edge adapter
```

Demo smoke (no key, no daemon): `innervate -p "TEXT hi"`.

Real provider — key from the environment (never from the file), config at
`$XDG_CONFIG_HOME/innervate/config.toml` (or `--config <path>`):

```sh
export INNERVATE_PROVIDER_KEY=...
```

```toml
provider = "genai"
provider_model_id = "open_router::<vendor>/<model>"   # also openai::…, deepseek::…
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
innervate -p "Explain the failing test"   # one-shot in-process; --model/--effort/--session per run
innervate start                           # daemon in the foreground
innervate run "Summarise the diff"        # one prompt through the daemon
innervate status; innervate sessions; innervate replay <run_id>
```

## Where to read next

| Question | Read |
|---|---|
| How does it work? | [`docs/proposal.md`](docs/proposal.md) (authoritative design) |
| Why was it decided that way? | [`docs/decisions.md`](docs/decisions.md) |
| Exact CLI / protocol / config / tool surface | [`docs/reference.md`](docs/reference.md) |
| What is done, what is next | [`roadmap/ROADMAP.md`](roadmap/ROADMAP.md) |
| Intended uses / future direction | [`docs/use-cases.md`](docs/use-cases.md) |
| Working rules (tests, structure, gates) | [`AGENTS.md`](AGENTS.md) |

Development: `just check` (fmt, clippy, hygiene, tests), `just integration` (black-box suite),
`just panic-free`, `just live` (opt-in real-endpoint smoke; skips without a key).
