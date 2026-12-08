# Agentic-loop integration test package

## Included files

- `tests/integration/server/server.ts` — dependency-free Node HTTP/SSE scripted provider, request journal, scenario-control endpoints, and selectable provider failures.
- `tests/integration/server/scenario.ts` — scenario types, JSON loader, `$OUTSIDE_PATH` substitution, and deterministic argument-fragment splitting.
- `tests/integration/scenarios/*.json` — twelve scenario definitions, one per numbered requirement.
- `tests/integration/src/provider/harness.ts` — scenario setup, exact TOML policy/config generation, confinement report, run normalization, journal helpers, and sentinel/outside-path assertions.
- `tests/integration/src/provider/{loop,recovery,runtime,sandbox}.test.ts` — the requested Vitest suites.

## Deterministic server behaviour

The server binds only to `127.0.0.1` on an OS-assigned port. `startScriptedServer` resolves after Node's `listening` event and prints `LISTENING <port>`; the in-process harness uses the resolved port directly rather than parsing its own stdout. This removes a process-startup race and uses no polling or sleeps. The server also supports standalone startup with a serialized scenario argument.

The SSE accumulator rules are implemented directly: reasoning uses a separate `reasoning_content` delta; ordinary text uses `content`; tool calls carry `id`, `type`, and `function.name` only in the first fragment; later fragments carry only the tool-call index and argument continuation; finish reasons are `tool_calls` or `stop`; usage is omitted when the turn has no usage object. The journal stores each parsed request body, including `messages` and `tools`, without rewriting it.

`POST /__scenario`, `POST /__reset`, and `GET /__journal` are available on the same local server. Failure modes include HTTP 500, HTTP 429, mid-stream socket close, malformed SSE JSON, and a cancellable delayed turn.

## Sandbox guarantees in the harness

Every fixture gets its own `env.dir`. The config and policy are written beneath that directory. The policy has exactly that directory in `allowed_roots`, `network_allowed = false`, `allowed_executables = []`, and `require_confinement = true`; the config selects Landlock. All five requested environment directories (`HOME`, `XDG_CONFIG_HOME`, `XDG_STATE_HOME`, `XDG_RUNTIME_DIR`, and `TMPDIR`) are created beneath the test directory. Scenario fixture files and the sentinel are also created there.

The harness checks the policy text before starting the daemon, then checks `status --json` for `confinement.state`. Only `unavailable` and `off` are skipped; any other non-confined state is a failure. The sentinel is compared byte-for-byte during teardown, and each scenario's unique sibling `outside_path` is checked for non-existence both before and after the run.

The outside path is substituted from `$OUTSIDE_PATH` using the unique per-test directory name. This avoids using a fixed host path and prevents one test from colliding with another.

## Repository integration assumptions / missing helper signatures

The task references `tests/integration/src/helpers.ts`, but that file and the product repository were not included in the upload. The harness therefore reuses the named helpers dynamically and isolates assumptions in one adapter. The calls currently assume:

- `withTestEnv(callback)` invokes the callback with an object containing `dir` (or `testDir`, `tmpDir`, `tempDir`, or `root`).
- `runCli(args, { cwd, env })` accepts an argv array and execution options, returning stdout/stderr and an exit code (or an equivalent result object).
- `startDaemon({ dir, cwd, configPath, env })` is the one-argument form; a positional `(dir, configPath, env)` form is selected when its declared arity is greater than one.
- `stopDaemon` accepts the analogous options object or positional directory/environment/daemon arguments.
- `new ProtocolSocket(dir, env)` creates a socket client; if it exposes `connect()`, the harness awaits it.
- `runToCompletion(socket, prompt, options?)` drives a run and returns (or throws with) its event stream, run ID, and exit status. The cancellation test also checks `sessions --json` and socket run-ID properties if the helper does not invoke the optional `onRunId` callback.
- `writeConfig` and `writePolicy` are called on a best-effort compatibility basis; the harness then writes the exact TOML contents itself so sandbox invariants do not depend on undocumented helper defaults.

These signatures must be compared with the actual `helpers.ts` when the package is integrated into the repository. In particular, if `ProtocolSocket` does not expose the active run ID through its completion callback, session list, or instance properties, the existing helper needs a start-run callback with the signature `runToCompletion(socket, prompt, { onRunId?: (runId: string) => void, onEvent?: (event: unknown) => void })` or an equivalent `startRun` helper. No product source or shared helper implementation has been modified here.

## Deliberate implementation choices and limits

- Scenario files include a `files` map and `outside_path` field as test-fixture metadata in addition to the turn schema. The provider server ignores these metadata fields; the harness uses them to create inputs and prove non-existence outside the allowed root.
- Usage maps scenario `input_tokens` / `output_tokens` to OpenAI-compatible `prompt_tokens` / `completion_tokens`; `reasoning_tokens` is placed in `completion_tokens_details.reasoning_tokens`. A turn with no usage produces no usage chunk.
- Scenario 10 has one JSON fixture for the HTTP 429 case. Its second test changes the active turn through `POST /__scenario` to exercise `close_mid_stream` independently.
- The server and tests use only Node built-ins plus the repository's existing test framework/helpers. No npm package was added.
- The uploaded task contains no daemon binary, repository config, `helpers.ts`, or dependency manifest. Consequently the package structure and JSON fixtures can be validated here, but an end-to-end TypeScript compile and live daemon run cannot be truthfully claimed until integrated into that repository.
