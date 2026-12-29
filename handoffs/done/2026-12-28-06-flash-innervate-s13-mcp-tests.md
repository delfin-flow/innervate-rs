# S13 tests — MCP edge adapter red-first integration tests (R19, D28)

Status: done
Date: 2026-12-28
Model: flash
Agent/Skill: developer
Project: /development/innervate
Source session: flash (innervate, 2026-12-28)

This is the **red-first tests handoff** for S13. Handoff `07` implements the MCP adapter against
these tests. Do not implement the feature here.

## Task

Write the black-box integration tests pinning D28 (`docs/decisions.md`), against the currently
existing binaries (`INNERVATE_BIN` — the demo build). They are red for the right reason today:
the `mcp` subcommand does not exist (clap usage error, exit 2) and `[[mcp_server]]` is rejected as
an unknown config key under strict config (exit 3).

### Fixture MCP server

`tests/integration/src/mcp-fixture-server.mjs` (run with `process.execPath`) — line-delimited
JSON-RPC 2.0 over stdin/stdout implementing:
- `initialize` → `{ protocolVersion: <client's>, capabilities: { tools: {} }, serverInfo: { name: "fixture", version: "0.1.0" } }`;
- notification `notifications/initialized` → no response;
- `tools/list` → one tool `echo` (`description: "Echo a message"`,
  `inputSchema: { type: "object", properties: { msg: { type: "string" } }, required: ["msg"] }`);
- `tools/call` `echo` `{msg}` → `{ content: [{ type: "text", text: "mcp-echo:<msg>" }], isError: false }`;
  when `msg == "fail"` → `isError: true` with a text `"mcp-failure"`;
- writes each received `tools/call` name to a marker file given by `MCP_CALL_LOG` when set (to
  prove a denied call never reached the server).

### Import (client) — `tests/integration/src/mcp-import.test.ts`

Config `[[mcp_server]] name = "fixture" command = <node path> args = [<fixture script>]`
(sandboxed, daemon via `startDaemon`):

1. **Catalogue + run.** `tools --json` lists `mcp.fixture.echo`; a demo run
   `TOOL mcp.fixture.echo {"msg":"hi"}` reaches the fixture and the `tool_finished` output
   contains `mcp-echo:hi`; the daemon still serves.
2. **Policy gates it like any tool.** With `allowed_tools = ["fs.read"]` the same call yields a
   `policy_denied` tool result and the fixture's call marker file is **not** written (the MCP
   `tools/call` never happened).
3. **MCP error mapping.** `msg = "fail"` → the tool result error code is `tool_failed` with
   `detail.kind = "mcp_tool_error"`.
4. **A dead MCP server never takes the daemon down.** `[[mcp_server]] name = "dead"` whose
   command exits immediately: the daemon starts and serves `status`; `tools --json` has no
   `mcp.dead.*` tool (D17 containment posture).
5. **Reaping.** Stop the daemon → the fixture server process (it publishes its pid to a file) is
   gone (reuse the state-based/until-gone pattern from `process.test.ts`).

### Export (server) — `tests/integration/src/mcp-export.test.ts`

Spawn `INNERVATE_BIN` with `["mcp", "serve", "--config", <sandbox config>]` (stdio pipes; line-delimited
JSON-RPC). The sandbox config sets `policy_profile_path` to a policy allowing `fs.read` under the
sandbox root; a second case passes `--policy-profile <path>`.

1. **Handshake + catalogue.** `initialize` → valid result; `notifications/initialized`;
   `tools/list` includes `fs.read` with its description and input schema.
2. **Call runs the tool.** `tools/call` `fs.read` `{ "path": "input.txt" }` → result content text
   contains the file's bytes; `isError` false/absent.
3. **Policy applies to list and call.** With `--policy-profile` allowing only `fs.list`:
   `tools/list` does not contain `fs.read`; a `tools/call` for `fs.read` returns `isError: true`
   with text containing `policy_denied`.
4. **Escape attempt is a typed refusal.** `fs.read` on a path outside the allowed root →
   `isError: true`, text contains `policy_denied` (never the file contents).

## Why this model

flash — writing JSON-RPC-driving tests over a fixture server; the contract is fixed in D28.

## Context gathered

- **D28** (`docs/decisions.md`): feature `mcp`; import `[[mcp_server]] {name, command, args}` →
  tool `mcp.<server>.<tool>` with result `{"content":[…MCP content items verbatim…]}` and
  `mcp_tool_error` on `isError`; export `innervate mcp serve [--config …] [--policy-profile …]`
  mirroring `tools`/`tools --policy-profile`, transformed JSON result as MCP text content,
  `isError: true` + innervate code text on failure, approval-gated calls fail closed.
- Existing patterns: `tests/integration/src/daemon.test.ts` (`startDaemon`/`stopDaemon`),
  `process.test.ts` (`until`, pid marker files, `TOOL <name> <json>` demo prompts),
  `tools-policy.test.ts` (`--policy-profile`), `helpers.ts` (`runCliBin`, `writeConfig`,
  `writePolicy`, `withTestEnv`).
- **The gate currently builds `INNERVATE_BIN` with `--features cli,demo`; the implementation
  handoff (`07`) adds `mcp` to that build.** The tests do not change Cargo/justfile.
- Red today: `mcp serve` → clap exit 2; `[[mcp_server]]` → strict config exit 3 (D27). Both are
  the right reason.

## Handoff to flash

1. Add the fixture script + the two test suites.
2. Run `just integration` and confirm each fails for the right reason (unknown subcommand /
   unknown config key), not a harness error.
3. Commit red: `test(mcp): S13 MCP edge-adapter integration tests (red until implementation)`.

## Result

Added the red-first S13 MCP edge-adapter integration tests in commit `671d505`
(`test(mcp): S13 MCP edge-adapter integration tests (red until implementation)`).

- `tests/integration/src/mcp-fixture-server.mjs`: line-delimited JSON-RPC 2.0 fixture server
  (`initialize`, `notifications/initialized`, `tools/list` with `echo`, `tools/call` echo/fail,
  `MCP_CALL_LOG` marker and `MCP_PID_FILE` pid publishing).
- `tests/integration/src/mcp-import.test.ts`: five `[[mcp_server]]` cases — catalogue + run,
  policy gate (and no server call marker), `mcp_tool_error` mapping, dead-server D17 containment,
  and stop reaping the fixture process.
- `tests/integration/src/mcp-export.test.ts`: four `innervate mcp serve` cases — handshake +
  catalogue, tool call returning file bytes as MCP text, `--policy-profile` narrowing list/call,
  and typed `policy_denied` refusal on an escape attempt.
- Validation: `just integration` — 26 existing suites pass (128 tests), the two new suites fail
  for the intended reasons only: export `mcp serve` exits 2 (unknown argument `serve`, usage),
  import `[[mcp_server]]` exits 3 (strict config `unknown field mcp_server`). `just hygiene` green.
- Output location: `/development/innervate` (source commit `671d505`), plus this note in
  `handoffs/done/`.

Usage: 1685426 tokens total; $0.064822
