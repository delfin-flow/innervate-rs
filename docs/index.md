# Docs index

Entry map for the design contract. `proposal.md` is the authoritative design; `decisions.md` is the
decision record; `reference.md` is the exact current surface. Refresh this file in the same change
that amends any of them.

## proposal.md

| Topic | Section |
|---|---|
| What the product is (one line) | `## One line` |
| Market position / gap | `## Position after research` |
| v1 promise / scope test | `## Position after research` → *v1 promise* |
| Non-goals | `## What it is not` |
| Decisions at a glance | `## Decisions of record` |
| CLI + process model (R1–R6) | `### Surface and process model` |
| Construction shape (R7–R10) | `### Construction shape` |
| Tools, policy, confinement (R11–R21) | `### Tool surface, policy, confinement` |
| Loop, events, accounting (R22–R26) | `### Loop, events, accounting, persistence` |
| Secondary model queries (R31) | `### Secondary model queries` |
| Module containment and degradation (R32) | `### Module containment and degradation` |
| Verification (R27–R30) | `### Verification` |
| Agentic-loop suite (design) | `docs/research/agentic-loop-e2e/PLAN.md` |
| Source tree | `## Composition shape (first commit)` |
| Name + registry state | `## Naming` |
| Guardian / engineering / platform constraints | `## Constraints and boundaries` |
| Unresolved product questions | `## Open questions` |
| External facts (provider versions, competitors) | `## References` |

## decisions.md

| Decision | Topic |
|---|---|
| D1 | single instance |
| D2 | no workspace |
| D3 | TypeScript integration suite |
| D4 | granular policy-gated tool surface |
| D5 | name |
| D6 | provider contract + spike verdict (`ADOPT genai`) |
| D7 | milestone scope boundary (what the first commit defers) |
| D8 | resources are canonicalised before authorisation; caps ride the snapshot |
| D9 | `process.run` argv-only, group-killing supervisor, tool declares its resource |
| D10 | secondary model queries (experts) are reasoning-only tools, never nested runs |
| D11 | `http.get` decides egress at connect time on a pinned address |
| D12 | kernel confinement: daemon-side Landlock before the async runtime, reporting what it enforced |
| D13 | approvals are answered by the client; standing answers stay client-side, every resolution is audited |
| D14 | one append-only session file per run; `replay` reads that file and reproduces order, not timing |
| D15 | bounded parallel fan-out: pure wave planner, atomic batch admission, declared-order commit, `max_outstanding_calls` |
| D16 | a tool's out-of-band accounting rides a reserved `$meta` envelope, lifted into `ToolResult.meta`; the model never sees it |
| D17 | a module failure degrades the app, never ends it: no panic as control flow, guarded module boundaries, degraded modules retired, startup reports and continues |
| D18 | a budget overrun is exit 9, not "internal" |
| D19 | the runtime directory is the instance identity; clients announce it, the daemon logs requests |
| D20 | `provider_base_url` is a product setting: local model servers are first-class |
| D21 | a failed run records a terminal outcome; a provider transport failure is `internal` |
| D22 | a refused call is a typed result the model sees; cancellation and budgets stay terminal |
| D23 | a provider limit is a recoverable provider state; waiting is a host budget (`provider_limited`, exit 10) |
| D24 | host-side spend limits: token and cost caps at the turn boundary, host-owned pricing (`budget_unenforceable`) |
| D25 | the crate is the engine; the binary is a thin host (embed · one-shot · serve); CLI/serve is feature-gated out of the library |
| D26 | demo tools are a feature, absent from production builds |
| D27 | configuration is strict: unknown keys fail loudly (exit 3) |
| D28 | MCP is an edge adapter (`mcp` feature): import `[[mcp_server]]` tools as `mcp.<server>.<tool>`, export via `innervate mcp serve`; loop unchanged |
| D29 | per-run model/provider/effort overrides across crate, daemon and CLI (`provider_effort`, `--model`/`--provider`/`--effort`, `runs.start` params) |
| D30 | long conversations: engine-owned session transcript (`ConversationStore`, `--session`/`session_id`), model/effort switchable per run |
| D31 | `config init`/`config validate`; every config option has a CLI mirror (CLI > env > file > default); config consistency rules |
| D32 | the CLI build always includes the real provider adapter (`cli` implies `provider-genai`; library default stays engine-only) |
| D33 | model fallback chain: a pre-event provider-turn failure moves the run to the next model (event + session entry, retry budget only on the last model) |
| D34 | real-provider config is explicit: `provider_base_url` required for genai, empty strings are config errors, live env has no implicit defaults |
| D35 | release packaging: v0.1.0, Linux x86_64 + aarch64 binaries and crates.io publish from CI on version change; Windows/macOS need a port |
| D36 | JigsawFlow compliance remediation: registry as host capability boundary, boot-only registrar, surface touches no OS |
| D37 | capabilities and media live outside the engine (engine + host API; container is the deployment artefact) |
| D38 | context growth bounded by a declared per-model window and a switchable policy (`context_window_exceeded`) |
| D39 | per-turn usage recorded in the session log (OTel GenAI shape + host price estimate) |
| D40 | the system prompt is a per-run request field, never session history |
| D41 | approvals over the API are a durable request/response, default-deny (booked for S18b) |
| D42 | the core is OS-free and executor-agnostic; host surfaces opt-in per target; platform tiers incl. ESP32-class embedded and browser/WASM (amends D35 clause 3) |

## reference.md

| Topic | Section |
|---|---|
| Command set, flags, JSON output | `## CLI surface` |
| Single instance, socket, framing, handshake, requests, approvals | `## Runtime and protocol` |
| Config file, precedence, policy profile (resource + process + egress + confinement rules), `[[expert]]` profiles | `## Configuration` |
| Session layout, durability policy, restart-visible listing, `replay` | `## Session storage and replay (R26)` |
| Provider, demo catalogue, `fs.*`, the process-backed pair, `http.get` and `expert.<name>` | `## Provider and tools` |
| Platform tiers (D42: Linux/Unix today; Windows/macOS, ESP32-class embedded, browser/WASM planned), panic policy, module containment (null objects, the guard, `panic = "unwind"`), kernel confinement | `## Platform` |
| Source tree | `## Shape` |
| Crates and why each is there | `## Dependencies` |
| Process exit codes (R1) | `## Exit codes (R1)` |

## use-cases.md

| Topic | Section |
|---|---|
| Innervate's role; tools are host capabilities, not engine code | `## Innervate's role, stated plainly` |
| Internal expert service over private workspaces (future) | `## 1. Internal expert service over private workspaces` |
| Long conversations and model/effort switching (S14/S15) | `## 2. Long conversations and per-run model/effort switching` |
| A containerised agent service (docker + innervate) | `## 3. A containerised agent service (docker + innervate)` |
| Other candidate directions | `## 4. Other candidate directions (recorded, not committed)` |

## market/

Entry map for the market knowledge base (positioning, needs, go-to-market). Index: `market/INDEX.md`.

| Topic | File |
|---|---|
| Market snapshot (2026-12-31), where innervate fits, assessment of the external answer | `market/landscape.md` |
| Market-signalled requirements → ranked additions with verdicts | `market/needs.md` |
| Positioning, proof points, first demo, channels, outreach, success measures | `market/go-to-market.md` |
