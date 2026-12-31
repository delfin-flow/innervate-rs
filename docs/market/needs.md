# Market needs → project additions

What the market signals it requires, ranked against the current engine, with a verdict per item.
Signals are from `landscape.md` (2026-12-31); code state is from the repo and the two 2026-12-31
reviews (`reviews/`). Verdicts are proposals for the operator — nothing here is decided.

| # | Item | Verdict | Cost |
|---|---|---|---|
| 1 | Context-window guard + prune/compaction seam | **add** (pre-promotion) | medium |
| 2 | Zero-key first run speaks less | **add** (pre-promotion, small) | small |
| 3 | Reference container recipe (example, not engine) | **add** (pre-promotion) | small |
| 4 | Session system-prompt handling | **add** (pre-promotion, fix-class) | small |
| 5 | Per-turn usage/cache telemetry in the session log | **add** (pre-promotion) | small |
| 6 | Embedding example: custom `Tool` + policy + `RunService` | **add** (docs + example) | small |
| 7 | Honest comparison page + "when not to use" | **add** (docs) | small |
| 8 | HTTP/JSON bridge as an example host | **doc/example** now, core later if pulled | medium |
| 9 | MCP edge: govern-tools story + approvals over MCP | **docs + one decision**; no engine features | small |
| 10 | Multimodal content blocks + artifact store | **defer** unless the operational-agent bet is chosen | large |
| 11 | Windows/macOS port | **defer** — container/server lane is Linux | large |
| 12 | External policy engines (Cedar/OPA/CEL) behind the `Policy` seam | **docs only** | tiny |

## P0 — before promoting (a technical reader asks these on day one)

### 1. Context-window guard and a prune seam

- **Signal:** context cost is the loudest recurring pain in the market — OpenHuman's headline is
  "2.6× fewer tokens"; a plugin that only keeps tool output out of the context window has 45,439★;
  every harness advertises compaction. A code-audit review here rates the absence **HIGH**:
  `--session` grows unbounded and an over-window request fails **provider-side** as `internal`
  (exit 1) — a bad first failure for an "engine."
- **Now:** no compaction, pruning, summarisation or window guard (explicitly out of scope in
  D30 §4); only terminating caps.
- **Proposal:** a typed `context_window_exceeded` failure *before* dispatch, driven by a declared
  per-model window; a deterministic `ContextPolicy` hook invoked before each `ModelRequest`
  (cheapest policy: prune oldest tool results first — they are already canonicalised); document
  the host-side recipe on the existing `ConversationStore` seam.
- **Why now:** it is the one "will bite in production" gap the code review found, and it is
  visible in the first long demo.

### 2. Zero-key first run speaks less

- **Signal:** the market is 44k agent repos; a first run is judged in seconds. Methodology rule
  "entry before machinery" (first win in one step, machinery one step later).
- **Observed:** `innervate -p "hello"` with no config and no key already works (demo provider,
  exit 0) — but prints 14 `info boot …` lines to stderr before `demo` on stdout.
- **Proposal:** quiet default for the one-shot surface (or `--quiet`/`-q`), keeping full boot
  reporting for `start`/`status`. Do not change the logs-on-stderr contract (R1).

### 3. Reference container recipe

- **Signal:** the first market question is "how do I run this in a sandbox?" — the external
  ChatGPT answer and the repo review both land on the missing image/recipe. The sandbox lane
  (Daytona, E2B, SPACE, Wasmer, OpenSandbox) wants agent-agnostic examples.
- **Proposal:** `examples/container/` (or `docs/recipe/`): Dockerfile with a pinned base + the
  release binary, an entrypoint that takes a job, a per-job workspace volume, a policy profile
  file with `allowed_roots` = the workspace, `INNERVATE_PROVIDER_KEY` from env (never baked),
  a `status`-based healthcheck, a `--features demo` zero-key run for the article. Document:
  one container = one job (fits the daemon-wide Landlock domain), `--network none`/egress proxy
  as the **network boundary** (the engine does not sandbox egress), cgroup caps for the daemon.
- **Why:** it is the demo asset, the article's centre and the answer to "it's just a dockerfile"
  vs "it's a job service" — and it stays an example, not engine code.

### 4. Session system-prompt handling

- **Signal:** the documented way a host supplies a system prompt today is a `Message::system` in
  `RunRequest.messages`; on a continued session that message is appended and saved, so run *N*
  carries *N* system messages — bloat plus a whole-prefix cache invalidation (review gap 3).
- **Proposal:** strip/deduplicate `System` messages on session save, or make the system prompt a
  per-run request field the adapter places at the front.
- **Why:** any embedder using `--session` hits it; it is a correctness bug wearing a marketing hat.

### 5. Per-turn usage and cache telemetry in the session log

- **Signal:** cost/token observability is what neighbouring products sell ("see every coding
  agent and what it costs", 11.8k★). An audit trail that cannot reconstruct cache-hit ratio or
  fallback cost cannot answer that.
- **Now:** `Usage` is recorded cumulatively on the outcome and on spend-limit entries; per-turn
  events go only to the live stream (review gap 2).
- **Proposal:** a `TurnUsage` session entry (or per-turn usage alongside the assistant entry).

## P1 — the next conversation (after the first publish)

### 6. Embedding example

The primary surface is the library, but the README leads with the CLI and there is no runnable
example registering a **custom `Tool`**, a `PolicySnapshot` and `RunService`. That is the first
thing a Rust embedder asks for. Example + test, no engine change.

### 7. Comparison page

The market's due diligence question is always "why not X". An honest table
(innervate vs `rig`, OpenRouter Agent SDK, Claude Agent SDK, LangChain/LangGraph, OpenHuman,
"run a coding harness in a sandbox", perimeter gateways) with a **when not to use innervate**
row builds more trust than any claim. Materials exist in `landscape.md`.

### 8. HTTP/JSON bridge — example host, not engine

The first question about any daemon is remote access; ACP ships an HTTP transport crate; the
isolation story wants a job endpoint. The review recommends keeping the engine transport-free:
publish a small example host embedding `RunService` behind HTTP/WS (stream `RunEvent`s, answer
approvals), and leave `Transport` as the seam. Add an HTTP transport to the engine only if pull
appears.

### 9. MCP edge — the govern-tools story, and approvals

`innervate mcp serve` exists and is a genuine channel: register **host** typed domain tools and
hand them, policy-gated and audited, to any MCP host. That is the sane version of the ChatGPT
MCP suggestion. Two gaps to close by decision, not by engine work: (a) write down that `mcp serve`
is a governed-tool server (no run loop, no daemon, approval-gated calls fail closed); (b) decide
whether approvals can be answered over MCP (host elicitation) or stay profile-pre-authorised —
until then, the demo must not include approval-gated tools or it fails closed on camera.

## P2 — only if the market pulls

### 10. Multimodal content blocks + artifact store

Needed for screen/browser/audio agents (review gaps 1 and 8: `MessageContent` is text/tool only,
no media store, no first-class artifact object). It is the entry ticket to "operational agents"
— but that lane is dominated by "sandbox an existing harness" (and by sandbox vendors), it is a
large change across domain, adapter, pricing and budgets, and it is not the v0.2 promise. Defer
unless the operational-agent direction is deliberately chosen.

### 11. Windows / macOS

Linux-only is an adoption ceiling for desktop-app embedders (OpenHuman ships dmg/msi/deb) and
for developer laptops; it is a **non-issue** — even an advantage — for the container/server lane
this KB recommends targeting. Do not port speculatively; state "Linux/Unix v1" plainly.

### 12. External policy engines

A Rust policy-runtime family (Cedar/CEL/OPA) has real adoption. Innervate's policy snapshot is
deliberately simple. Answer with documentation: policy is a contract — bring your own engine
behind the `Policy` seam. Do not grow a policy language.

## Do not add

Planning graphs, RAG/memory store, workflow engine, skills/prompt-template system, TUI/GUI,
multi-tenancy/auth, hosted cloud. All are crowded, all contradict the v1 scope test (R-v1
promise), and each would turn the engine into a framework competitor (`rig`, LangGraph) or a
control-plane competitor (claude-code-router, mission-control) — the two fights the evidence
says not to pick.
