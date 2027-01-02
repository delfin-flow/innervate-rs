# Review — pi.dev core check: the minimal harness behind the oh-my-pi fork

**Date:** 2027-01-02
**Scope:** read-only check of installed pi.dev release 1.10.0 at `/home/dominik/.pi/agent/install/releases/1.10.0/node_modules/@earendil-works/` (eight packages: `pi-agent-core`, `pi-ai`, `pi-coding-agent`, `pi-tui`, plus the newer `pi-codemode`, `pi-mcp`, `pi-schema`, `pi-telemetry`), read against `reviews/2027-01-01-oh-my-pi-lessons-review.md`, `roadmap/ROADMAP.md` (S18b, S19–S24) and D37/D41. No code copied, nothing else edited.
**Method:** static reading of manifests, READMEs, `pi-coding-agent/docs/`, exported `index.d.ts` declarations and targeted dist checks. Not read: provider adapter bodies, TUI/codemode internals, every example extension. **Verified** = seen in the installed release; **inferred** = comparison conclusion not directly read in the fork.

---

## Verdict

pi.dev core does not change any card or disposition. The minimal core is real and clearly
separated: `pi-agent-core` holds a small explicit loop (~674 lines compiled) with a host-hook config,
`pi-ai` owns the provider seam, tools/validation and the fitted output cap, and `pi-coding-agent`
owns the CLI/SDK/RPC/session/extension host surface. It confirms two things the oh-my-pi review
found at the edge — the fitted output cap exists upstream as `clampMaxTokensToContext` in `pi-ai`,
and steering/follow-up hooks exist in the loop — and shows that pause gate, ACP, superseded
pruning, replay policy, speculative execution and the `ask` tool are not in upstream 1.10.0 (they
are fork additions, inferred from the review citing oh-my-pi paths). One small wording nuance for
S22: upstream RPC separates command acceptance from run completion (`agent_settled`), and one for
S24: newer MCP frames input as `input_required` + resend with `requestState`, not accept/decline/
cancel. Neither resizes a card. The oh-my-pi disposition table stands as-is.

---

## 1. Package surface

| Package | What it is | Where the seam lives |
|---|---|---|
| `pi-agent-core` | General agent loop, transport abstraction, state, events, tool-call runner | **Loop.** `agent-loop.js` / `agentLoop`, `runAgentLoop`, `runAgentLoopContinue`, `runToolCall`; `AgentLoopConfig` hooks: `convertToLlm`, `transformContext`, `getSteeringMessages`, `getFollowUpMessages`, `finishTurn`, `prepareRequest`, `prepareNextTurn`, `toolExecution`, `beforeToolCall`/`afterToolCall`. Depends on `pi-ai` + `pi-schema` |
| `pi-ai` | Unified LLM API: providers, model catalog, auth, streaming/complete, classifiers/images, tool validation, telemetry | **Provider seam.** `Models.streamSimple`/`completeSimple` over per-dialect `providers/*` and `api/*`; `Tool`/`Context`/`Message` types; `validateToolArguments`; `clampMaxTokensToContext` in `api/simple-options.js` |
| `pi-coding-agent` | The `pi` CLI: built-in tools (read/bash/edit/write/grep/find/ls/powershell), sessions, compaction, skills, extensions, packages, MCP, project trust | **Host surface.** SDK `createAgentSession`/`AgentSessionRuntime`; modes interactive / print / JSON / RPC; RPC NDJSON commands + events + extension-UI request/response; extensions are TS modules with `registerTool` and lifecycle hooks |
| `pi-tui` | Minimal terminal UI framework (differential render, components, images) | Product UI only; outside the engine boundary (D37) |
| `pi-codemode` | QuickJS-WASM sandboxed JavaScript; the only capability is calling injected tools; nested calls never enter LLM context | Standalone tool/capability package |
| `pi-mcp` | Standalone MCP client (stdio, Streamable HTTP, pipe, in-memory test transport); MCP `2026-07-28` stateless revision, handlers, `input_required`/extension resend | Edge capability package (D28/D37) |
| `pi-schema` | JSON Schema builders + validation compiled to closures without eval (drafts 2020-12 and 7) | Tool-argument validation dependency of `pi-ai`/`pi-agent-core` |
| `pi-telemetry` | Vendor-neutral `TelemetryContext`/`TelemetrySpan` contract, metrics, propagation, no-op/in-memory adapters, schemas and conformance | Diagnostics dependency; no exporter/global ambient state |

The **tool seam** spans `pi-ai` (`Tool`), `pi-agent-core` (`AgentTool`: `execute` with `AbortSignal`/`onUpdate`, `outputSchema`, `replay`, `executionMode`, `prepareArguments`), and `pi-coding-agent` extensions (`pi.registerTool`, custom tools). Built-in tools live in the coding-agent, not the loop.

---

## 2. Minimal versus fork

**What the operator values is actually in pi.** pi brands itself a minimal, extensible harness (`pi-coding-agent/README.md`) and enforces the split by package: the loop is a small hook surface, policy/budgets/compaction/sessions live in the host layer, and the provider layer is a dialect adapter. Context control is concrete: `transformContext` in the loop; compaction in the coding-agent (reserve 16 384 / keep-recent 20 000, LLM summaries, overflow/length `context_edit` recovery, branch summarization); tool exposure modes `direct | deferred | codemode | hidden` with `tool_search`; fitted `max_tokens` in `pi-ai`; skills loaded on demand (description in prompt, full `SKILL.md` only when read).

**Correction to the handoff premise.** Skills are upstream pi, not an oh-my-pi add-on: `pi-coding-agent/docs/skills.md`, SDK example `04-skills.ts`, and the extension resource loader all implement the Agent Skills spec. Sub-agents and plan mode are *skipped* by pi core (`README.md`: "skips features like sub-agents and plan mode") and shipped as example extensions (`examples/extensions/subagent`, `plan-mode`). No LSP/DAP surface appears in the installed pi docs or packages; if oh-my-pi has it, it is a fork addition (inferred).

**What upstream 1.10.0 does not contain (checked docs/dist; fork additions inferred):** pause gate and `interruptMode`/`interruptible`; ACP, `ask`/yield-to-ask, `request_permission`/elicitation; `output-budget.ts`/`fitOutputTokensToContextWindow` (replaced by `clampMaxTokensToContext`); `pruning.ts` superseded-tool-result pruning; `replay-policy.ts`; speculative execution; provider live steering; native BPE tokenizer. Upstream **does** have steering/follow-up (`getSteeringMessages`/`getFollowUpMessages`, injected after a tool batch / when otherwise idle) and no pause gate.

**Approvals/host input upstream.** pi core has no built-in per-call approval (`security.md`); a permission gate is an extension `tool_call` handler using `ctx.ui.confirm`. Over RPC, extension UI dialogs are an `id` + `method` request/response subprotocol with optional `timeout` that auto-resolves with a default (`undefined`/`false`). That corroborates H1/D41's shape (host request with method/kind and async answer) while showing why D41's call-keyed, expiry-bearing, default-deny, audited API envelope is still needed — pi's dialogs are UI-bound and carry no durable audit path.

---

## 3. Newer packages

- **`pi-mcp`** — independent of the other pi packages, supports MCP `2026-07-28` (stateless, no `initialize`, `server/discover`) and older revisions; on the stateless revision, results of type `input_required` are answered by a registered request handler and the request is re-sent with `requestState`; extensions use the same resend pattern. The coding-agent answers roots requests but fails tool calls asking for elicitation/sampling. **Relevance:** S24's engine envelope and default-deny semantics stand, but MCP's modern phrasing is a handler + retry-with-state flow; that belongs in the MCP edge adapter (D28/D37), not in the engine request/answer primitive. It also confirms D37: MCP is a capability edge package, not loop core.
- **`pi-codemode`** — sandboxed model-written JS where only script output/return reaches the model, with JSON `store`/`load` persisted as session entries, worker/memory/deadline limits. Good context-shrinking idea, but model-written code execution is a host tool/capability (D37), not an S18b/S22/S24 engine feature; note only, no card.
- **`pi-schema`** — no-eval JSON Schema validation used for tool arguments. innervate's S18b host-registered tools are typed Rust contracts validated before dispatch; dynamic-schema no-eval validation is an implementation detail, not an engine card. No change.
- **`pi-telemetry`** — vendor-neutral explicit-context spans/metrics/propagation, no exporter or global ambient state. `pi-ai`'s schema uses `pi.ai.*` and `usage.input/output/cache_read/cache_write`, not OTel `gen_ai.*` names. D39's OTel GenAI-shaped `TurnUsage` is already settled and is an innervate-owned event, not a live telemetry backend; no change. The explicit-context, no-global-state stance is aligned with R7/D37.

---

## 4. Disposition check

| Card / decision | pi 1.10.0 evidence | Effect |
|---|---|---|
| **S18b** (D41 envelope) | RPC extension-UI request/response (`id`, `method`, optional `timeout`) and extension `tool_call` permission gates; no built-in durable approval | **No change** — confirms the kinded host-request/answer shape; D41's expiry/default-deny/audit stays |
| **S19** fitted output cap | `pi-ai` `clampMaxTokensToContext` clamps per-request `maxTokens` to window − estimated input − safety (4096 tokens / 15% margin, min 1) | **No change** — confirms S19 and its placement in the provider seam; S19's min-1024 + provider usage anchor is stricter than upstream's local estimate |
| **S20** superseded pruning | No upstream equivalent; compaction prunes by summary/cut point, not same-resource supersession | **No change** — S20 remains an oh-my-pi-derived card |
| **S21** pause + steering | Upstream has steering/follow-up hooks at batch/turn boundaries; **no pause gate** | **No change** — steering half corroborated; pause stays as planned; R22 `ToolCallReady` untouched |
| **S22** stdio NDJSON | Strict JSONL commands/responses/events; stdout reserved, stderr diagnostics, backpressure, `id` correlation; prompt response means *accepted*, completion is the `agent_settled` event | **No change**, one nuance: emit S22's `prompt_result` at terminal run/settle, not command acceptance |
| **S23** session ops | Tree JSONL `SessionManager`; fork/clone/resume/export; branch summarization | **No change** — confirms the later-card scope over `ConversationStore` |
| **S24** elicitation kind | ACP absent upstream; MCP coding-agent does not support elicitation; `pi-mcp` answers `input_required` via handler + resend with `requestState` | **No change**, one nuance: keep accept/decline/cancel on the envelope; MCP retry semantics stay in the MCP adapter |
| **D37 / D39 / R22 / R6** | Loop/ai separated from host; TUI, codemode, MCP, schema, telemetry are separate packages; tools validated before hooks/execute, no partial-call dispatch | **No change** — boundary and invariants confirmed |

**Verified versus inferred.** Verified by reading: package manifests/READMEs/exports; the
`pi-coding-agent/docs/` set (how-pi-works, sdk, rpc, json, compaction, codemode, mcp, skills,
extensions, cli-integration, cli, security, containerization); `pi-agent-core` loop/config/events
types and compiled loop; `pi-ai` `simple-options.js` `clampMaxTokensToContext` and telemetry schema;
`pi-mcp`/`pi-schema`/`pi-telemetry`/`pi-codemode` READMEs; targeted absence checks in docs/dist.
Inferred (not read): that features absent upstream are oh-my-pi additions, provider adapter inner
bodies, codemode/TUI internals, and non-example parts of the coding-agent.
