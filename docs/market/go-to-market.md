# Go-to-market — positioning, proof, channels, outreach

Companion to `landscape.md` (evidence) and `needs.md` (what to add first). Written 2026-12-31.

## Positioning

**Core:** *The agent engine whose boundary the host owns.* The LLM proposes; deterministic code
disposes; the host's policy governs both — as an embeddable Rust engine, a library or a single
Linux binary, no TUI and no framework.

Audience variants (same truth, different first sentence):

- **Rust embedder:** "Embed a provider-neutral agent loop in your Rust app: your app registers the
  capabilities, the policy is per run and immutable, and every call is audited and replayable."
- **Platform / security reader:** "The capability boundary lives inside the loop, not at the
  perimeter: typed host tools, canonicalised resources, fail-closed approvals, spend caps,
  append-only audit — one pipeline, no gateway service."
- **Container / ops reader:** "A single-binary engine for an agent you build and run inside your
  own sandbox: host tools from the image, host policy per run, budgets that stop the run, a
  replayable log."

**What we do not say:** "framework", "control plane" as the lead noun, "harness" as the lead noun,
"Rust" as the reason, "secure/sandboxed" without qualification, any unreproduced benchmark.

## Proof points — claim → reproducible evidence

The market is saturated with adjectives; innervate's edge is that its guarantees are **testable
without an API key** (demo provider + scripted provider) and deterministic.

| Claim | Reproduce from the repo |
|---|---|
| Every call is validated → canonicalised → authorised → budgeted → executed → transformed → audited | pipeline R14; scripted-provider scenarios (`just integration-llm`) |
| A refusal is typed, visible to the model, and the run continues | R20/D22 scenarios 5, 6, 12 |
| Spend and token caps stop the run at the turn boundary; overrun is exit 9, not a fault | D24/S9 scenarios 20–29; `max_total_tokens`/`max_cost_micros` |
| Provider rate/quota limits are a state, not a crash; exit 10 | D23/S8; the 402 `in_flight_budget_exhausted` story (harnesses surfaced it; the engine waits or classifies it) |
| Kernel confinement is honest and fails closed | D12; Landlock scenario 12 (escape attempt fails) |
| Deterministic replay of a run | `innervate replay <run_id>` on the append-only NDJSON log |
| Process supervision: argv-only, group kill + reap, rlimits | R16/R23; grandchild-reaping tests |
| No key needed to see it | `innervate -p "hello"` (demo provider default) |
| Gate is not a promise, it is a count | 354 Rust tests, 196 black-box integration tests, clippy `-D warnings`, panic-free scan, hygiene guard |
| Not a wrapper: host-registered typed `Tool`s | `Tool` + `PolicySnapshot` + `RunService` (needs the embedding example — `needs.md` §6) |

## The first demo (the article's centre)

One container, one job, one policy file — the shape from `docs/use-cases.md` §3:

1. Image: release binary + a few allow-listed tools (`zip`, `python3`, `pandoc`) + a workspace
   directory; `--network none`; provider key injected at run time.
2. Job input: a zip unpacked to `/work/<job>`; policy profile with `allowed_roots = /work/<job>`,
   `process.run` allow-list, a turn and a cost cap.
3. Run with the **scripted/demo provider** so the recording needs no key and is repeatable, and
   once with a real model for the honest end-to-end path.
4. Show the four moments, not the transcript: (a) a request for a path outside the workspace is
   **refused, typed, seen by the model, and the run continues**; (b) the cost/token cap **stops**
   the run with exit 9; (c) `replay` reproduces the run's decisions in order; (d) the artifact
   lands on the volume and the log/replay is the audit.

This is also the deliverable that answers the container objection — as a *recipe*, not a product
(`needs.md` §3). Build it before writing, record it once, link it from the README.

## Channels, in order

1. **Repo surface first** (already published: crates.io 0.1.1 on 2026-12-31, releases x86_64 +
   aarch64). Fix the entry: first line promise, the zero-key command that works, the container
   recipe link, one comparison row. Nothing else matters until this page converts.
2. **The article** (personal site, then HN / r/rust / r/LocalLLaMA / X / LinkedIn). Title options:
   - "The LLM proposes, deterministic code disposes: a Rust engine where the host owns the boundary"
   - "What your agent is allowed to do should be a per-run policy, not a prompt" 
   - "I built an agent engine that refuses, caps and replays — and shows it without an API key"
   Outline: the problem (who decides what the agent may do — prompt vs code vs perimeter) →
   the boundary in the loop (one pipeline) → the four demonstrable guarantees → what is *not*
   there (no framework, no TUI, no cloud) → honest comparison → the container recipe → what is
   next (context guard, approvals over MCP). Lead with the recording; end with the repo, not a CTA.
3. **Listings** (passive, permanent, zero cost): crates.io keywords/topics; OpenRouter frameworks /
   SDKs list (their Agent SDK is TS; innervate reaches OpenRouter through `genai`); sandbox
   providers' examples/integrations pages (E2B, Daytona, Wasmer, SPACE, OpenSandbox — they want
   agent-agnostic usage examples); MCP registries / lists (the export edge); Rust "awesome" lists
   (`awesome-rust`, LLM/agent lists) and the `awesome-cli-coding-agents` style directories.
4. **Outreach** (below): only after the demo exists, only to the four or five targets with a
   plausible reason.

## Outreach — who could plausibly want this, and what to ask

| Target | What to ask | Odds | Why |
|---|---|---|---|
| **OpenRouter** | a listing/link on their framework & SDK page; an example config in the docs | medium-low | provider-neutral Rust client with an OpenRouter adapter already works; their Agent SDK is TS. The ask is a listing, not a deal |
| **Sandbox providers** (E2B, Daytona, Wasmer, SPACE, OpenSandbox) | an "example/integration" entry: run the innervate engine in a job sandbox | medium | they sell capability environments and want agent-agnostic recipes; the reference container recipe *is* the contribution |
| **MCP ecosystem** (rmcp, MCP registry, Docker MCP catalog) | list the `innervate mcp serve` governed-tool edge | medium | rmcp is the default Rust MCP SDK (43M dl/90d); the edge is real but approval-incomplete |
| **Pi (pi-mono)** and its Rust fork (oh-my-pi) | a technical conversation: innervate as the loop/governance underneath a TUI consumer (events, sessions, approvals, budgets, audit); Pi keeps TUI/skills/prompt layer | low | the user's "Rust-ification" idea; but Pi is a TS monorepo with its own runtime packages and oh-my-pi already moved a Rust core — treat as feedback and a possible front-end example, not a bet |
| **Rust agent ecosystem** (`rig`, `genai`, `swiftide` maintainers) | nothing transactional; interoperate (genai is already the adapter) and be visibly adjacent | n/a | credibility, not collaboration |

**Don't:** cold-pitch enterprise platforms (Bedrock AgentCore, Vertex, Copilot Studio) or harness
vendors with "adopt our engine". At v0.1.1 those conversations cannot convert and cost time.

**What the isolation/agent-sandbox lane really tells us** (from `landscape.md` §3–4): the policy
space is crowded by *perimeter* products (nono, OpenShell, Cordum, emisar, Tandem) and sandboxes.
The only defensible message is the **location** of the boundary — inside the loop, in-process,
per run, typed host tools — and the only way to make it land is the reproducible demo.

## Success measures (honest)

- **30 days:** the demo + article published; both pre-promotion `needs.md` items shipped
  (context guard, session system prompt/session telemetry — the ones a reader hits immediately);
  first external issues/questions; crates.io pulls distinguishable from CI.
- **90 days:** 2–3 external evaluators actually embedding (issues, PRs, "used in" mentions);
  one listing (provider, sandbox or MCP); inbound contact from at least one harness or sandbox
  team. That is the signal to decide whether the containerised-agent service lane is worth a
  real product card — not stars.

## Proposed decisions (for the operator — not yet recorded)

1. **Lead noun:** "engine" in the README first line and crate description; drop "harness" as the
   self-description (it now means a coding-agent app).
2. **Target lane for v0.2:** the embeddable boundary-first engine + the container job recipe; not
   the desktop-embedder market, not the harness market, not operational/multimodal agents.
3. **Pre-promotion work set:** `needs.md` P0 items 1–5.
4. **MCP stance:** governed-tool server documented as an edge; approvals over MCP a separate
   decision; the first demo is the engine-in-container, not Pi-over-MCP.
