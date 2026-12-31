# Review — independent market research against the repo market KB

**Date:** 2026-12-31
**Source:** external deep-research reply (`researches/innervate-market-positioning-2026/result.md`,
prompt in the same folder; the external tool was given the product and the public repo only — the
repo market KB was deliberately withheld, so the two opinions are independent).
**Method:** read the full reply; re-verified the load-bearing external facts against primary
sources on 2026-12-31; compared with `docs/market/` (landscape, needs, go-to-market). No code or
design change.
**Status:** analysis record — the outcome belongs in planning; nothing here is booked.

---

## Verdict

The second opinion agrees on the core slot (a small, host-owned-capability Rust engine, narrower
than "agent governance"), on the top core gap (context management), and on the do-not-build list.
It disagrees on three things that matter: the market is **narrower** than the first pass implied;
**Octos is the direct Rust competitor** and the first pass missed it; and the container critique
(claim 2) is **correct**, not off — the answer is the ownership split, not a dismissal.

It also adds concrete, cheap items the first pass did not have: a threat-model page, a domain-tool
example as the lead asset (not a filesystem/shell agent), a non-interactive approval interface,
OpenTelemetry GenAI conventions as the telemetry target, an output-manifest contract instead of an
artifact store, and E2B's cookbook as the first outreach instead of a provider listing.

Bottom line: the first pass's direction stands; the emphasis shifts from "governed engine in a
container" to "prove the library with a domain-tool demo first; MCP edge second; container recipe
third".

---

## Re-verification (primary sources, 2026-12-31)

| Claim in the reply | Checked | Result |
|---|---|---|
| Octos is a Rust "Embeddable Agent Runtime", 746★, Apache-2.0 | GitHub API + README | **Confirmed** (746★, Apache-2.0, pushed 2026-12-31). README: 9 crates; `octos-kernel` is a **policy-free** L1 loop (`Agent::run`, `Tools`, `Hook`, `Budget`); compaction + cross-platform sandbox + MCP client in `octos-harness`; the `next` branch is Octos 3.0 "a Rust coding agent with a terminal client and an HTTP/WebSocket server" |
| Daytona OSS repository archived | GitHub API | **Confirmed** (`archived: true`, 2026-12-30 last push; 71k★) |
| Portkey gateway 13.6k★, MIT | GitHub API | **Confirmed** (13,581★) |
| `llm-tool` v0.10.8, ~918 recent downloads | crates.io | Version confirmed; recent-90d reads ~1.15k (window differs — immaterial) |
| `agent-framework-core` v0.18.1, ~3.4k recent | crates.io | Confirmed (~3.5k recent-90d) |
| `rmcp` 74.4M all-time | crates.io | Confirmed (3.17.1) |
| MCP stable spec 2026-07-28 exists (stateless core, stdio + Streamable HTTP, MRTR) | spec blog post | **Confirmed** (page title); MRTR/approval details not re-read |
| E2B documents a Pi sandbox integration | HTTP check | Page exists (200); individual entries not verified |
| "main Cargo manifest reports 0.1.0" | remote `main` Cargo.toml + tags | **Stale/wrong now** — remote `main` reports 0.1.1; tags `v0.1.0` and `v0.1.1` both exist. Release-hygiene item is closed; no action |
| "README calls it a control plane; badge says in production use" | README | Confirmed (both present) |

---

## Where the two opinions agree

- **The slot is the host-owned capability boundary**, shipped as a small library subordinate to
  the host's domain layer — not governance in general, not a platform.
- **Rig is the first comparison** for a Rust developer; a coding harness in a sandbox is the
  strongest non-Rust path for coding tasks.
- **Context-window management is the #1 core gap**; per-turn/cache usage telemetry belongs in the
  audit record.
- **The container/isolated-ops use case is real but not novel**; the container/sandbox owns
  environment, network, credentials and lifecycle; the engine stays out of auth, tenancy, HTTP
  service and job lifecycle. A Dockerfile + recipe is a *demo*, not a job service.
- **MCP export is an edge, not the engine**; approval-gated calls fail closed without an
  interactive client, so Pi-over-MCP does not demonstrate the engine.
- **Do-not-add list matches**: framework features (planning/graphs/memory/RAG/workflows), TUI,
  multi-tenancy/auth, hosted platform, a roll-your-own policy language, rushed Windows/macOS.
- **Go-to-market basics**: no enterprise cold-pitch; technical demo and integration examples over
  announcements; E2B/Pi/MCP ecosystem as the realistic targets; measure named adopters, not stars.
- **30/90-day expectations**: a handful of runners and external issues in 30 days; one named
  downstream use is the real signal.

---

## Where they differ — and which reading to keep

| Topic | First pass (`docs/market/`) | Second opinion | Adjudication |
|---|---|---|---|
| **Octos** | Absent — not in the landscape table | Direct competitor: Rust, Apache-2.0, "Embeddable Agent Runtime", 746★, compaction, MCP | **Second right.** Add to landscape and the comparison page. Octos 2.x is the embeddable-runtime frame; its 3.0 pivot (coding agent + HTTP/WS server) makes it a hybrid, and its **policy-free kernel + hooks** is architecturally different from policy-in-the-pipeline — that contrast is the honest differentiator to state |
| **Market size** | "Credible niche, hundreds to low thousands" | Narrower: Rust teams with an existing app + typed tools + an in-process reason | **Second is more precise**; both point the same way — a library audience, not a platform audience |
| **Claim 2 (container list)** | Right list, wrong ownership map; most items engine-owned or one config line | **Correct** as a production-service list; add failure recovery and orphan cleanup | Both can hold: the list is right for *a job service*, and the ownership split is the answer for *what to do about it*. Do not tell the market the list is off — say the container/orchestrator owns it and the engine contributes the app-level layer. Keep the first pass's ownership table as the reply |
| **Claim 1 (first demo)** | Wrong direction as "the" demo | "Directionally good, tighten"; better = Demo A engine → Demo B MCP edge → Demo C container | Converge on the **A/B/C sequence**. Neither endorses Pi-over-MCP as the engine demo; the second adds that MCP is a legitimate distribution edge, not a distraction |
| **Readiness to promote** | Pre-promotion P0: context guard, quiet zero-key boot, container recipe, session system-prompt fix, per-turn telemetry | 30-day plan: version hygiene, README rewrite + threat model, domain-tool example, Pi/MCP example, container recipe, launch | Merge: **domain-tool example, threat-model page and comparison page are gate items**; the quiet-boot nit stays a small polish, not a gate. Both agree the demo assets precede promotion |
| **"In production use" badge, 0★ repo** | Not flagged | Credibility risk: maintainer claim, not adoption | **Second right.** Soften the wording until a named user exists — fits the repo's own verification culture |
| **Channels** | OpenRouter listing medium-low; sandbox providers medium; MCP medium; Pi low | **E2B cookbook PR = best first outreach**; provider/router partnership premature; MCP Registry is Preview; PulseMCP paused | **Second right on ordering**: E2B cookbook/example first, then a Pi stdio-MCP example and specific `rmcp` interoperability issues; OpenRouter listing demoted |
| **New needs the first pass missed** | — | Threat-model page; non-interactive approval interface (durable request/response, default-deny, expiry, reason); OTel GenAI conventions as the telemetry shape; output-manifest contract instead of an artifact store; engine / host-adapter / execution-substrate layering | **Second right** — add to `needs.md`, cost is small for the first three, all interface-shaped |
| **What the second missed** | OpenHuman (43k★, GPL-3.0, Rust library + desktop harness), the governance cluster (nono, Cordum, emisar, Tandem, hol-guard), npm weekly pulls sizing the embeddable layer (Claude Agent SDK 22M/wk), repo-density data | — | Merge both evidence sets; neither alone is complete |
| **"harness" as a label** | Now connotes a coding-agent app; drop from the lead | Reasonable technical term, but can imply a user-facing coding agent | Minor: descriptor in prose, never the lead noun; lead with the promise sentence |
| **Labels** | "control plane" crowded; "engine" preferred | "control plane" misleading (no auth/tenancy/remote/fleet); "agent engine" best shorthand if qualified | **Agree**: drop "control plane" from the README lead; use "embeddable Rust agent engine / loop" as descriptor |

---

## What this means for the next planning pass (proposed, not booked)

Grouped as they would batch into work:

**Docs / positioning**
1. README reposition: promise sentence lead, "what it is / what it is not", supported-OS and
   limitation list, drop "control plane", soften "in production use".
2. Threat-model page: what in-process policy protects, what Landlock protects, what the
   container/microVM still owns.
3. Comparison page: Rig, Octos, vendor SDKs, harness-in-sandbox, OPA/gateway — each with "where
   it is better", bold on the Octos contrast (policy-free kernel + hooks vs policy in the loop).

**Examples (the promotion gate)**
4. Domain-tool Rust host app, zero-key scripted provider: custom `Tool` impls
   (`lookup_invoice`-shaped, not shell/filesystem), per-run policy snapshot, allowed call, denied
   call returned as a typed result, budget stop, replay excerpt.
5. Pi → stdio MCP example, stated accurately (no approval bridge; allowed + refused call).
6. Container recipe: Dockerfile/OCI, non-root, workspace volume, policy file, audit log, one
   declared output, zero-key run; separates container-enforced from engine-enforced limits.

**Engine (from both needs rankings)**
7. Context-window guard + retention/prune seam — #1 core gap in both opinions.
8. Per-turn usage/cache telemetry in the session log, shaped toward OTel GenAI semantics.
9. Session system-prompt fix (bug-class, from the architecture review).
10. Non-interactive approval interface — durable request/response, default-deny, expiry, reason;
    MCP MRTR as a later adapter, not now.

**Outreach after the gate**
11. E2B cookbook/example PR; MCP Registry `server.json` once install is reliable; Pi example to
    one extension author; `rmcp` interoperability issues if any.

Gate for promotion: items 1–4 (+ 3) exist. Stop condition (from the second opinion, worth
keeping): after running the demo, nobody can say what they would use it for, or the only offered
comparison is "why not Rig/Octos?" with no answer.

---

## Nothing changed yet

No edits to `docs/proposal.md`, `docs/decisions.md`, `roadmap/ROADMAP.md`,
`docs/market/*` or the README were made by this review. Adopted positioning goes to `decisions`
first, then the docs it rewrites; accepted needs become roadmap cards.
