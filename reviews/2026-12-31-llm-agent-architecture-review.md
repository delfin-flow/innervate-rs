# Review — innervate against general LLM agent architecture practice

**Date:** 2026-12-31
**Scope:** prompt caching, conversation ledger shape, context growth, and multi-agent/delegation
practice. Reviewed against a general architecture handoff note (conversation state and repeated
input, prompt caching, context management, coding-assistant orchestration, parent/subagent
ledgers, audit checklist).
**Method:** code reading of `src/` (run loop, provider adapter, expert tool, session log, pricing)
and `docs/` (proposal, decisions, reference). No runtime measurement.

---

## Verdict

Engine-side discipline is strong — better than most harnesses on cache *accounting* and on
delegation safety. Two real gaps: **no context-growth management** (nothing fails *before* the
provider rejects an over-window request), and **per-turn cache telemetry is not persisted** in the
audit log. One concrete cache-prefix hazard in `--session` continuation (system messages accumulate
into the transcript).

Framing: innervate is the loop/control plane, not the host. Several practice items (system prompt
authoring, retrieval, prefix ordering, compaction policy) are host-owned by design. The review
separates engine-owned from host-owned.

---

## What aligns

### Ledger & request shape

- Client-held, stateless requests: the full `messages` vector is cloned per turn
  (`run_loop.rs:328`) and resent — the documented pattern; D30 explicitly rejects provider-side
  state handles as the continuity mechanism.
- Engine-owned session transcript (`ConversationStore`, atomic whole-transcript write, committed
  only on clean finish) is the right place for ledger state.
- Nothing dynamic is injected per turn (no timestamps, no turn counters, no dynamic metadata), so
  the neutral request grows append-only.

### Prompt caching — largely aligned

- Cache-friendly layout by construction: tool catalogue is a `BTreeMap` snapshot per run
  (`domain/tool.rs:88`, stable name order, cloned unchanged each turn), the system prompt is
  hoisted to the front by the adapter (`provider_genai.rs:290–335`), and history is append-only.
  Stable-prefix / dynamic-suffix falls out naturally.
- Cache telemetry exists and is honest: `Usage.cache_read_tokens` / `cache_write_tokens:
  Option<u64>` mapped from genai prompt details (`provider_genai.rs:510–519`), never zero-filled
  for missing data.
- Cost is estimated separately from provider usage, with distinct cache-read/write rates
  (`domain/pricing.rs:15–16`, `:59–60`).
- Fail-closed on unpriceable cache: a non-zero host cache rate with an absent provider counter
  makes the cap unenforceable → run stops as `budget_exceeded` (`run_loop.rs:1292–1294`). Stronger
  than the checkpoint requires.
- No hard-coded TTL — correctly defers to the provider.

### Delegation — matches the recommended shape, with a bounded scope

- D10/R31 experts: one `ModelRequest`, empty `ToolCatalog`, depth 1 *by construction* (no expert
  capability in the request), stateless, capped answer (`tools/expert.rs:241–330`).
- Parent ledger receives only a bounded text result; expert transcript and hidden reasoning never
  enter it — the "summary/structured result, not full transcript" strategy.
- Expert usage returns via the reserved `$meta` envelope, lifted out of model-visible output
  (`run_loop.rs:1103–1125`) and rolled into the parent's spend totals, so delegated cost is neither
  hidden nor inflating the parent's context.
- Failure modes handled deliberately: per-profile timeout, parent cancellation token propagated
  into the provider await, non-idempotent (`idempotent: false`), no retry, typed failure, no silent
  partial answer.
- Parallel experts = independent calls in the parent's batch, gated by `max_outstanding_calls` and
  the `read_only` declaration.

### Traceability

- Append-only per-run session log with policy snapshot, provider selection, tool calls/results
  (transformed), approval outcomes, spend-limit state, outcome; deterministic replay.

---

## Gaps, by severity

### 1. Context growth is completely unmanaged — HIGH

No compaction, pruning, summarisation, relevance selection, or context-window guard. Explicitly out
of scope in D30 §4 (`decisions.md:225`). Consequences:

- `--session` grows unbounded; a long coding-assistant session eventually exceeds the model's
  context window and fails **provider-side** (`internal`, exit 1) instead of failing cleanly or
  trimming.
- The only controls are spend caps (`max_total_tokens`/`max_cost_micros`) and `max_bytes_in` — and
  they *terminate* the run rather than shrink it. `bytes_in` counts the full resent history every
  turn (`run_loop.rs:341`), so a long session hits the cap quickly rather than gracefully.
- Tool outputs are bounded per call by `ResourceLimits.max_output_bytes` / `response_cap` and the
  transform pipeline, but there is no token-aware bound on accumulated tool results in history.

The `ConversationStore` contract (`load → Vec<Message>`, `save(&[Message])`) is a workable seam: a
host store *can* compact on save, and the loop will persist what it loads. But it is undocumented
as such, and the loop's save-the-whole-list behaviour means the host owns the entire policy.

**Recommendation:** add a minimal, deterministic context-management contract — e.g. a
`ContextPolicy` / `ContextManager` invoked before each `ModelRequest` (prune oldest tool results
first, keeping decisions and the current task; a token estimate using a declared
`max_context_tokens` per model). Pruned-tool-results-first is cheap because tool results are
already canonicalised. At minimum: fail with a typed error *before* dispatch when the estimated
request exceeds the window, and document the host-side compaction recipe.

### 2. Per-turn cache-hit telemetry is not persisted — MEDIUM

`Usage` is only recorded cumulatively in `Outcome` (and on `SpendLimit`). Per-turn `UsageUpdated`
events go to the live stream, not the session log. So a run's cache-hit ratio cannot be audited
from the replayable log — only reconstructed from live events.

**Recommendation:** add a `SessionEntryKind::TurnUsage { turn, provider, model, usage }` (or record
per-turn usage alongside the `Assistant` entry). Cheap; makes cache-hit ratio and fallback cost
reconstructable.

### 3. `--session` + host-supplied system message duplicates the system prompt — MEDIUM (cache + correctness)

In a continued session, `messages = history; messages.extend(request.messages)`
(`run_loop.rs:227–228`) and the extended list is saved back (`:633`). If a host includes a
`Message::system(...)` in each run's request, that system message is appended to the stored
transcript and saved — so run *N* has *N* system messages, which the adapter joins with `"\n\n"`
into the provider system field (`provider_genai.rs:333–334`). Besides bloating the transcript, any
change in the system text invalidates the whole prefix cache.

Mitigation now: document that a continued session's request must not resend a system message, or
strip/deduplicate System messages on session save. Fix: strip System messages from the saved
transcript, or define the system prompt as a per-run request field (not part of the stored
transcript) and let the adapter place it at the front.

### 4. "Worker" subagents are not achievable inside the engine — by design, but state the boundary

The repository-analysis-worker pattern (a subagent with its own scoped tool access returning a
structured result) does **not** exist in innervate and D10 forecloses it for experts. A
tool-bearing worker must be a *separate run/session* with its own catalogue and policy snapshot,
orchestrated by the host, whose result the host feeds into the parent as material. That is a
legitimate design (shared-state / structured-result pattern), but:

- there is no parent/child trace linkage: the parent's tool result has no child run id unless the
  host puts one in `$meta`;
- the host owns all orchestration, timeout, retry and context-selection policy for workers.

**Recommendation:** document the "worker = second run, result = tool input" recipe in `docs/` and
define a `$meta` convention (e.g. `child_run_id`, `child_session_id`, usage) so a trace can
reconstruct the parent/child tree.

### 5. Expert results are unstructured text — LOW

`answer` is capped text, not a declared schema. Text is fine for a reasoning-only query; if experts
are meant to feed host parsing, an optional per-profile output schema would be worth a card. Do not
add it speculatively.

---

## Scorecard

| Area | State |
|---|---|
| Ledger owner / full-vs-trimmed resend | aligned — client-held, full resend, documented (D30) |
| System/tool prefix stability | aligned by construction (BTreeMap catalogue, hoisted system); **host system message accumulates in a continued session** (gap 3) |
| Cache tokens captured & priced separately | aligned — recorded, priced, fail-closed when unpriceable |
| Cache-hit telemetry in audit trail | partial — cumulative only (gap 2) |
| Context compaction / pruning / window guard | **absent** (gap 1) |
| Large tool output bounded | per-call caps + transform pipeline; no token-aware retention |
| Delegation representation & depth | aligned — typed tool call, depth 1 structural |
| Worker context selection | only via `material` (parent-supplied); no retrieval worker by design (gap 4) |
| Worker result into parent | aligned — capped text, meta stripped, usage folded |
| Worker failure / timeout / cancellation | aligned — typed, deadline, token propagated, no retry |
| Per-run budgets (tokens, cost, bytes, turns) | strong |
| Trace reconstruction of parent/child | partial — flat (tool call + meta); no child run linkage |

---

## Bottom line

The caching fundamentals are sound and the accounting is better than the checklist asks for. The
multi-agent story is a deliberate, defensible subset (stateless reasoning experts, no worker tree)
rather than "optimal multi-agent workflow" — coding-assistant-style workers are host-side
orchestration by design and need a documented recipe plus child-run trace linkage. The one thing
that will actually bite in production is gap 1: nothing in the engine bounds or compacts the
context, and an over-window session fails at the provider instead of at the loop.

Suggested order for planning: **context management first, per-turn usage logging second, the
session-system-message dedupe third** — all three are small, local changes.
