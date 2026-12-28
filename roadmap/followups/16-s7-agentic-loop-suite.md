# S7 — Agentic-loop suite (scripted local model server)

## Delivered

- **Scripted OpenAI-compatible server** (`tests/integration/server/{server.ts,scenario.ts}`):
  dependency-free Node HTTP/SSE server bound to `127.0.0.1` on an OS-assigned port, with a JSON
  scenario loader, deterministic tool-argument fragment splitting, a request journal, and injected
  failure modes (HTTP 500, HTTP 429, mid-stream close, malformed SSE, delayed turn).
- **Twelve scenario fixtures** (`tests/integration/scenarios/*.json`) and **four suites**
  (`tests/integration/src/provider/{loop,recovery,runtime,sandbox}.test.ts`, 13 tests) driving the
  **real** `genai` adapter over `provider_base_url` (D20). Every fixture is sandboxed:
  `allowed_roots` pinned, `confinement = "landlock"` asserted `confined`, network and process
  execution denied; scenario 12 attempts an escape and proves the refusal. The gate builds the
  provider-feature binary into `target/genai` and passes `INNERVATE_PROVIDER_BIN`, so
  `just integration` runs the provider suites rather than skipping them; `just integration-llm` is
  the focused seam.
- **Product defects found and fixed:** `genai`'s synthetic `call_{index}` for continuation
  fragments split one streamed call into two buffers (a slot-id map was introduced); a failed run
  recorded no terminal outcome (D21: `SessionEntryKind::Outcome` gains `error`, `SessionState`
  gains `failed`); a provider transport failure was classified `tool_failed` instead of `internal`
  (D21).
- **Refused calls as model-visible results** (R20 amended, D22): policy denials, unresolvable
  resources, denied/expired approvals, tool failures and refused transforms commit as that call's
  `tool_finished` error result (`{ error: { code, message, detail } }`) and the run continues;
  cancellation and host budgets stay run-level terminals. A non-interactive client answers "no"
  explicitly instead of dropping the stream.
- **Design and evidence archived:** `docs/research/agentic-loop-e2e/{PLAN.md,prompt.md,result-notes.md}`.
  Boot stays silent under `cargo test` unless `INNERVATE_LOG` is set, and the server announces its
  port only in standalone mode, keeping the gate output readable.

## Decisions & deviations

- D20 (`provider_base_url` is a product setting, local model servers are first-class), D21
  (failed-run terminal + provider failure is `internal`), D22 (refused call is a result the model
  sees; R20 amended) were recorded.
- Twelve scenarios, four suites, 13 tests; every fixture stays inside its Landlock sandbox per
  D20's safety note.

## Known issues

- None.

## Validation

`just check` green and `just integration` green with the provider suites included (no skip).

## Follow-up for next story

S8 — provider operational constraints (rate limits, quotas, Retry-After).
