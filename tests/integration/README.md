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

`just integration-live` (alias `just live`) runs the S12 smoke against a real OpenRouter `:free` model through the D25 one-shot:
happy path with real usage counters, plus token and cost spend caps over a real tool-call turn.
It requires `INNERVATE_PROVIDER_KEY`; without it the recipe prints
`live smoke skipped: INNERVATE_PROVIDER_KEY not set` and exits 0. `INNERVATE_LIVE_MODEL` selects
another `:free` model (default `google/gemma-4-26b-a4b-it:free`). `INNERVATE_LIVE_RETRY_BUDGET_MS`
sets the bounded retry budget for upstream rate limits (default 60 s; 0 = fail on the first 429) —
the free pool's shared upstream intermittently returns 429. The suite lives in
`src/live/` under `vitest.live.config.ts` and is excluded from the default config, so it never
runs in `just integration` or CI (R30).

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
