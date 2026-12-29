# S13 — MCP edge adapter: import + export over `rmcp` (R19, D28)

Status: done
Date: 2026-12-28
Model: flash
Agent/Skill: developer
Project: /development/innervate
Source session: flash (innervate, 2026-12-28)

## Task

Implement the MCP edge adapter (D28) to make handoff `06`'s tests green.

1. **Feature `mcp`** in `Cargo.toml`: optional dependency `rmcp` behind `mcp = ["dep:rmcp"]`;
   default features stay `[]`. Add `mcp` to the dev/gate binary builds (`just build` →
   `cli,demo,mcp`; `build-integration`'s genai build → `cli,demo,provider-genai,mcp`); the
   no-demo build stays `cli`. The loop, `contracts/` and `domain/` stay MCP-free.
2. **Import (client)** — per D28:
   - strict config table `[[mcp_server]]` (`name`, `command`, `args`, all validated; `name`
     `[a-z0-9-]+`); when the feature is off the config key is unknown (fail closed);
   - at boot the adapter spawns each server directly (no shell, scrubbed env), does
     `initialize` + `tools/list`, and registers each tool as a normal `Tool` named
     `mcp.<server>.<tool>` with the MCP description/inputSchema and the conservative effect
     (read-write, external network, not idempotent);
   - execution sends MCP `tools/call`; success returns `{"content":[…verbatim MCP content items…]}`;
     an MCP `isError` result is a typed `tool_failed` with detail `{"kind":"mcp_tool_error"}`;
   - a failing/dead server is logged (diagnostics contract) and contributes no tools — never a
     daemon crash (D17); the adapter owns the child process and kills/reaps it on stop.
3. **Export (server)** — `innervate mcp serve [--config <path>] [--policy-profile <path>]`
   (requires `cli` + `mcp`): stdio MCP server publishing the registered catalogue; `tools/list`
   mirrors `tools [--policy-profile]`; `tools/call` runs through validation, the host policy
   (`--policy-profile` or config `policy_profile_path`), the real supervisors and the transform;
   approval-gated calls fail closed (`approval_required`); success → transformed JSON result as
   MCP text content; failure → `isError: true` with the innervate error code in the text. No
   daemon/socket and no run loop is started.
4. `docs/reference.md`: document the `mcp` feature, `[[mcp_server]]` and `innervate mcp serve`.

## Why this model

flash if `rmcp`'s stdio client/server API is straightforward; escalate to a second, smaller note
only if the crate's surface forces a split. If scope runs long, split S13 into **S13a** (client/
import) and **S13b** (server/export) — the tests in `06` are split the same way.

## Context gathered

- **Contract:** D28 (`docs/decisions.md`); tests in handoff `06` +
  `tests/integration/src/mcp-{import,export}.test.ts` + `mcp-fixture-server.mjs`.
- `rmcp` is not yet a dependency — pick the current crate version, check its stdio transport
  (line-delimited JSON-RPC) and client/server APIs; `Cargo.lock` must stay consistent
  (`cargo build --locked`).
- Existing patterns: `Tool` contract (`src/contracts/tool.rs`, `src/components/tools/*`),
  strict config (`src/facades/config.rs`, `src/domain/config.rs`), boot wiring
  (`src/boot.rs` — a module may fail to construct without ending the daemon, D17), containment /
  diagnostics (`src/facades/diagnostics.rs`), the process supervisor's child-reaping patterns
  (`src/facades/process.rs`), CLI subcommand wiring (`src/commands/dispatch.rs`).
- Gate baseline: 274 Rust / 128 TS green; the S13 test note is red until this lands.

## Handoff to flash

1. Add the `mcp` feature + `rmcp`; the import adapter; the export command; the config table.
2. Make the S13 tests green; keep `just check`, `cargo build --locked`, `cargo test
   --no-default-features` and `just integration` green.
3. Update `docs/reference.md`. Commit `feat(mcp): MCP edge adapter — import tools, export over stdio (S13, R19/D28)`.

## Result

Implemented the MCP edge adapter (S13, R19/D28) in commit `02c3a44`
(`feat(mcp): MCP edge adapter — import tools, export over stdio (S13, R19/D28)`).

- `Cargo.toml`/`Cargo.lock`: optional `rmcp` 3.17.1 behind the new `mcp` feature (default features
  stay `[]`); `justfile` gate builds now use `cli,demo,mcp` and `cli,demo,provider-genai,mcp` while
  the no-demo build stays `cli`.
- Import: strict `[[mcp_server]]` parsing/validation in the config facade (unknown key when `mcp`
  is off), direct child spawn with scrubbed environment, boot `initialize` + `tools/list`
  discovery, `mcp.<server>.<tool>` tools with MCP description/schema and conservative effect,
  `tools/call` execution with verbatim content and `mcp_tool_error` mapping, diagnostics logging
  for dead servers, and child kill/reap shutdown via `McpRuntime`.
- Export: `innervate mcp serve [--config <path>] [--policy-profile <path>]` stdio server over
  `rmcp`; catalogue filtered by policy, calls through canonicalisation, host policy, real tools
  and transform, approval-gated calls failing closed, errors as `isError` with the innervate code.
- `docs/reference.md`: documented the `mcp` feature, `[[mcp_server]]` and `innervate mcp serve`.
- Validation: `just check` green (276 Rust tests), `cargo build --locked` green,
  `cargo test --locked --no-default-features` green, `just integration` green (28 files / 137
  tests, including the 9 S13 MCP cases); `just panic-free` clean.
- Output location: `/development/innervate` (source commit `02c3a44`) and this note in
  `handoffs/done/`.

Usage: 11926317 tokens total; $0.227964
