# Market landscape — agent engines, harnesses, policy and sandboxes

Observed **2026-12-31** (GitHub REST, crates.io API, npm registry + downloads API). Adoption
numbers are proxies; inference is labelled.

## Evidence snapshot

| Layer | Reference points (2026-12-31) |
|---|---|
| **Coding harnesses / CLI apps** — saturated, huge | OpenCode 238,250★ · 3.68M npm/wk (Rust); Claude Code 161,094★ · 10.7M/wk; Codex 140,836★ · 29.2M/wk (Rust); Gemini CLI 110,487★ · 0.58M/wk; OpenHands 96,771★; Goose 58,425★; Aider 50,658★ (last push 2026-05); Pi (pi-mono) 9.26M/wk (TS/Node monorepo: `chord`, `pi-ai`, `pi-durable`, SDK); oh-my-pi 42,309★ · 0.51M/wk (Pi fork, ~80k lines Rust core); Crush 29,914★ |
| **Embeddable agent SDKs / frameworks** — where embedding volume is, vendor-anchored | Claude Agent SDK 22.0M npm/wk (JS/Python, Anthropic, created 2025-09); OpenAI Agents SDK 31,713★; OpenRouter Agent SDK (`@openrouter/agent` 1.3.2) 186k/wk, created 2026-04; Vercel AI SDK 28,831★ (`ai` 7.1.23); Mastra 30,446★; Pydantic AI 22,034★; Google ADK 22,905★; LangGraph 47,065★; CrewAI 62,434★; AutoGen 62,032★ |
| **Rust engines / crates** — one breakout, then a fragmented tail; Rust is now table stakes | `rig` 9,581★ / `rig-core` 2.80M dl 90d; `rmcp` 74.4M dl total / 43.0M dl 90d; `agent-client-protocol` (ACP) 4,979★ / 3.71M dl 90d; `genai` 446k dl 90d; `swiftide` 825★ / 2.8k dl 90d (pivoted RAG + graphs); `langchain-rust` 13.8k dl 90d; `llm-chain` 14.8k dl 90d (no release since 2023); `autoagents` 10.8k dl 90d; `everruns` 2.7k; `praxo-core` 2.2k (embeddable Rust agent framework with policy hooks, approvals); `awaken` 10.5k total; `praxis-policy` family 191k dl 90d (Cedar/CEL/OPA policy runtime); `bashkit` 148k dl 90d (sandboxed bash); OpenHuman 43,399★ GPL-3.0 ("Rust library for developers", fleet/token benchmarks); herdr 57,046★ (terminal runtime for agents); Nasiko 11,814★ (observe/route/govern coding agents); zeron 4,033★ (control plane over coding agents) |
| **Governance / policy / approvals** — loud, moving to the perimeter | OpenShell 22,902★ (CNCF; kernel-level policy, formally checked policy changes, runs OpenCode); nono 5,671★ (kernel sandbox + credential/network/tool policy, wraps Claude Code, Codex, Pi, OpenCode, Goose…); Perplexity SPACE 2,215★ (Firecracker sandboxes); Cordum 503★ (control plane + approvals, hooks Claude Code); emisar 470★ (remote actions via CLI/MCP, policy/approval); Tandem 125★ ("The model proposes. Tandem enforces." — the same sentence shape as ours); hol-guard 1,303★; docker/mcp-gateway 1,672★ |
| **Sandbox infrastructure** — sells the capability environment | Daytona 71,019★; Wasmer 21,346★; OpenSandbox 18,719★; E2B 15,447★; CubeSandbox 13,795★; Composio 31,835★; sandcastle 9,703★; flue 8,760★ |

Repo-count density (GitHub search, 2026-12-31): "agent harness" 44,866 · "agent engine" 44,444 ·
"agent sandbox" 19,261 · "agent control plane" 4,892 · Rust "agent runtime" 1,488 · Rust "agent"
38,408. **Every generic category noun is saturated.**

## What the numbers say

1. **The harness app layer is closed to a new entrant.** Claude Code, Codex, OpenCode, Pi, Goose
   and Crush own the terminal; all ship their own loop in TS/Python/Rust. "Adopt innervate as
   your engine instead of yours" is the hardest pitch in the market — the harness *is* its loop,
   and oh-my-pi (Pi fork, 80k lines of Rust core) shows the Rust path is already being taken by
   harnesses themselves. A technical conversation with Pi is worth having; it is not a market bet.
2. **The embeddable-engine layer is where the volume is — and it is vendor-anchored.** Claude
   Agent SDK at 22M weekly pulls is the size of the slot; OpenAI/Google/OpenRouter/Vercel/Mastra
   occupy the rest. Nothing in that tier is Rust, and none of the non-vendor SDKs sells the
   **host-owned capability boundary + fail-closed policy + per-run audit/budget** as the core.
   That is innervate's slot. `rig-core` at 2.8M dl/90d shows the Rust embedder base is real but
   an order of magnitude smaller than the vendor ecosystems — a credible niche, not a platform.
3. **Governance is the loudest adjacent trend, and it is moving to the perimeter.** OpenShell
   (CNCF), nono, Cordum, emisar, Tandem and hol-guard all sell policy/approval/audit *around*
   existing agents: kernel sandboxes, MCP gateways, firewalls, control planes. "We do
   policy/approval/audit" alone therefore reads as *yet another agent firewall* — a crowded,
   capital-heavy lane. Innervate's difference is the **location** of the boundary: inside the
   loop's single ordered pipeline, per run, in-process, over a typed host capability registry —
   not a gateway wrapping someone else's agent.
4. **The sandbox lane has moved to "sandbox the harness you already use."** OpenShell runs
   OpenCode; nono wraps Claude Code/Codex/Pi/OpenCode; Daytona/E2B/SPACE sell the environment.
   For the isolated-agentic-ops story the sandbox is the *capability environment*; innervate is
   the engine of an agent the operator **built** — a fixed job with narrow, domain tools (the
   `docs/use-cases.md` §3 shape). Real, narrow, and needs a reference recipe to be credible.
5. **Rust is table stakes, not a differentiator.** The top of this market is Rust (OpenCode,
   Codex, OpenHuman, OpenShell, nono, Nasiko, herdr). Lead with the guarantee, not the language.

## Where innervate fits

**The slot (inference, supported by 2 and 3):** an in-process, provider-neutral agent **engine**
whose differentiator is the boundary — host-registered typed capabilities, a per-run immutable
policy snapshot, fail-closed typed refusals the model sees, spend/token/byte/process budgets,
append-only audit with deterministic replay, OS confinement as an honest integration. No TUI, no
framework (no planning graphs/memory/workflows), no service stack, Linux single binary.

**Not the slot:** a coding harness; a gateway/firewall around other agents; another Rust agent
loop competing with `rig`/LangGraph on features; an enterprise control plane (that market buys
managed platforms).

**Honest ceiling:** crates adoption in the hundreds-to-low-thousands, a few external embedders,
reputation as the governance-first Rust engine. Not a business on its own at v0.1.1 — it is the
open artifact that makes the services/product lanes legible.

## Assessment of the external (ChatGPT Go) answer

Three claims were reported: (a) the positioning paragraph, (b) the "first demonstration =
Pi → Innervate via MCP → host capabilities, in a disposable container", (c) the container
critique ("a Dockerfile is a quick first step, but a production job service needs job lifecycle,
workspace setup, per-job policy, resource limits, cancellation, network restrictions, secrets,
artifact extraction, audit, cleanup").

### (a) Positioning paragraph — accurate

It restates the README correctly ("Rust-native, embeddable agent runtime... library or standalone
process... inside a separate sandbox when isolation is required"). Usable, with one wording
caveat (see *Labels* below).

### (b) The MCP demonstration — wrong direction, but a real edge hidden in it

As proposed it inverts the product: innervate becomes a *tool server* inside Pi, not the engine
under a surface. What `innervate mcp serve` actually is today (D28): a stdio MCP server that
publishes the registered tool catalogue; `tools/call` goes through validation → policy → real
supervisors → transform, **no daemon, no socket, no run loop**, and an approval-gated call
**fails closed** because no interactive client can answer. So that demo would show: a governed
`fs.*`/`process.run`/`http.get` MCP server — the most commoditised rung of the market (the
filesystem MCP server, Docker MCP Gateway, per-tool policy gateways, nono/Cordum), while
hiding everything innervate actually is (loop, policy snapshot, budgets, approvals, audit,
replay, sessions, experts, fallback chain).

The user's own reading of the drift is the useful one: **innervate as a governed capability
broker for MCP hosts** — register the host's typed domain tools, expose them over MCP under a
policy profile, and any MCP host (Claude Code, Codex, Pi, an IDE) gets them governed, audited
and transform-checked. That is a genuine distribution channel (innervate inside the big
harnesses instead of competing with them) but it is (i) a gateway, (ii) approval-incomplete
until a host can answer approvals over MCP (elicitation) or a profile pre-authorises, and (iii)
still not a showcase of the engine. Keep it as a **second** demo after the engine demo, not the
first.

### (c) Container critique — right list, wrong ownership map

| Job-service need | Who supplies it today |
|---|---|
| job lifecycle | the container / orchestrator (one container = one job) |
| workspace setup | volume/bind per job + innervate `allowed_roots` policy |
| per-job policy | innervate `--policy-profile` + per-run immutable snapshot (kernel domain is daemon-wide, D12 — one container per job matches that) |
| resource limits | container cgroups + innervate budgets (turns, tokens, cost, bytes, wall, subprocess rlimits) |
| cancellation | innervate (`runs.cancel`, token propagation, process-group kill + reap) |
| network restrictions | **the container** — `http.get`'s connect-time gate is one tool, not a sandbox; must be stated as the deployment contract |
| secrets handling | container/secret mount + `INNERVATE_PROVIDER_KEY` from env; innervate's credential custody (R21) keeps them out of descriptions/env/logs |
| artifact extraction | volume mount / host upload — **no first-class artifact store** (real gap) |
| audit collection | innervate NDJSON session log, replayed deterministically |
| cleanup | disposable container |

So the critique mistakes *what a production job service needs* for *what innervate lacks*: seven
of ten items are engine-owned or one config line; the genuinely missing pieces are the reference
image/recipe, the artifact store, and the network-boundary statement (the container's job). For
a first demonstration, packaging **is** the point — the evaluator wants to see the boundary
tested, not a service built. The one real deliverable the answer identifies is the **reference
container recipe**, which the repo's own 2026-12-31 review also flags (gap 5).

## Labels — crowded, and two mislead

- **"harness"** now connotes a coding-agent app ("agent harness" 44.9k repos; OpenHuman, Pi,
  deepagents all call themselves harnesses). The README/Cargo description currently says
  "agent harness"; in this market that invites the wrong comparison. **"engine"** or "in-process
  engine" with the boundary/guarantee spelled out is the safer lead.
- **"control plane"** is taken by meta-orchestrators over existing coding agents (claude-code-router
  38.8k★, loopx, mission-control, zeron, compozy). Avoid as the lead noun.
- **"runtime"** is claimed by terminal/sandbox runtimes (herdr, Nasiko, OpenShell, nono). Usable
  in body text, weak as a headline.
- **"Rust"** is table stakes; lead with the guarantee, mention Rust as the delivery form.
