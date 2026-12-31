# innervate integration tests

A black-box Vitest suite for the compiled `innervate` binary. It spawns the binary as
subprocesses, speaks the versioned socket protocol directly where needed, and checks exit
codes, event order, terminal state and process-group behaviour. It never imports application
source code and never drives a live model.

## Requirements

- Node.js 20 or later
- pnpm (the repository's package manager)
- A compiled `innervate` binary

## Run

From this directory:

```sh
pnpm install
INNERVATE_BIN=/absolute/path/to/innervate pnpm test
```

From the repository root, `just integration` builds the binary once and runs this suite
(`pnpm --dir tests/integration install` once first).

### Opt-in live provider smoke

`just integration-live` runs the S12 smoke against a real provider endpoint through the D25
one-shot: happy path with real usage counters, plus token and cost spend caps over a real
tool-call turn. Nothing provider-specific is hardcoded — the vars come from
`integration-live.env` in the repo root (git-ignored; copy `integration-live.env.example`) or
from the shell:

| Var | Meaning |
|---|---|
| `INNERVATE_LIVE_PROVIDER` | `deepseek` (default) or `openrouter` — selects the explicit endpoint/model/effort defaults in the env file |
| `INNERVATE_PROVIDER_KEY` | provider API key (handed to the binary as the same env var) |
| `INNERVATE_LIVE_MODEL` | **required** — full genai model id with adapter namespace (e.g. `deepseek::deepseek-flash`, `open_router::meta-llama/llama-3.1-8b-instruct`) |
| `INNERVATE_LIVE_EFFORT` | **required** — `provider_effort` (`off` in the file's defaults) |
| `INNERVATE_LIVE_BASE_URL` | **required** — the provider endpoint (e.g. `https://api.deepseek.com/v1/`, `https://openrouter.ai/api/v1/`) |
| `INNERVATE_LIVE_RETRY_BUDGET_MS` | bounded wait for a recoverable provider limit (default 0 = fail at once) |

Nothing is optional-with-a-hidden-default: the suite writes all three settings into its sandbox
config and fails naming the missing variable. Without the key the recipe prints
`live smoke skipped: INNERVATE_PROVIDER_KEY not set` and exits 0. The suite lives in `src/live/` under
`vitest.live.config.ts` and is excluded from the default config, so it never runs in
`just integration` or CI (R30).

`INNERVATE_BIN` is required. If it is omitted, the suite fails with a direct, actionable
message. The binary path must be absolute.

The feature-split suite (`src/feature-split.test.ts`) also drives a **no-demo** binary — built
with `--features cli` and without `demo` — via `INNERVATE_NODEMO_BIN`. Those checks skip when the
variable is unset; the gate is expected to build that third binary and pass the path. The
engine-only library build (`--no-default-features`) is a compile-time check, not a binary test.

Type-check the suite with:

```sh
npx tsc --noEmit
```

## Isolation and safety

Each test creates its own temp root and its own `XDG_RUNTIME_DIR` (isolating the control
socket and keeping socket paths short). Daemons are started per test and killed in a
`finally`/`afterAll` cleanup. Readiness is established by a socket handshake, never `sleep`.
Tests assert protocol event order and terminal state, never timings; the only bounded polls
are for process reaping (a liveness property, not an event-ordering assertion).

## What the suite covers

- **CLI surface (R1)** — help/version, the exit-code table (usage 2, config 3, not-running 4,
  policy-denied 5, approval 6, tool-failure 7, cancelled 8), missing prompt, bad config.
- **Daemon (R2/R3/R4)** — start, second-start refusal, stale-socket reclaim, symlink refusal,
  clean shutdown unlinks the socket.
- **Run + streaming (R24)** — stdout/stderr separation, `--json` NDJSON with `schema_version`,
  `capability_missing` vs `policy_denied` vs `approval_required`, redaction.
- **Protocol (R5/R6)** — version negotiation (`unsupported_version`), oversized-frame
  rejection, `runs.attach` reconnect (mid-run and finished), `run_not_found`.
- **Approvals (R20)** — approved / denied / expired / client-gone, all fail closed.
- **Process groups (R16)** — cancelling a run kills the whole process group (grandchild dies);
  `stop` reaps in-flight runs.
- **Strict configuration (D27)** — unknown/misspelled keys in config, `[limits]`, `[[expert]]`,
  `[pricing]` and the policy profile exit 3 naming the key.
- **One-shot `-p` (D25)** — one prompt with no daemon/socket, human and `--json` rendering,
  terminal exit-code propagation through the host config.
- **Feature split (D26)** — the no-demo build publishes no demo tools and no scripted TOOL
  mode while its TEXT path still works (`INNERVATE_NODEMO_BIN`).

## Note-03 provider

The runtime under test uses a deterministic demo provider and a demo tool catalogue
(`echo`, `secret`, `slow`, `spawn`) — the note-03 stand-in for the real `genai` adapter and
tool set. The demo prompt grammar is:

| Prompt | Behaviour |
| --- | --- |
| `TEXT <s>` | one `text_delta` of `<s>`, then `run_finished` |
| `TOOL <name> <json>` | one tool call to `<name>` with `<json>`, then (after the tool result) `text_delta("done")` and `run_finished` |
| anything else | `text_delta("demo")`, then `run_finished` |
