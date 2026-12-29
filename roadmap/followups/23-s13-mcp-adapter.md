# S13 — MCP edge adapter (R19, D28)

## Delivered

- **Feature `mcp`** (optional `rmcp` 3.17.1; default features stay `[]`); gate builds use
  `cli,demo,mcp` and `cli,demo,provider-genai,mcp`; the no-demo build stays `cli`. The loop,
  `contracts/` and `domain/` stay MCP-free.
- **Import (client).** Strict `[[mcp_server]]` (`name`, `command`, `args`; unknown key when `mcp`
  is off), direct child spawn with scrubbed environment, boot `initialize` + `tools/list`, tools
  registered as `mcp.<server>.<tool>` with the MCP description/schema and a conservative effect;
  `tools/call` returns the verbatim content; an MCP `isError` maps to `tool_failed`
  (`kind: "mcp_tool_error"`); a dead server is logged and contributes no tools (D17); the child is
  killed and reaped on shutdown.
- **Export (server).** `innervate mcp serve [--config <path>] [--policy-profile <path>]` — a stdio
  MCP server publishing the registered catalogue (narrowed by the policy profile); `tools/call`
  runs through canonicalisation, host policy, real supervisors and transform; approval-gated calls
  fail closed; failures return `isError` with the innervate error code.
- **Tests (red-first `671d505` → `02c3a44`).** `mcp-fixture-server.mjs`, `mcp-import.test.ts` (5
  cases) and `mcp-export.test.ts` (4 cases).
- **Validation.** `just check` green (276 Rust at the time), `cargo build --locked`,
  `cargo test --no-default-features`, `just integration` (28 files / 137 tests).

## Decisions & deviations

- D28 implemented as recorded; no new decision. `docs/reference.md` documents the feature and CLI.

## Known issues

- None.

## Follow-up for next story

S14 — per-run model/provider/effort selection; S15 — long conversations.
