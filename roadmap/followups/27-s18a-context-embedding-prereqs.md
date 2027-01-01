# S18a — Engine prerequisites for the embedding seam (D38, D39, D40)

## Delivered

- **D38 — context window guard + switchable policy.**
  - Host config: `context_policy = "prune" | "none"` (default `prune`) and
    `[context_windows."<provider>"."<model>"] tokens = <n>` (positive; empty keys refused);
    strict schema, CLI mirrors `--context-policy` and `--context-window '{provider,model,tokens}'`
    (repeatable, whole-table replace, duplicate/zero refused), and both listed in the
    `config init` template / `config validate`.
  - `contracts/context.rs::ContextPolicy` seam (name + pure `apply(messages, window)`), engine
    implementations in `domain/context.rs`: `PruneContextPolicy` (deterministic oldest
    tool-result payloads first, replacing payloads with `{"pruned": true}` while keeping the
    call id and the assistant's tool-call decision; system/user/assistant messages untouched) and
    `NoContextPolicy`. `RunRequest.context_policy_hook` (crate-level, `Arc<dyn ContextPolicy>`)
    wins over the config-selected engine policy.
  - Deterministic estimate: `ceil(bytes / 4)` over the neutral message content including message
    framing (`domain::context::estimate_tokens`).
  - Audit: `SessionEntryKind::ContextPolicy { policy, window_tokens?, estimated_tokens_in,
    estimated_tokens_out, removed_tool_results, removed_messages }` appended before each
    provider request when a window is declared or the policy removed something; replay's human
    summary prints the reduction.
  - Typed pre-dispatch failure: `ErrorCode::ContextWindowExceeded` (`context_window_exceeded`,
    new exit code **11**) with detail
    `{ window, estimated_tokens, policy, provider, model }`; no provider request is issued.
- **D39 — per-turn usage in the session log.**
  - `SessionEntryKind::TurnUsage { turn, provider, model, usage, cost_micros? }` appended after
    every completed provider turn (1-based `turn`; `cost_micros` = host price estimate when the
    effective model is priced; `Option` counters preserved). Cumulative `outcome` totals and the
    live `usage_updated` event are unchanged.
- **D40 — system prompt as a per-run field.**
  - `RunRequest.system_prompt`, `runs.start.system_prompt` (string validation), and
    `--system-prompt` on `run`/`-p`/the bare prompt. A `Message::system` in `request.messages` is
    hoisted with the field into exactly one System message at the front of each provider request.
  - The stored conversation transcript contributes conversation messages only: System messages
    are stripped on load, filtered out of every save (legacy transcripts normalised on the next
    write), and never written into the per-run input audit entries.
- **Tests.** Rust: `domain/context.rs` (estimate/table/prune), config + CLI mirror tests,
  run-loop tests for over-window pre-dispatch failure, prune reduction/audit, per-turn usage with
  price estimate, and the single resent system prompt + stable prefix + stripped transcript.
  TypeScript: `tests/integration/src/provider/context.test.ts` (4 tests) with four new scenarios
  (`context-window-over`, `context-prune`, `context-session-system`, `context-turn-usage`).
- **Docs.** `docs/reference.md` (config, mirrors, requests, context section, session entries,
  exit 11), `docs/decisions.md` D38–D40 implementation notes, `docs/index.md`, `README.md`,
  `docs/use-cases.md`.

## Decisions & deviations

- D38–D40 implemented as recorded. Chosen spellings recorded in the decisions: config keys
  `context_policy` / `[context_windows."<provider>"."<model>"]`, CLI `--context-policy` /
  `--context-window`, exit code **11** for `context_window_exceeded`, and `cost_micros` as the
  optional price field on `TurnUsage`.
- Pruning keeps the transcript provider-valid by replacing tool-result payloads rather than
  dropping messages; the oldest payloads go first and the most recent result is pruned last only
  if the window still does not fit. `system`/`user`/assistant text messages are never pruned.
- `Input` audit entries stay conversation-only (no System message), matching D40's "never session
  history".

## Known issues

- None.

## Follow-up for next story

**S18b** — the embedding seam: curated public API (host-registered typed `Tool`s, per-run
`PolicySnapshot`, run entry, events, errors; internal modules private per D36 L3), durable
non-interactive approvals (D41), and the domain-tool example host.
