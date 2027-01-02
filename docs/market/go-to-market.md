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

Updated 2027-01-02 from the placement & discovery research (`researches/` local, verdict distilled there).

1. **Repo surface first** (already published: crates.io 0.1.1 on 2026-12-31, releases x86_64 +
   aarch64). Fix the entry: promise-first lead (*"Embed an LLM tool-call loop in an existing Rust
   application, using typed capabilities and policy the host owns."*), keep "Rust library" + "LLM
   tool calling" immediately, drop "control plane"/"harness" from README and the Cargo
   description, remove or qualify the "In production use" badge, fix keywords (`mcp` is an edge,
   not identity) and GitHub topics (no provider brands, no `sandboxing`/`guardrails`), and make
   the embedding example the first runnable path. Add a crate-level docs.rs "start here" guide +
   doctests — the published crate excludes `docs/`. Nothing else matters until this page converts.
2. **The article** (personal site, then HN / r/rust / r/LocalLLaMA / X / LinkedIn). Title options:
   - "The LLM proposes, deterministic code disposes: a Rust engine where the host owns the boundary"
   - "What your agent is allowed to do should be a per-run policy, not a prompt" 
   - "I built an agent engine that refuses, caps and replays — and shows it without an API key"
   Outline: the problem (who decides what the agent may do — prompt vs code vs perimeter) →
   the boundary in the loop (one pipeline) → the four demonstrable guarantees → what is *not*
   there (no framework, no TUI, no cloud) → honest comparison → the container recipe → what is
   next (context guard, approvals over MCP). Lead with the recording; end with the repo, not a CTA.
3. **Neutral venues only** (operator decisions). *Provider-neutral* means no provider tool
   lists (OpenRouter/vendor SDK pages); *not an MCP product* means no MCP registries or skill
   marketplaces (Agensi). What remains:
   - **Awesome Agent Reliability** — the only plausible niche list; tiny (1★). Ask the maintainer
     which Rust section fits before one PR; one entry, one-line rationale, embedding-example link.
   - **`rust-unofficial/awesome-rust`** — ineligible until >50★ or >2,000 downloads (its stated
     gate); revisit at that milestone, do not ask for an exception.
   - **r/rust** — wait: self-promotion restricted, no code dumps (substantial human-written
     article required, ~4-month sustained-work condition → ~Apr 2027 earliest); recheck live
     rules. **TWiR** sources Projects/Tooling via r/rust only (Projects CFP removed 2 Dec 2026) —
     no direct submission.
   - **Show HN** — once, after the keyless demo is frictionless; the maintainer must write the
     submission (HN bans generated text).
   - **`llms.txt`** — 15-minute hygiene, not a channel (Ahrefs Jun 2026: 97% of 137,210 measured
     files got zero requests, 96% of fetches were bots); no paid "AI SEO".
   - **Later**: E2B and sandbox providers only once an honest working Rust integration exists
     (E2B's Cookbook is organised around Python/TypeScript SDKs — not a first contact).
   - **Traps**: paid directory farms/"alternatives" pages, generic AI app catalogs, Product Hunt /
     launch circuits, cold provider or sandbox partnership asks, automated/mass submissions,
     star-farming, premature benchmarks.
4. **Outreach** (below): only after the assets exist and the venue gates hold — one target, one
   ask, one message.

## Outreach — who could plausibly want this, and what to ask

| Target | What to ask | Odds | Why |
|---|---|---|---|
| **E2B / sandbox providers** (E2B, Daytona, Wasmer, SPACE, OpenSandbox) — **later** | an "example/integration" recipe only once an honest working Rust integration exists | low–medium | E2B's Cookbook is Python/TypeScript-SDK organised; run in a sandbox only after the embedding example and container recipe exist |
| **Awesome Agent Reliability** (neutral venue, conditional) | ask which Rust section fits; one PR with the embedding-example link | low | tiny list (1★) — a backlink, not a growth channel; one entry per PR |
| **rmcp / Rust agent ecosystem** | specific interoperability issues only when real; no listing ask | n/a | credibility, not collaboration; MCP is an edge, not the shelf |
| **Pi (pi-mono)** and its Rust fork (oh-my-pi) | a technical conversation: innervate as the loop/governance underneath a TUI consumer (events, sessions, approvals, budgets, audit); Pi keeps TUI/skills/prompt layer | low | the user's "Rust-ification" idea; but Pi is a TS monorepo with its own runtime packages and oh-my-pi already moved a Rust core — treat as feedback and a possible front-end example, not a bet |
| **Rust agent ecosystem** (`rig`, `genai`, `swiftide` maintainers) | nothing transactional; interoperate (genai is already the adapter) and be visibly adjacent | n/a | credibility, not collaboration |

**Dropped (operator decisions, 2026-12-31/2027-01-02):** provider-specific tool lists (OpenRouter,
vendor pages) — innervate is provider-neutral; MCP registries and skill marketplaces (Agensi) —
MCP is an edge, not the position. **Don't:** cold-pitch enterprise platforms (Bedrock AgentCore,
Vertex, Copilot Studio), providers or sandbox vendors; at v0.1.1 those conversations cannot
convert and cost time.

**What the isolation/agent-sandbox lane really tells us** (from `landscape.md` §3–4): the policy
space is crowded by *perimeter* products (nono, OpenShell, Cordum, emisar, Tandem) and sandboxes.
The only defensible message is the **location** of the boundary — inside the loop, in-process,
per run, typed host tools — and the only way to make it land is the reproducible demo.

## Success measures (honest)

- **30 days:** the embedding example + README/docs gate published; 0–1 named external evaluator,
  0–1 dependent, 0–3 substantive issues/questions (zero is plausible — low-confidence
  planning envelope); crates.io pulls distinguishable from CI.
- **90 days:** 0–3 named evaluators/dependents, 1–5 substantive discussions; one real embedded use
  is a meaningful positive signal; one category-correct index entry at most. Stars/downloads are
  not adoption. Failure signal: after the example, docs and 2–3 fitted exposures nobody can name
  a use case or the only first comparison is "use Rig / call the provider SDK".

## Decisions taken / proposed (2027-01-02)

- **Taken (operator):** provider-neutral → no provider-specific lists; not an MCP product → no
  MCP registries or skill marketplaces (Agensi); one target, one ask, one message; visibility and
  services lanes kept apart.
- **Taken from the placement research:** E2B is no longer the first contact — the embedding example and the docs gate
  (README/Cargo/topics/docs.rs/threat model/comparison page) come first; venue gates as in the
  channels section above.
- **Standing:** lead with the promise sentence (keep "Rust library" + "LLM tool calling" near it,
  never the category noun alone); drop "harness"/"control plane" from README and Cargo
  description; remove/qualify the production badge; target lane v0.2 = embeddable boundary-first
  engine + container job recipe; pre-promotion set = `needs.md` P0 items 1–5; MCP governed-tool
  server documented as an edge, approvals over MCP a separate decision.
