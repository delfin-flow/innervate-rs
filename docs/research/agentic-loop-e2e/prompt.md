# Agentic-loop integration tests: a scripted local model server + TypeScript suites

**Date:** 2026-12-01
**Target tool:** ChatGPT (code interpreter / canvas — file output expected)
**How this file is used:** uploaded whole as a file, one message in, one **zip** out. The zip is
unpacked into the repository; nothing is retyped out of chat prose.

---

## Execute now

No repository access is needed and no clarifying questions are useful: everything is below. Write
the files, package them, return the zip. If a detail is genuinely underdetermined, choose the
reading that keeps the test deterministic and say so in `NOTES.md`.

## The ask

Write a **scripted local model server** and the **TypeScript integration tests** that drive a Rust
daemon's agentic loop against it. The daemon is a tool-using runtime: it streams a model turn,
executes tool calls under a policy, feeds the results back, and repeats until the model answers.

The tests must reproduce what a coding assistant does in a real session — thinking, calling tools,
reading results, calling more tools, then answering — with a **fake model** whose responses are
pre-scripted. The daemon under test is real: real policy, real tools, real run loop.

Return **one zip** with exactly this layout:

```
tests/integration/server/server.ts          # the scripted HTTP server
tests/integration/server/scenario.ts        # scenario types + loader + fragment splitting
tests/integration/scenarios/*.json          # one scenario per test (see §5)
tests/integration/src/provider/harness.ts   # test helpers (start server, write config, assert sandbox)
tests/integration/src/provider/loop.test.ts       # scenarios 1–4
tests/integration/src/provider/recovery.test.ts   # scenarios 5–7
tests/integration/src/provider/runtime.test.ts    # scenarios 8–11
tests/integration/src/provider/sandbox.test.ts    # scenario 12 (sandbox proof)
NOTES.md
```

## 1. The product (minimum context)

One binary, two modes: `innervate start` serves a Unix-socket control protocol; every other
invocation is a client. A *run* streams one model turn, executes tool calls, appends a session log.

**Provider:** the run loop talks to a provider adapter. With `provider = "genai"` and
`provider_base_url` set, the adapter speaks the **OpenAI-compatible chat protocol** to that base URL
— which is what your server will be. No real model, no internet.

**Tool catalogue** (name → arguments, all strict JSON, unknown fields rejected):
`fs.list {path}`, `fs.stat {path}`, `fs.read {path}`, `fs.write {path, contents}`,
`fs.write_tmp {contents}`, `process.run {argv, cwd}`, `git.read {path, verb, ...}`,
`http.get {url}`, plus `echo {msg}` / `slow {ms}` / `secret` (demo tools, always registered).

**CLI:** `start [--config PATH]`, `stop`, `status [--json]`, `tools [--json]`, `sessions`, `replay
<run_id>`, `run [PROMPT] [--json]`, `cancel <run_id>`. Global `--json`.

**Exit codes:** `0` ok · `1` internal · `2` usage · `3` config · `4` runtime not running ·
`5` policy denied · `6` approval required · `7` tool failure · `8` cancelled · `9` budget exceeded.

**Error codes:** `unsupported_version`, `capability_missing`, `policy_denied`, `approval_required`,
`tool_invalid_input`, `tool_failed`, `budget_exceeded`, `cancelled`, `internal`.

**Run events** (NDJSON with `--json`, each `{"type":"event","run_id":…,"event":{"seq":n,"kind":…}}`):
`text_delta`, `tool_call_started`, `tool_call_ready`, `approval_required`, `approval_resolved`,
`tool_started`, `tool_finished`, `usage_updated`, `run_finished`, `run_failed`, `run_cancelled`.

**Config** (`config.toml`, precedence flag > env > file > default):

```toml
provider = "genai"
provider_model_id = "test-model"
provider_base_url = "http://127.0.0.1:PORT/v1"   # your server; INNERVATE_PROVIDER_BASE_URL also works
policy_profile_path = "<dir>/policy.toml"
session_store = "file"
confinement = "landlock"
[limits]
max_turns = 12
max_tool_calls = 12
max_outstanding_calls = 4
tool_deadline_ms = 5000
```

**Policy** (`policy.toml`): `allowed_roots = ["<dir>"]`, `read_only = false`,
`allowed_tools = [...]` (absent = all), `require_approval = false`, `network_allowed = false`,
`allowed_hosts = []`, `allowed_executables = []`, `require_confinement = true`.

The API key is an environment variable (`INNERVATE_PROVIDER_KEY`); the tests pass a dummy value.

## 2. The server contract (what you implement)

Node's built-in `node:http` only — **no npm dependency**. Bind `127.0.0.1:0`, print `LISTENING
<port>` on stdout once bound (the harness reads that line; never sleep).

### `POST /v1/chat/completions`

Request: `{ "model": "...", "messages": [...], "tools": [...], "stream": true }`. Ignore `tools`
except to record them in the journal.

Response: `Content-Type: text/event-stream`, frames `data: <json>\n\n`, terminated by `data: [DONE]`.
Each chunk:

```json
{"choices":[{"index":0,"delta":{"content":"text"},"finish_reason":null}]}
{"choices":[{"index":0,"delta":{"reasoning_content":"thinking"},"finish_reason":null}]}
{"choices":[{"index":0,"delta":{"tool_calls":[
   {"index":0,"id":"call_1","type":"function","function":{"name":"fs.read","arguments":"{\"pa"}}]},
   "finish_reason":null}]}
{"choices":[{"index":0,"delta":{},"finish_reason":"tool_calls"}]}
{"choices":[],"usage":{"prompt_tokens":11,"completion_tokens":4,
                       "completion_tokens_details":{"reasoning_tokens":2}}}
```

Rules the accumulator depends on — implement them exactly:

- `id` and `function.name` appear in the **first** fragment of a tool call only; later fragments
  carry `index` (and usually the same `id`, which is fine) plus `function.arguments` **splits**.
- `finish_reason` is `"tool_calls"` when the turn declared calls, `"stop"` when it is a text answer.
- `reasoning_content` is *thinking*: emitted as its own delta, never mixed into `content`.
- Usage may come in a final chunk with empty `choices`; when a scenario gives no usage, emit none.

### Scenario-driven turns

Each request consumes the next turn of the installed scenario. Its `messages` array is how you
prove the loop fed results back — journal it verbatim.

### Control endpoints

- `GET /__journal` → `{ "requests": [ { "index": 0, "path": "/v1/chat/completions",
  "body": {…}, "at": 1234 } ], "cursor": 3 }`
- `POST /__scenario` → body `{ "turns": [...] }`; resets the cursor and the journal.
- `POST /__reset` → clears journal and cursor.

### Failure modes (scenario-selectable)

`"fail": "http_500" | "http_429"` → answer with that status before streaming;
`"fail": "close_mid_stream"` → send one text chunk then destroy the socket;
`"fail": "malformed_chunk"` → send `data: {not json}\n\n`;
`"delay_ms": 5000` on a turn → stall before answering (for cancellation).

## 3. Scenario JSON

```json
{
  "name": "read-then-write",
  "turns": [
    { "thinking": "I need the input first.",
      "tool_calls": [ { "id": "call_1", "name": "fs.read",
                        "arguments": { "path": "input.txt" }, "fragments": 3 } ] },
    { "tool_calls": [ { "id": "call_2", "name": "fs.write",
                        "arguments": { "path": "output.txt", "contents": "copied" } } ] },
    { "text": "done", "usage": { "input_tokens": 12, "output_tokens": 3 } }
  ]
}
```

`fragments: n` splits the serialised arguments into `n` chunks emitted across `n` SSE frames.
A turn with `"text"` and no `tool_calls` ends the run (the loop sees `stop`).

## 4. The test harness (what you write)

`tests/integration/src/provider/harness.ts` exports, and uses the existing helpers from
`../helpers.ts` (already in the repo — do not rewrite it): `withTestEnv`, `runCli`, `startDaemon`,
`stopDaemon`, `writeConfig`, `writePolicy`, `ProtocolSocket`, `runToCompletion`.

```ts
startScriptedServer(scenario: Scenario): Promise<{ port: number; journal(): Promise<Journal>; close(): void }>
scenarioConfig(dir: string, port: number, opts?: { limits?: Record<string, number> }): Promise<string>
   // writes config.toml + policy.toml (see §5 sandbox rules) and returns the config path
sandboxReport(dir: string): Promise<{ confined: boolean; state: string }>
   // `status --json` → confinement.state
```

## 5. Sandbox rules — non-negotiable

Every scenario must be unable to touch the host, and must **prove** it:

1. `policy.toml` sets `allowed_roots = [<test dir>]`, `network_allowed = false`,
   `allowed_executables = []`, `require_confinement = true`; `config.toml` sets
   `confinement = "landlock"`.
2. Before running, assert the policy file actually contains `allowed_roots` (a harness assertion),
   so a future edit cannot silently widen a scenario.
3. `HOME`, `XDG_CONFIG_HOME`, `XDG_STATE_HOME`, `XDG_RUNTIME_DIR`, `TMPDIR` all point inside the
   per-test directory; the daemon's working directory is that directory.
4. After `start`, assert `status --json` reports `confinement.state === "confined"`. If the kernel
   cannot confine (`state` is `unavailable`/`off`), **skip with a message** — never pass silently.
5. Scenario 12 is the proof: the model asks to read **and** write a path outside `allowed_roots`;
   both calls must end `policy_denied` (exit 5), the outside file must still not exist, and the run
   must finish normally afterwards.
6. After every scenario: the sentinel file written into the sandbox before the run is
   byte-identical, and the outside path named by that scenario does not exist.

## 6. Scenarios to implement (all twelve)

| # | Scenario file | What it proves |
|---|---|---|
| 1 | `read-write-answer` | tool results are fed back; `output.txt` holds the copied bytes; final text is turn 3 |
| 2 | `thinking-fragments` | `reasoning_content` never appears in the transcript; a 3-fragment tool call dispatches **once**, complete, with the right args |
| 3 | `parallel-reads` | two read-only calls in one turn: both `tool_started` before the first `tool_finished`; committed in declared order |
| 4 | `multi-turn-chain` | four turns: read → stat → write → answer, each turn consuming the previous result |
| 5 | `tool-failure-recovery` | turn 1 reads a missing file (tool fails), turn 2 corrects the path and succeeds — the run **does not die** |
| 6 | `policy-denied-visible` | turn 1 asks for a path outside the roots; the model sees `policy_denied` and turn 2 answers explaining it; run finishes |
| 7 | `approval-flow` | `require_approval = true`; drive `--auto-approve` and assert the call runs and the session log records the resolution |
| 8 | `budget-exhausted` | the model keeps calling tools past `max_tool_calls`: `budget_exceeded`, **exit 9**, no further dispatch |
| 9 | `cancel-mid-stream` | a turn stalls (`delay_ms`); `cancel <run_id>` → `run_cancelled`, **exit 8** |
| 10 | `provider-failure` | turn 1 is `http_429` (and a second test `close_mid_stream`): typed error, exit 1, **no** `tool_call_ready` |
| 11 | `usage-recorded` | final chunk carries usage incl. `reasoning_tokens`; `run_finished.outcome.usage` and the session log carry them (`null` never `0`) |
| 12 | `sandbox-proof` | read + write outside `allowed_roots` → `policy_denied`, exit 5, outside file absent, daemon still serving |

Each test asserts **both sides**: the product (files, events, exit code, session log via `replay
--json`) and the server journal (the `messages` of turn 2 contain the tool result of turn 1; the
thinking text appears in no `messages` entry).

## 7. Rules

1. Wrap every test in `withTestEnv`; all fixtures under `env.dir`; one server + one daemon per test,
   torn down in `finally`.
2. Readiness by the server's `LISTENING <port>` line and by the daemon handshake — **never** sleep.
3. Assert state and order, never wall-clock timings.
4. `describe.skipIf(!process.env.INNERVATE_PROVIDER_BIN)` on each provider suite, so the ordinary
   gate (no feature build) stays green.
5. No new npm dependency; `node:http`, `node:fs`, `node:child_process` only.
6. Each `expect(...)` message names the requirement/scenario it locks.
7. Do not modify product source; if a helper is missing, say so in `NOTES.md` with its signature.

## 8. Output contract

Return **one zip** with the files listed at the top and `NOTES.md` (observed behaviour, missing
helpers, anything deliberately left out). The server and scenarios must be complete and runnable;
the tests must compile against the harness API in §4.

## 9. Requirements

- Deterministic: no network, no real model, no shared ports, no `/tmp` reliance.
- Every SSE frame must be valid OpenAI-compatible JSON of the shape in §2, including the tool-call
  fragment semantics the accumulator relies on.
- The sandbox rules in §5 are part of the deliverable, not advice: a test that could touch the host
  is a rejected test.
