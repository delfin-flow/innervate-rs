# Plan — next focuses and the outreach gate

**Date:** 2026-12-31
**Status:** agreed direction (operator), not a roadmap or a decision record. The two focuses below
are the work; outreach happens after both are done.

## Focus 1 — E2B lane (first contact target)

The highest-odds first contact, as a contribution rather than a pitch (cookbook/example PR).

1. **S18 — the embedding seam** (the prerequisite for everything here): a host-facing public API —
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

## Focus 2 — oh-my-pi deep analysis against innervate

`oh-my-pi` (MIT, 42k★, fork of Pi: ~89 MB TypeScript / ~35 MB Rust) is the "pi.dev Rust version";
upstream `pi-mono` is TypeScript. Clone into the third-party area, read-only, no code copied.
Time-box: one focused session; read the boundaries, not the whole tree.

Questions to answer:

1. Where the Rust/TS boundary is drawn — engine crate or accelerator called from TS; public crate
   or internal?
2. Is there a reusable engine seam (library API / IPC / protocol), and who owns the model loop,
   session and tool dispatch?
3. Policy, approvals, budgets, audit, replay, usage/cache telemetry — present, and at which layer?
4. Overlap map against innervate (provider layer, durable conversations, tools, events/protocol,
   sessions, compaction, multimodal, cross-platform).
5. What innervate would actually have to provide to sit under such a surface (honest gap list).
6. Design seams worth learning; signs the engine lane is already closed internally.
7. Verdict: does it change the Pi conversation, and does it change any S18 public-API requirement?

Output: `reviews/<date>-pi-rust-core-review.md` (prior-art review, same family as the existing
four), cited in the Pi message. Not a new roadmap lane — no coding-assistant feature chasing.

## After both are done — outreach wave

Only once the E2B focus assets exist and the oh-my-pi analysis is filed. Two lanes, kept apart:
**visibility** (contribution / review / listing — the target can say yes cheaply) and
**services** (a delfin-flow business conversation — the only lane that makes money).

**Rule: one target, one ask, one message.** Never split listing + collaboration into two cold
asks to the same inbox, never bundle two projects in one message, never cold-pitch enterprise or
provider "partnership" at this stage. A second touch to a target is a different ask only after
the first was answered or after traction exists.

| Target | Ask | Lane | Outcome |
|---|---|---|---|
| E2B (first) | cookbook/example PR — one sandbox, one Rust binary, two domain tools, one refused call, one returned artifact, the audit log | visibility | credibility + reach into "agent in a sandbox" searches |
| Agensi — https://www.agensi.io/ | publish the Pi/stdio MCP example as a skill/listing first (curated `SKILL.md` marketplace, agents connect through Agensi's own MCP; check publisher rules when the example exists; paid skill tier exists) | visibility | reach; small paid-listing option |
| OpenRouter | one listing/example request (frameworks/SDKs page or docs); check whether an affiliate/referral or partner program exists — that is the money-shaped version of the same ask; verify, do not assume | visibility | passive discovery only; no second BD message (it is a client dependency, not a partner) |
| Other providers with docs/frameworks pages | listing / example, once | visibility | discovery |
| Sandbox/infra providers with public example pages | cookbook example | visibility | discovery (skip archived OSS repos — Daytona's OSS repo is archived) |
| Rust + MCP ecosystem (registries, lists, `rmcp` interoperability issues if real) | listing / specific issue | visibility | discovery |
| pi.dev team | design-boundary enquiry (layer ownership, engine seam, policy/budgets/audit, what an external engine would have to provide), informed by the oh-my-pi analysis; the MCP example goes to an extension author, not core maintainers | visibility | information for S18 API + a possible technical conversation |
| Companies building agentic products (not API vendors), after the demo/article produce a signal | a delfin-flow services conversation: build / integrate / review the governed capability boundary around their agent — implementation, threat-model and policy design, hardening | **services** | the actual money conversation |

Where the money could plausibly come from, honestly: **services** around the engine (the
calling card is innervate, the sale is a delfin-flow engagement), a **company funding a specific
capability/port** once a named need exists, and **small paid marketplace listings** (Agensi).
There is no partnership revenue at this stage — vendor BD conversations start when there are
users or a distinct thing the vendor wants.
