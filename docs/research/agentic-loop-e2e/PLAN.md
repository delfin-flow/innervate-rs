# Plan — agentic-loop end-to-end tests through the real provider adapter

Status: agreed 2026-12-01 — all eleven scenarios, server inside `tests/integration/`, `provider_base_url`
is a product setting (D20), and the harness must prove it is sandboxed.
Date: 2026-12-01
Project: `the repository root`

## 1. Why

Today every black-box test drives the **demo provider**, which is a one-shot script interpreter: it
answers one turn, and it deliberately *ends the run* as soon as it sees a tool result
(`src/facades/demo.rs::script`). Consequences:

- **No multi-turn agentic loop is covered**: model → tool → model → tool → answer. That is the
  product's core behaviour, and it is exercised only by unit tests with fake streams.
- **The real adapter is untested end to end.** `facades/provider_genai.rs` has excellent unit tests
  (accumulator, fragmented arguments, cancellation) but has never been driven by an actual HTTP
  stream, so nothing verifies the wire shape it consumes.
- **No "thinking" path in tests**: reasoning deltas are mapped and dropped by design (not transcript
  text), and usage (including `reasoning_tokens`) is only unit-tested.
- **No error-recovery loop**: a tool failure today ends the run; nothing proves a model can see a
  `tool_failed` result and try another approach.

A scripted local server that speaks the OpenAI-compatible streaming protocol gives all four, without
any real model.

## 2. Shape

```
vitest test
   │  spawns: `innervate start --config <tmp>/config.toml`   (built with --features provider-genai)
   ▼
innervate daemon ── Provider (genai adapter) ──HTTP/SSE──▶ fake LLM server (node, tests/integration/server)
   │                                                       ▲
   └── run loop, policy, tools (fs/process/git/http)       └── scenario file + request journal
   │
   └── assertions: filesystem effects, event stream, exit code, session log, server journal
```

The server is **deterministic**: a scenario is an ordered list of scripted turns; each incoming
request is matched against the next turn, and the request body is journaled so a test can assert what
the model "saw" (tool results, approvals, prior assistant turns).

## 3. Product changes required (small, and useful beyond tests)

1. **`provider_base_url`** — a config key (and `INNERVATE_PROVIDER_BASE_URL` env override) honoured by
   the `genai` adapter, so a host can point at a local model server (Ollama, llama.cpp, vLLM, LM
   Studio — the reason `genai` is in the stack at all). This is a **product feature**, not a test
   hook; the test suite merely uses it.
2. **Adapter**: `GenaiProvider::new(key, model, base_url: Option<String>)` — when a base URL is
   present, build the `genai` client with `with_service_target_resolver_fn`, replacing
   `ServiceTarget.endpoint` with `Endpoint::from_owned(url)` and leaving auth/model untouched
   (`genai` 0.7.6 supports exactly this).
3. **Build/test plumbing**: a `just integration-llm` recipe that builds `--features provider-genai`
   and runs the provider test folder; the existing `just integration` stays on the demo provider so
   the ordinary gate does not need the feature or the network stack. The LLM suites skip themselves
   when `INNERVATE_PROVIDER_BIN` is absent.
4. Nothing else in the run loop, policy or tools changes.

## 4. Fake server contract (what ChatGPT will implement)

Location: `tests/integration/server/` (TypeScript, no dependencies beyond `node:http`).

- `POST /v1/chat/completions` — OpenAI-compatible, `stream: true`. Response: `text/event-stream`,
  `data: {chunk}\n\n` frames, terminated by `data: [DONE]`.
  - text: `{"choices":[{"index":0,"delta":{"content":"…"},"finish_reason":null}]}`
  - thinking: `{"choices":[{"index":0,"delta":{"reasoning_content":"…"}}]}` (mapped, not transcript)
  - tool call fragments (the accumulator's test bed): several chunks, e.g.
    `{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call_1","type":"function","function":{"name":"fs.read","arguments":"{\"pa"}}]}}]}`
    then `… "arguments":"th\": \"/tmp/x\"}"}` — **the id and name appear only in the first fragment**
  - terminal: `{"choices":[{"index":0,"delta":{},"finish_reason":"tool_calls"}]}` or `"stop"`, plus
    `data: [DONE]`. A final chunk may carry `usage`.
- `GET /__journal` — the recorded requests (method, path, parsed body, timestamp) and a per-scenario
  cursor, for assertions and debugging.
- `POST /__scenario` — install a scenario before the daemon starts (or pass it as a file path at boot).
- Failure modes the server must be able to emit on demand: HTTP 429/500 before the stream, a stream
  that closes mid-chunk, a malformed chunk, and a slow (delayed) stream for cancellation tests.

Scenario file shape (one per test, in `tests/integration/scenarios/`):

```json
{
  "name": "read-then-write",
  "turns": [
    { "thinking": "I need the file first.", "tool_calls": [
        { "id": "call_1", "name": "fs.read", "arguments": { "path": "input.txt" }, "fragment": 3 } ] },
    { "tool_calls": [ { "id": "call_2", "name": "fs.write",
        "arguments": { "path": "output.txt", "contents": "…" } } ] },
    { "text": "done", "usage": { "input_tokens": 12, "output_tokens": 3 } }
  ]
}
```

`fragment: n` splits the argument JSON into `n` chunks (to exercise the accumulator);

## 5. Scenario catalogue (the agentic loops to prove)

| # | Scenario | What it proves |
|---|---|---|
| 1 | read → write → answer | the loop feeds tool results back; the file exists; final text is the third turn |
| 2 | thinking + fragmented tool-call arguments | reasoning never enters the transcript; the call dispatches once, complete |
| 3 | two independent read-only calls in one turn | parallel fan-out, declared-order commit (R23/D15) |
| 4 | tool failure (missing path) → model retries with a corrected call | a tool failure is a *result*, not the end of the run (R20 vs loop death) |
| 5 | policy denial → model reports it, run finishes | `policy_denied` is visible to the model, the run continues |
| 6 | approval required (interactive pty) → approved → tool runs | the approval bridge survives a real stream |
| 7 | model keeps calling tools past `max_tool_calls` | `budget_exceeded`, exit 9, no further dispatch |
| 8 | server stalls mid-stream; run cancelled | `run_cancelled`, exit 8, no orphan |
| 9 | server returns 429 / closes mid-stream | typed provider error, exit 1, no partial dispatch |
| 10 | usage + reasoning tokens in the final chunk | `RunFinished.usage` and the session log carry them (`Option`, never zero-filled) |
| 11 | expert tool consulted mid-loop (no tools in its request) | D10/R31 holds on the wire: the expert request carries no tool definitions |

Each test asserts **both sides**: the product (files, events, exit code, session log) and the server
journal (what the model saw in `messages`, i.e. that tool results were fed back and thinking was not).

## 6. Determinism and CI rules

- Bind the server to `127.0.0.1:0`, read the port from the server's ready line (never a fixed port).
- Readiness by an HTTP probe, never `sleep`; teardown kills the server and the daemon.
- No wall-clock assertions (existing suite rule): assert event order and state.
- The suites `describe.skipIf(!process.env.INNERVATE_PROVIDER_BIN)` so `just integration` stays
  green without the feature; `just integration-llm` builds and sets the variable.
- One scenario per test file where practical; scenarios live as JSON so a failure names the turn.

## 7. Division of work

1. **Rust groundwork** (this repo, ~1 hour, one card): `provider_base_url` config + env override,
   adapter wiring, `just integration-llm`, docs. Blocking for everything else.
2. **Fake server + scenario runner + tests** (ChatGPT brief): `tests/integration/server/*.ts`,
   `scenarios/*.json`, `tests/integration/src/provider/*.test.ts`, with the contract in §4 and the
   rules in §6.
3. **Integration and fixes** (this repo): adapt the drafts to the real harness, run the gate, and
   split the failures into *test defects* (fix the test) and *product findings* (fix the product,
   record the decision).

## 8. Acceptance

- `just integration-llm` green with the fake server; `just integration` unchanged and green.
- At least scenarios 1–5 and 7–8 pass (the rest are stretch).
- A deliberately broken adapter (e.g. dispatch from a partial fragment) makes at least one scenario
  fail — otherwise the suite is decoration.
- No new runtime dependency in the product; the server is dev-only (`tests/integration`, excluded
  from the crate).

## 9. Decisions (owner, 2026-12-01)

1. **`provider_base_url` is a product feature** — recorded as D20, implemented with the `genai`
   service-target resolver (`11696aa`).
2. **All eleven scenarios**, plus a twelfth that proves the sandbox itself (§10).
3. **The server lives in the repo**, a sibling directory inside the integration package:
   `tests/integration/server/` (+ `tests/integration/scenarios/`). It is dev-only by nature (the
   crate already excludes `tests/integration`), not a separate exclusion.

## 10. The harness must stay contained (owner, 2026-12-01)

A controlled model is still a model: a product bug could aim a tool at the wrong path. Every
agentic-loop test therefore runs **sandboxed and proves it**:

- the scenario config always sets `policy_profile_path` with `allowed_roots = [<test dir>]`,
  `network_allowed = false`, `allowed_executables = []` (unless the scenario is about
  `process.run`, and then only one harmless absolute binary inside the test dir);
- `confinement = "landlock"` and the test asserts `status.confinement.state == "confined"`; if the
  kernel cannot confine, the suite **skips with a clear message** rather than passing silently;
- the daemon runs with `HOME`, `XDG_CONFIG_HOME`, `XDG_STATE_HOME`, `XDG_RUNTIME_DIR` and `TMPDIR`
  all inside the per-test directory, and its working directory is that directory;
- the harness refuses to start a scenario daemon whose policy has no `allowed_roots` (a test-side
  assertion, so a future edit cannot silently widen a scenario);
- one scenario is a **sandbox proof**: the scripted model asks for a path outside `allowed_roots`
  (read and write) and the test asserts `policy_denied` each time — so the other scenarios inherit a
  sandbox that was itself verified;
- after every scenario, assert the host was not touched: the sentinel file in the sandbox's `home`
  is byte-identical, and the paths the scenario mentions outside the roots do not exist.

## 11. Status

- Rust groundwork: **done** (`11696aa`) — `provider_base_url` config/env, adapter endpoint override,
  `just integration-llm`, D20.
- Next: the ChatGPT brief for the server, scenarios and tests (the contract in §4, the sandbox rules
  in §10).
