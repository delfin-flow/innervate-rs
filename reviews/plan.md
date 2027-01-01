# Plan — next focuses and the outreach gate

**Date:** 2026-12-31
**Status:** agreed direction (operator), not a roadmap or a decision record. Focus 1 (S18a → S18b)
is the build work; Focus 2 is a lessons-only read; the deep-research series follows; outreach
happens after the Focus 1 assets exist and Focus 2 is filed.

## Focus 1 — E2B lane (first contact target)

The highest-odds first contact, as a contribution rather than a pitch (cookbook/example PR).

1. **S18a then S18b — the embedding seam** (S18a: context window/policy, per-turn usage, system
   prompt rule, D38–D40; S18b, the prerequisite for everything here): a host-facing public API —
   host-registered typed `Tool`s, per-run `PolicySnapshot`, run entry, events, errors; curated
   public surface (internal layers not the published API); close the JigsawFlow high findings that
   block it. Acceptance: a domain-tool example host (not shell/filesystem), zero-key scripted
   provider, allowed call, denied call returned to the model as a typed result with the run
   continuing, budget stop, `replay` excerpt.
2. **Container recipe**: Dockerfile/OCI, non-root, workspace volume, policy file, audit log, one
   declared output, zero-key run; separate what the container enforces from what the engine
   enforces.
3. **Docs gate**: README reposition (drop "control plane", "what it is / what it is not",
   limitation list, soften "production use"), threat-model page, honest comparison page (Rig,
   Octos, vendor SDK, harness-in-sandbox, OPA/gateway).
4. **Then E2B**: send the cookbook/example — one sandbox, one Rust binary, two domain tools, one
   refused call, one returned artifact, the audit log. Ask whether it fits their integration
   format; technical feedback, not promotion.

## Focus 2 — oh-my-pi lessons (read-only; not a product to follow)

`oh-my-pi` (MIT, 42k★, fork of Pi; cloned at `/development3/oh-my-pi`, read-only, no code copied)
is a **TypeScript loop** (`packages/agent`, `packages/ai`, `packages/coding-agent`) with Rust native
accelerators behind a napi addon (`crates/natives` → `pi_natives.<platform>.node`: shell, vfs,
ast, edit, vcs, web, voice, predict). Read as a source of lessons only.
Time-box: one focused session; read the boundaries, not the whole tree.

Questions to answer:

1. Where the Rust/TS boundary is drawn — why accelerators there and the engine in TS; which parts
   are genuinely native (shell engine, vfs, ast, vcs, web, voice, predict), and what that says
   about what belongs in Rust. Any of it applicable to innervate?
2. Is there a reusable engine seam (library API / IPC / protocol, `packages/wire`), and who owns
   the model loop, session and tool dispatch?
3. Policy, approvals, budgets, audit, replay, usage/cache telemetry — present, and at which layer?
   What do they enforce, what is left to the host?
4. Context control — how the loop handles context growth/compaction (`snapcompact`), system-prompt
   hoisting, tool-set scoping; can it run reduced/headless with the same fidelity? (Feeds D38–D40.)
5. Overlap map against innervate (provider layer, durable conversations, tools, events/protocol,
   sessions, compaction, multimodal, cross-platform).
6. Lessons worth taking into innervate — design seams, dependency ownership (vendored crates,
   patches), wire protocol, packaging/Dockerfile, what they got right and wrong.
7. Verdict: what innervate learns; does anything here change S18b's public-API requirements?

Output: `reviews/<date>-pi-rust-core-review.md` (prior-art review, same family as the existing
four). Lessons only — not a new roadmap lane, no coding-assistant feature chasing.

## Deep-research series (run in series, after Focus 2)

Two browser deep-research prompts, same format as `researches/innervate-market-positioning-2026/`
(local, gitignored); the second reflects the first and the 2026-12-31 result.

- **R1 — who benefits from innervate.** Which projects, teams and segments actually have the
  problem innervate solves (host-owned typed capabilities, per-run policy, fail-closed approvals,
  audit/replay, budgets in a Rust host); concrete integration candidates and public signals; what
  those buyers purchase (build / integrate / review / harden) so the commercial layer can shape
  offers from evidence (DelfinFlow consumes this; the research does not book it).
- **R2 — positioning and placement, provider-neutral.** Given R1: where a provider-neutral Rust
  engine belongs and how it is found, and where not (provider-specific tool lists, skill/MCP
  marketplaces). May conclude "none" — a valid result.

## Outreach wave (after Focus 1 assets and Focus 2 lessons)

Only once the E2B focus assets exist and the oh-my-pi lessons are filed. Two lanes, kept apart:
**visibility** (contribution / review / listing — the target can say yes cheaply) and
**services** (a delfin-flow business conversation — the only lane that makes money).

**Rule: one target, one ask, one message.** Never split listing + collaboration into two cold
asks to the same inbox, never bundle two projects in one message, never cold-pitch enterprise or
provider "partnership" at this stage. A second touch to a target is a different ask only after
the first was answered or after traction exists.

| Target | Ask | Lane | Outcome |
|---|---|---|---|
| E2B (first) | cookbook/example PR — one sandbox, one Rust binary, two domain tools, one refused call, one returned artifact, the audit log | visibility | credibility + reach into "agent in a sandbox" searches |
| Sandbox/infra providers with public example pages | cookbook example | visibility | discovery (skip archived OSS repos — Daytona's OSS repo is archived) |
| Neutral venues (only if R2 finds any) | listing / example decided by R2 | visibility | discovery |
| pi.dev team | design-boundary enquiry (layer ownership, engine seam, policy/budgets/audit, what an external engine would have to provide), informed by the oh-my-pi lessons | visibility | information for S18b API + a possible technical conversation |
| Companies building agentic products (not API vendors), after the demo/article produce a signal | a delfin-flow services conversation: build / integrate / review the governed capability boundary around their agent — implementation, threat-model and policy design, hardening | **services** | the actual money conversation |

Where the money could plausibly come from, honestly: **services** around the engine (the
calling card is innervate, the sale is a delfin-flow engagement) and a **company funding a
specific capability/port** once a named need exists. There is no partnership revenue at this
stage — vendor BD conversations start when there are users or a distinct thing the vendor wants.
