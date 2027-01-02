# Reference

Detailed surface reference for `innervate-rs`: the CLI, the runtime and wire protocol, configuration,
the demo milestone surface, the tree, dependencies and exit codes. The summary and the working
commands live in `README.md`; the design is `docs/proposal.md`.

## CLI surface

The single binary is both the runtime and the client (R2). `-h`/`--help` and `--version` always
work; every action is reachable from the CLI.

| Command | What it does |
|---|---|
| `innervate run [PROMPT]` | Run a prompt (the primary command — also the default when no subcommand is given). Prompt from the positional argument, `--prompt`, or stdin; a run with no prompt is a usage error, never a hang. Takes `--session` (D30), `--system-prompt` (D40), and `--model`/`--provider`/`--effort` (D29) and forwards them to `runs.start`. |
| `innervate start` (`-s`, `--start`) | Run the runtime in the foreground (the daemon). Canonical spelling is `start`; `--start` is a hidden alias. Accepts the config mirror flags (D31). |
| `innervate stop` | Shut the runtime down, cancelling in-flight runs. |
| `innervate cancel <run_id>` | Cancel one run (distinct from `stop`: same event outcome, smaller blast radius). |
| `innervate status` | Show the runtime status: instance id, **socket path**, protocol version, confinement, module roster, runs. A client also prints `target instance <id> at <socket>` on stderr before its result (D19) — two runtimes are never ambiguous. |
| `innervate tools [--policy-profile <path>]` | List the tool catalogue: the full registered set, or — with a profile — exactly the tools that profile's `allowed_tools` would let a run use (R12/R13). An unreadable profile is a typed error, never a silent full catalogue. |
| `innervate sessions` | List the runs the daemon knows, plus the runs its session store recorded (with `session_store = "file"` they survive a restart). |
| `innervate replay <run_id>` | Re-emit a recorded run's session entries as events, in the order they were appended — no provider, no tools, no clock (R26). |
| `innervate config init [--path <path>] [--force]` | Write a valid, fully commented example config (D31). Creates parent directories; refuses to overwrite an existing file without `--force` (exit 3); prints the path. |
| `innervate config validate [--config <path>]` | Load and validate the resolved config strictly (D31): file + env + any CLI mirror flags. A missing file is an error (exit 3); valid prints `config ok: <path>` with warnings on stderr; invalid exits 3 naming the offending key/model/path. |
| `innervate mcp serve [--config <path>] [--policy-profile <path>]` | Publish the registered tool catalogue as a stdio MCP server (needs the `mcp` feature; D28). `tools/list` mirrors `tools [--policy-profile]`; `tools/call` runs through policy, the real supervisors and the transform with no daemon, socket or run loop. |

Read commands (`status`, `tools`, `sessions`, `replay`) and `run` take `--json`. `run --json` emits NDJSON —
one event or result per line, `schema_version` in every envelope — and never interleaves with human
rendering. Human mode puts the rendered result on stdout and progress on stderr; stdout stays
pipeable.

`--config <PATH>` is a **global** flag: `start --config <path>` and `-p --config <path>` load that
file instead of the XDG default (also `mcp serve --config <path>`). `run` and the other client
commands never read a config file themselves — the daemon owns the configuration for those
commands.

**Per-run selection (D29).** `run` (and the bare-prompt form) accept per-run overrides:

| Flag | Effect |
|---|---|
| `--model <MODEL>` | Override the model for this run. The loop records it in `provider_selected` and prices usage against it. |
| `--provider <PROVIDER>` | Override the provider for this run; **requires `--model`** (without it: usage error, exit 2). An unknown provider fails the run closed with `capability_missing` (exit 7). |
| `--effort <EFFORT>` | Override the reasoning effort: `off`, `minimal`, `low`, `medium`, `high`, `xhigh` or `max` (case-insensitive). An unknown word is a usage error naming the valid words (exit 2). |
| `--fallback-model <MODEL>` | Per-run ordered fallback chain (D33): after a provider turn fails before any answer the run advances to the next model and retries the same turn. Repeatable; order is significant. |

The config's `provider_effort` is the boot default; on `run` a per-run `--effort` overrides it. The
daemon applies its boot default when `runs.start` omits `effort`. An absent effort sends no
`reasoning_effort` to the provider (the provider default). `run` forwards optional `model`,
`provider`, `effort` and `fallback_models` (`[String]`) in `runs.start` params.

**Config mirrors (D31).** Every config option has a CLI flag, resolved as the highest config layer
(`CLI > env > file > default`) on the commands that load config: `start`, `-p` and
`config validate`. On these surfaces `--provider`/`--model`/`--effort` are config mirrors too —
`--provider genai` alone is legal (the model comes from `--model` or the file), and with no config
file at all `innervate -p --provider genai --model open_router::<vendor>/<model>:free "…"` works.
A mirror flag before a client subcommand (e.g. `innervate --max-turns 1 status`) is a usage error
(exit 2) — it is never silently ignored.

| Flag | Config key |
|---|---|
| `--provider <demo|genai>` | `provider` |
| `--model <MODEL>` | `provider_model_id` |
| `--fallback-model <MODEL>` | `provider_fallback_models` (repeatable; the flags replace the file's list) |
| `--provider-base-url <URL>` | `provider_base_url` |
| `--effort <EFFORT>` | `provider_effort` |
| `--policy-profile <PATH>` | `policy_profile_path` |
| `--session-store <memory|file>` | `session_store` |
| `--confinement <off|landlock>` | `confinement` |
| `--context-policy <prune|none>` | `context_policy` (D38) |
| `--context-window <JSON>` | `[context_windows]` (D38; repeatable `{provider, model, tokens}`; replaces the whole table) |
| `--max-turns`, `--max-tool-calls`, `--max-outstanding-calls`, `--approval-wait-ms`, `--run-deadline-ms`, `--tool-deadline-ms`, `--provider-retry-budget-ms`, `--max-total-tokens`, `--max-cost-micros`, `--max-bytes-in`, `--max-bytes-out`, `--max-subprocess-cpu-ms`, `--max-subprocess-memory-bytes` | the matching `[limits]` key |

Structured options take one JSON object per repeated flag, with the same keys as the TOML table;
a repeated set **replaces** the file's whole block for that option. Malformed JSON, an unknown
field or a missing required field is a usage error (exit 2) naming the flag; a duplicate key
(provider+model, expert name, mcp server name) is a config error (exit 3):

```sh
# --price → {provider, model, input?, output?, cache_read?, cache_write?}
# --context-window → {provider, model, tokens}
# --expert → one [[expert]] table
# --mcp-server → {name, command, args?}   (only with the `mcp` feature)
innervate -p --provider genai --model open_router::<vendor>/<model>:free \
  --provider-base-url https://openrouter.ai/api/v1/ \
  --price '{"provider":"genai","model":"open_router::<vendor>/<model>:free","input":0,"output":0}' \
  --max-turns 10 "Explain the diff"
```

**Conversation sessions (D30).** `-p` (and the bare-prompt form) and `run` accept
`--session <id>` to continue a named transcript across runs (see Conversation sessions below).
The id must be 1–128 characters from `[A-Za-z0-9._-]` and must not start with `.`; a malformed id
is a client-side usage error (exit **2**) and writes nothing. A one-shot (`-p`) with `--session`
requires `session_store = "file"` — a memory store cannot continue across process invocations, so
the combination is a config error (exit **3**). The daemon accepts `--session` on either store
(memory lasts for the daemon's lifetime), and `run` forwards an optional `session_id` in
`runs.start`. Model/effort overrides stay per run: they are never sticky across a session.

`run` also takes the approval flags (mutually exclusive, both explicit host choices):

| Flag | Effect |
|---|---|
| `--non-interactive` | Never ask. A call the policy gates fails the run closed with `approval_required` (exit 6). |
| `--auto-approve` | Answer every approval `auto_approved` — an auditable host decision recorded in the session log, not a silent default. |

With neither flag, `run` asks on the terminal — and only when stdin really is one. Piped input,
`--json` and a non-interactive session all take the fail-closed path instead of reading prompt
text out of a pipe (R1/R20).

## Runtime and protocol

- **Single instance (R4/D1).** `start` binds the control socket first: a live listener → an
  explanatory error, a stale socket → verified-then-reclaimed (connect, check path type/ownership,
  then unlink), a clean exit → unlink. It also holds an advisory `flock` on a lock file for its
  lifetime (never a PID file).
- **Socket (R3).** `$XDG_RUNTIME_DIR/innervate/v1/control.sock` when `XDG_RUNTIME_DIR` is set, else
  a `0700` directory under `$TMPDIR` keyed by the effective uid. The directory is verified to be
  owned by the current user and not a symlink before use; the socket is `0600` in a `0700` dir. A
  too-long socket path is refused with an `ENAMETOOLONG`-shaped error rather than truncated.
- **Framing (R3).** Length-prefixed frames with a hard maximum; an oversized length is rejected
  before any buffer of that size is allocated.
- **Handshake (R6).** Negotiates protocol version, instance id, features and max frame at connect.
  A protocol version mismatch returns `unsupported_version`.
- **Requests (R5).** `runs.start { prompt, model?, provider?, effort?, session_id?,
  system_prompt?, fallback_models? }` (the optional additive D29/D30/D33/D40 fields; a malformed
  `effort`, `session_id`, `system_prompt` or `fallback_models` is a protocol error naming the field), `runs.attach { run_id, from_seq }`, `runs.cancel`,
  `runtime.stop`, `runtime.status`, `tools.list`, `sessions.list`, `approval.respond
  { run_id, call_id, token, outcome }`. Every run event carries the per-run `seq`; `runs.attach`
  replays from `from_seq` so a client resumes mid-run or receives the terminal snapshot. An
  unknown run id returns `run_not_found` (a protocol code, not one of R5's nine machine codes).
  The daemon allows **one active run per session**: a `runs.start` for a `session_id` that is
  already live fails closed with `session_busy` (a protocol code) and starts no second run; the
  slot is released on the live run's terminal event (`run_finished`, `run_failed` or
  `run_cancelled`).
- **Approvals (R20).** `ApprovalRequired` goes out, an `approval.respond` comes in, keyed by run id
  + call id + token. The request carries the tool, the **canonical** resource, the effect class and
  the policy's reason, so a human decides on the object the policy authorised rather than on the
  model's spelling. Outcomes are `approved`, `approved_for_run`, `auto_approved` and `denied`; a
  late/duplicate response is ignored deterministically (`accepted: false`), and a client that is
  not allowed to answer sends nothing. A timeout or a client disconnect while a run awaits approval
  is fail closed (the run fails with `approval_required`, never an implicit yes).

  The client's terminal answer is `y` (allow), `a` (allow for the rest of this run — the client
  keeps the standing answer for the same tool + resource and answers later requests
  `approved_for_run`; the daemon still asks) or `n` (deny). An unrecognised line re-prompts once and
  then denies; the prompt prints the remaining `approval_wait_ms` budget and sends nothing if it
  runs out. A run that ends in a denial exits **5** (`policy_denied`); a run the client could not
  ask about exits **6** (`approval_required`). The resolution is recorded per call in the session
  log (`SessionEntryKind::ApprovalResolved`), including `AutoApproved` and `Expired`.

- **Module roster (D17).** `runtime.status` carries `modules: [{ "name": "fs", "healthy": true },
  …]` beside the existing keys: every registered contract, in boot's declaration order, with
  `healthy: false` meaning *this module is its null object* — it failed to construct, or it
  panicked and was retired. `start` logs what boot could not construct (a `warn` line per module
  through the diagnostics contract, stderr only), and the daemon serves regardless.

- **Startup lifecycle (JigsawFlow §3.3/§5).** `construct → register → run`, with lazy
  initialisation: `main` loads `AppConfig` **once**, `boot` builds every collaborator in memory
  and registers it (no `get`, no file system, no socket), and each side-effecting component
  performs its own setup on first access — the file session store verifies/creates its `0700`
  directory on the first append, the fs facade creates its run-scoped temp root on its first call.
  The one **explicit pre-run step** is `commands::start::prepare_with_config`: it takes the loaded
  config, loads the policy and applies Landlock before the tokio runtime exists (ordering is
  load-bearing there, R15/D12 — nothing else needs a blanket `init()`).

The transport is behind the `Transport` contract, so socket specifics never reach command handlers.

## Configuration

`start` reads `$XDG_CONFIG_HOME/innervate/config.toml` (or `~/.config/innervate/config.toml`), or a
path given with `--config`. Precedence is CLI flag > env > file > default. Credentials are **never**
in the file (R21): a real provider's key is read from the environment (`INNERVATE_PROVIDER_KEY`) by
the component that needs it.

**Consistency (D31/D34).** `start` and `config validate` refuse a config that `start` could not
boot with: `provider = "genai"` without `provider_model_id` (no silent demo fallback) or without
`provider_base_url` (the endpoint is explicit — there is no implicit adapter default), a
present-but-empty string setting (`provider_base_url = ""`, `policy_profile_path = ""`, an empty
fallback entry) — empty is an error, never "not set" —
`provider = "demo"` with a `provider_model_id`, an empty/duplicate/primary-repeating entry in
`provider_fallback_models`, a non-empty `provider_fallback_models` with `provider = "demo"`,
`max_outstanding_calls = 0`, a zero/empty-key `context_windows` entry, a pricing gap for a model when `max_cost_micros` is set, a
strict-schema violation, or a broken/empty-boundary policy reference — all exit 3 naming the
offending key/model/path. A missing `INNERVATE_PROVIDER_KEY`
for a real provider is a warning at `config validate` time; `start` still refuses it.

**`config` subcommand (D31).** `innervate config init [--path <path>] [--force]` writes a valid,
fully commented example covering every option to `--path` or the XDG default, creating parents and
refusing to overwrite without `--force` (exit 3). `innervate config validate [--config <path>]`
loads the file strictly (a missing file is an error), merges env + any CLI mirror flags, runs the
consistency checks, and prints `config ok: <path>` (exit 0) with warnings on stderr, or exits 3.
Both honour `--json` (the standard result envelope; validate carries `{valid, path, warnings}`).

```toml
# innervate/config.toml — all fields optional
provider = "demo"                    # "demo" (default) or "genai" (needs the feature, see below)
provider_model_id = "claude-sonnet"  # a real model id requires INNERVATE_PROVIDER_KEY in the env
provider_fallback_models = []      # ordered fallback chain (D33): model ids, no duplicates, never the primary
provider_base_url = "https://api.deepseek.com/v1/"  # required when provider = "genai"; INNERVATE_PROVIDER_BASE_URL overrides
provider_effort = "medium"           # boot default effort: off|minimal|low|medium|high|xhigh|max (D29)
policy_profile_path = "/path/to/policy.toml"
session_store = "memory"             # "memory" (default) or "file" — see Session storage (R26)
confinement = "off"                  # "off" (default) or "landlock"; INNERVATE_CONFINEMENT overrides
context_policy = "prune"             # "prune" (default) or "none" (D38)

# [context_windows."genai"."openai::gpt-5"]   # declared per-model context window in tokens (D38)
# tokens = 128000

[limits]
max_turns = 20
max_tool_calls = 40
max_outstanding_calls = 4          # tool calls in flight at once; 1 = serial, 0 is refused
approval_wait_ms = 60000
run_deadline_ms = 300000
tool_deadline_ms = 30000
provider_retry_budget_ms = 0       # cumulative provider-limit wait per run; 0 = never wait (D23)
max_total_tokens = 100000         # cumulative input + output + reasoning tokens per run (D24)
max_cost_micros = 5000000         # cumulative cost cap in integer micro-units (D24)

# [pricing."genai"."openai::gpt-5"]   # integer micro-units per million tokens (D24)
# input = 1250000
# output = 10000000
# cache_read = 125000
# cache_write = 0
```

`provider_effort` is the boot default reasoning effort (D29): one of `off`, `minimal`, `low`,
`medium`, `high`, `xhigh`, `max`. An invalid word is a config error naming the offending value
(exit 3). It applies to every run and one-shot unless a per-run `--effort` (or `runs.start`
`effort`) overrides it; `provider_model_id`/`provider_base_url` stay the boot model and endpoint.

`provider_retry_budget_ms` is the cumulative wait budget a run may spend on recoverable provider
limits (D23/S8). The default `0` surfaces a provider limit as `provider_limited` (exit 10) without
sleeping; when the host grants a budget, a recoverable limit inside the remaining budget emits a
`provider_limited` run event and session entry, waits the provider's `Retry-After` (or
`retry-after-ms`, falling back to 1000 ms), and retries the same turn. An unrecoverable refusal
(e.g. a 402 for insufficient credits) is never retried; a wait larger than the remaining budget
terminates as `provider_limited` without sleeping.

`provider_fallback_models` is the ordered model fallback chain (D33): a list of complete model
ids (namespace included), no duplicates, never repeating `provider_model_id`, refused with
`provider = "demo"`. When a provider turn fails **before the adapter yields any neutral event**
(a 429/402 limit, an HTTP 4xx/5xx, a connect/stream-open failure) and a chain model remains, the
loop advances to the next model and retries the **same turn** immediately — no wait is consumed,
`turns` is not incremented, and the retry budget is untouched. Each switch emits a
`provider_fallback { from, to, reason }` run event and session entry (`reason` is the D23 limit
reason — `rate_limited`, `in_flight_budget_exhausted` or `insufficient_credits` — or
`provider_error` for a non-limit failure), and usage pricing from then on uses the new model. The
D23 wait/terminal applies **only on the last model** (no fallback remains); each model is tried at
most once per turn, and the chain never resets. Tool/policy/approval/cancel/budget errors never
fall back, and a mid-stream in-band provider error keeps the existing `internal` terminal. The
per-run `--fallback-model` (forwarded as `runs.start.fallback_models`) replaces the daemon's
config chain for that run; on `start`/`-p`/`config validate` it is a config mirror that replaces
the file's list.

`max_total_tokens` and `max_cost_micros` are the host-side spend caps (D24/S9). They are enforced at
the turn boundary against provider-reported usage, before the next provider request; a turn already
in flight may overshoot and the final-answer turn finishes normally even if its own usage crosses a
cap. Token total is `input_tokens + output_tokens + reasoning_tokens`; cost is
`Σ ceil(tokens_class × rate_class / 1_000_000)` in integer micro-units using the host-owned
`[pricing."<provider>"."<model>"]` table (`input`, `output`, `cache_read`, `cache_write`; omitted =
0). A spent cap fails as `budget_exceeded` (exit 9) with detail `{ cap, limit, used, usage }` and a
`spend_limit` session entry; missing or incomplete usage under a set cap fails closed as
`budget_unenforceable` (exit 9). When `max_cost_micros` is set, every model the config can call —
the boot model, each `provider_fallback_models` chain model and each `[[expert]]` model — must have
a pricing entry or startup refuses (exit 3).

`max_outstanding_calls` bounds the run loop's parallel fan-out (R23/D15). A multi-call model
message is admitted as a **batch** — every call is canonicalised, authorised and (if gated)
approved before the first one executes — then executed in waves: consecutive read-only,
idempotent calls may overlap up to the cap, while a write or destructive call always runs alone.
Results are committed in the declared order whatever the completion order, so the event and
session sequences do not depend on the cap. The default is `4`; `1` keeps execution serial; `0`
is a configuration error, never a silent choice.

`provider_base_url` is the endpoint the `genai` adapter calls: required for `provider = "genai"`
(D34 — the adapter's built-in vendor endpoint is not an implicit fallback), e.g. OpenRouter
`https://openrouter.ai/api/v1/`, DeepSeek `https://api.deepseek.com/v1/`, or a local model server
(Ollama, llama.cpp, vLLM, LM Studio) speaking the OpenAI-compatible protocol; auth and model
resolution keep their normal behaviour (D20). It is a product setting, not a test hook; the
agentic-loop suite in
`tests/integration` uses it to drive the real adapter against a scripted local server.

### Context window, policy and system prompt (D38/D39/D40)

A per-model context window is declared in host config (`[context_windows."<provider>"."<model>"]`
with `tokens = <n>`); the CLI mirror is `--context-window '{provider,model,tokens}'` (repeatable,
replaces the file's table). `context_policy` (`prune`, default, or `none`; mirror
`--context-policy`) selects the engine policy. Before every provider request the loop invokes the
policy seam (`ContextPolicy`) on the outgoing copy of the message list: the engine default prunes
the oldest tool-result payloads first (replacing the payload with `{"pruned": true}` while keeping
the call id and the assistant's tool-call decision; system/user/assistant messages are untouched),
the `none` policy prunes nothing, and a crate-level host policy (`RunRequest.context_policy_hook`)
wins over the configured engine policy when present. The token estimate is deterministic —
`ceil(bytes / 4)` over the neutral message content, message framing included — so pruning
decisions replay exactly.

Each application is recorded as a `context_policy` session entry (`policy`, `window_tokens`,
`estimated_tokens_in`, `estimated_tokens_out`, `removed_tool_results`, `removed_messages`). When
the estimated request still exceeds the declared window after the policy ran, the run terminates
**before any provider request** with `context_window_exceeded` (exit **11**, detail carries the
window, estimate, policy, provider and model) — never a provider-side `internal`.

Each completed provider turn appends a `turn_usage` session entry (`turn`, `provider`, `model`,
the OTel GenAI-shaped provider counters `input_tokens`/`output_tokens`/`reasoning_tokens`/
`cache_read_tokens`/`cache_write_tokens`, plus `cost_micros` when the effective model has a pricing
entry), so `replay` alone reconstructs per-turn usage, cache-hit ratio and fallback cost; the
cumulative `outcome` totals and live `usage_updated` event are unchanged (D39).

The system prompt is a **per-run field** (`--system-prompt` on `run`/`-p`/the bare prompt, the
`system_prompt` field on `RunRequest`, `runs.start.system_prompt`), or a `Message::system` in the
request; the loop places exactly one System message at the front of each provider request and
never writes it to the stored conversation transcript. A continued session contributes conversation
messages only; a legacy transcript that still carries System messages has them stripped and is
normalised on the next write (D40).

### Experts (`[[expert]]`, D10/R31)

Each `[[expert]]` table publishes one **`expert.<name>`** tool: a reasoning-only query that is
**one `ModelRequest` with an empty tool catalogue** on the profile's provider/model. It has no
filesystem, process, git or network authority, cannot consult another expert (depth is one by
construction), and keeps nothing between calls — every call is re-briefed from its arguments. The
parent authorises it like any other tool (`allowed_tools` gates the `expert.<name>` name), supplies
all material, and receives only the capped answer. Expert profiles are **file-only**: there is no
CLI flag and no environment override.

```toml
# innervate/config.toml — every key of one [[expert]] table
[[expert]]
name = "review"                    # [a-z0-9-]+; the tool is published as `expert.review`
charter = "Review a patch for correctness"   # what it is for; published first
not_for = "reading files; use fs.read"       # required “when not to use” clause
system_prompt = "You review code."           # the expert's system message
provider = "genai"                 # the provider the request selects (must be registered)
model = "cheap-model"              # the model id on that provider
max_material_bytes = 32768         # default 32 KiB; a larger `material` is refused, never cut
max_output_bytes = 4096            # default 4 KiB; a longer answer is cut and flagged `truncated`
timeout_ms = 60000                 # default 60 s; the deadline for the whole expert call
```

The published description is exactly `"<charter>\n\nNot for: <not_for>"`, so the token-economy
rule (a model asked for bytes that `fs.read` could return is a loss) is part of the config shape
rather than good intentions. A missing charter, `not_for`, prompt, provider or model, a bad name, a
zero cap or a duplicated name refuses startup with an `internal` error naming the expert. The tool
declares `read_only` with `external_network`, `credential_bearing` and `idempotent: false` (a model
call is not retry-safe), and its provider usage is rolled into the run's `usage` totals (D16).

### MCP servers (`[[mcp_server]]`, `mcp` feature, D28)

With the optional **`mcp`** Cargo feature, `config.toml` may configure external MCP stdio servers
whose advertised tools are imported as normal innervate tools. Without the feature the key is
unknown and strict config refuses it (D27, fail closed).

```toml
[[mcp_server]]
name = "docs"                        # [a-z0-9-]+; catalogue prefix: mcp.docs.<tool>
command = "/usr/bin/node"            # argv[0], spawned directly — never through a shell
args = ["/srv/mcp/docs-server.mjs"]  # optional, default []
```

Every table is validated at load: a malformed name, empty command, NUL byte or duplicate name
refuses startup with a config error naming the server. At boot the adapter spawns each server
with a scrubbed environment (daemon internals and credential-shaped variables removed), performs
the MCP `initialize` + `tools/list` handshake, and registers each advertised tool as
`mcp.<server>.<tool>` with the MCP description and `inputSchema`. Imported tools declare the
conservative effect (`write`, external network, not idempotent) and are gated by policy by name
like any other tool. A call sends MCP `tools/call`; a successful result is
`{"content": [<MCP content items verbatim>]}`, and an MCP `isError` result is a typed
`tool_failed` with detail `{"kind": "mcp_tool_error"}`. A server that fails to start, fails to
list or dies is logged through the diagnostics contract and contributes no tools (D17 — never a
daemon crash); the adapter owns every child process and kills/reaps it on shutdown.

`innervate mcp serve` is the export side: it speaks line-delimited JSON-RPC MCP over stdio,
listing the registered catalogue filtered by `--policy-profile` (or the config's
`policy_profile_path`), and runs each `tools/call` through canonicalisation, the host policy,
the real tool and the transform. Success returns the transformed JSON as MCP text content;
failures return `isError: true` with the innervate error code (`policy_denied`, `tool_failed`, …)
in the text. An approval-gated call fails closed as `approval_required`. It starts no daemon,
no socket and no run loop.

The policy profile (referenced above) is the host-owned, immutable-for-the-run snapshot (R13):

```toml
# policy.toml — all fields optional
read_only = false                    # true denies every non-read-only tool
allowed_tools = ["fs.read", "fs.list"]   # absent = all registered tools allowed
require_approval = false
network_allowed = false
credentials_allowed = false

# Resource rules for the `fs.*` tools (R13/R15). Absolute paths only: a relative root never
# matches a canonical resource, so it denies (fail closed).
allowed_roots = ["/srv/work"]        # absent = no resource rule
max_read_bytes = 262144              # a larger read fails with `read_cap_exceeded`
max_write_bytes = 262144             # a larger write fails with `write_cap_exceeded`
max_list_entries = 200               # default 1000 when unset
follow_symlinks = false              # default false: a symlink component is refused

# Process rules for `process.run` / `git.read` (R16/R23). The allow-list is the authority for
# which executables may ever run; absent = none (fail closed).
allowed_executables = ["cargo", "git"]   # bare names or absolute paths
max_output_bytes = 65536             # per stream (stdout and stderr separately); default 64 KiB
process_timeout_ms = 30000           # the supervisor's own deadline; default 30 s

# Egress rules for `http.get` (R18). The address decision is made at connect time; these fields
# only say whether the tool may be used and which hosts it may name.
allowed_hosts = ["docs.example.com"] # exact, case-insensitive, no wildcards; absent = no host rule
allow_plaintext_http = false         # default false: https only
max_response_bytes = 65536           # body cap; a larger body is cut and flagged `truncated`
network_timeout_ms = 15000           # the transfer's own deadline; default 15 s

# Kernel boundary (R15). `require_confinement = true` demands Landlock and refuses to start when
# the kernel cannot provide it; it also requires `allowed_roots` — confinement without a boundary
# is refused, never widened to "everything".
require_confinement = false
```

The rules are applied in the loop **before** the tool runs: the resource path is canonicalised
against the run's base directory, a `..` that escapes it is refused, then the snapshot decides
(`policy_denied` is a different outcome from a tool failure, R5/R20).

## Session storage and replay (R26)

A run's audit log is an append-only list of **entries**, never a flattened prompt: input and
assistant messages, the provider/model selection, the policy snapshot the run authorised against,
tool calls, each policy decision and its approval resolution, the **transformed** tool result (the
raw output never enters the log, R15), provider-limit waits, provider-fallback switches (D33),
context-policy applications and per-turn usage (D38/D39), and the outcome with usage. The contract is one trait —
`Session::append` / `Session::entries` — and a store that opens a log per run
(`SessionStore::open` / `recorded` / `replay`). Memory is the default; it keeps one log for the
embedder's lifetime and nothing on disk.

`session_store = "file"` swaps in the facade's NDJSON store:

- **Layout.** `$XDG_STATE_HOME/innervate/sessions/<run_id>.ndjson`, falling back to
  `~/.local/state/innervate/sessions/`. The directory is `0700`, each log `0600`, both created
  with the mode (`create_new` + `mode(0o600)` for the file, so it is never briefly world-readable).
  A run id is validated against `[A-Za-z0-9._-]` before it becomes a filename — no user string is
  ever concatenated into a path.
- **One line per entry.** The enum is internally tagged, so a record reads
  `{"timestamp_ms":…,"kind":"tool_result","call_id":"c1","output":{…}}`.
- **Durability policy: no `fsync` per entry.** Each append is one `write_all` of a complete
  newline-terminated line, so records never interleave; the page cache is the boundary and a clean
  process exit (or `stop`) flushes it. A crash can therefore lose the tail. The reader tolerates
  exactly that case — a final line without its newline is dropped — while `replay` refuses a log
  with a hole in the middle (`session_corrupt`) instead of silently reporting a shorter run.
- **Refusal, not exposure (R21).** The store refuses a directory it cannot make `0700`, one that
  is a symlink, is not a directory, or is owned by another uid. Because nothing is written through
  it, the log holds only what the contract defines; no credential, environment value or raw tool
  output is ever written. The check is **lazy**: construction only resolves the path (boot does no
  file-system work), and the verification runs on a run's first append — before the first record
  is opened — so nothing is ever written into a directory that failed it. A refusal is reported on
  stderr once per run and the entries stay in memory (`entries()` still returns them, `replay`
  answers `session_not_recorded`); the daemon keeps serving.
- **`sessions` after a restart.** `sessions.list` is the union of the live registry (which is the
  only thing that knows a run is still going) and the store's recorded runs. A recorded run carries
  `state` derived from its last entry — `finished`, `cancelled`, or `incomplete` when no `Outcome`
  was recorded — plus the additive `entries`, `started_ms`, `updated_ms` and `storage` fields.
- **`replay <run_id>`.** Reads the log and prints one event envelope per entry, `seq` from 0,
  `run_id` and `schema_version` stamped like the live stream. `--json` emits those envelopes as
  NDJSON; human mode prints one line per entry (a `provider_selected` line shows the effort when the
  recorded selection carries one). **This reproduces the recorded event order and
  nothing else**: the log is the audit record, not a recording of the wire stream (no
  `text_delta` fragments, no timings, no interleaving), so replay is deterministic and honest
  about **not** reproducing real timing or races (R26). An unknown run is exit **1**
  (`session_not_recorded`); a malformed run id is exit **2**; neither panics.

## Conversation sessions (D30)

A conversation session is a named, ordered transcript of `Message`s that spans runs. The
provider protocol is stateless — every turn resends the full message history — so the transcript
is engine-owned: the contract is `ConversationStore` (`load(session_id)` / `save(session_id,
&[Message])`), with a process-memory implementation and a file facade. It is **separate from the
per-run audit log** (R26) and from the `sessions` command: the audit log is one append-only
record per run id, while a conversation is one transcript per session id that a run loads at
start and saves at a clean finish. `sessions` lists runs; there is no conversation listing
command.

- **Run-loop behaviour.** With `RunRequest.session_id = Some(id)`, the loop validates the id (an
  invalid id fails the run as `internal` with detail `{"kind":"session_invalid_id"}`), loads the
  stored transcript (a corrupt/unreadable one fails closed as `internal` with detail
  `{"kind":"conversation_unreadable"}`, never starting from a truncated history), prepends it to
  the request's messages, and runs normally. The audit log records that whole input list as
  today. On a clean final-answer branch — after appending the final assistant message and before
  emitting `run_finished` — the loop saves the extended transcript (history + tool calls/results
  + final answer). A save failure fails the run closed as `internal` with detail
  `{"kind":"conversation_save_failed"}`; failed and cancelled runs never save. A missing
  transcript is an empty one; `session_id: None` behaves exactly as a stateless run.
  Model/provider/effort selection is per run and never stored in the transcript (D29 × D30);
  the per-run system prompt is placed at the front of each provider request and never stored in
  the transcript, and a legacy transcript containing System messages is normalised on the next
  save (D40).
- **Durability follows `session_store`.** `session_store = "memory"` keeps transcripts for the
  process lifetime (the daemon accepts `--session` within its lifetime); `session_store = "file"`
  is durable. `-p --session` refuses a memory store as a config error (exit **3**).
- **Layout and privacy.** `$XDG_STATE_HOME/innervate/conversations/<id>.ndjson`, falling back to
  `~/.local/state/innervate/conversations/`; one `Message` per newline-terminated line. The
  directory is `0700` and each transcript `0600`; the id is validated before it becomes a
  filename, and a symlink, non-file or foreign-owned directory/transcript is refused (R21).
  Construction is lazy: boot does no file-system work, and `load` never creates a directory or
  file.
- **Atomic whole-transcript write.** `save` serialises every message, writes a private temp file
  in the same directory (`create_new` + `0600`) and renames it over the transcript, so a crash
  leaves either the previous or the new transcript, never a half-written mix. On read, a torn
  trailing line (no newline) is dropped; a hole in the middle is refused as a typed corrupt error
  (`conversation_corrupt`) rather than silently presenting a shorter conversation.
- **Not in scope:** transcript compaction/summarisation, conversation listing/management, and
  provider-side state handles.

## Provider and tools

The shipped default is still the deterministic **demo provider** — no key, no network, no provider
dependency in a plain engine build (`cargo build` with no features). The real **`genai` adapter**
sits behind the `provider-genai` feature — implied by `cli` (D32), so every CLI build carries it —
and is selected in config; the **demo tool catalogue** (`echo`, `secret`, `slow`, `spawn`) stays
registered beside the real tool families either way. The demo provider maps the prompt to a script:

| Prompt | Behaviour |
|---|---|
| `TEXT <s>` | one `text_delta` of `<s>`, then `run_finished` |
| `TOOL <name> <json>` | one tool call to `<name>`, then (after the result) `text_delta("done")` and `run_finished` |
| anything else | `text_delta("demo")`, then `run_finished` |

### MCP edge adapter (`--features mcp`)

The optional `mcp` feature compiles the MCP import/export adapter over `rmcp` (D28): configure
`[[mcp_server]]` tables to import external tools as `mcp.<server>.<tool>`, and run
`innervate mcp serve` to export the registered catalogue over stdio. The run loop, contracts and
domain remain MCP-free; imported tools are ordinary `Tool` implementations and export reuses the
same policy, supervisors and transform. See Configuration → MCP servers and the CLI table above.

### Real provider (`--features cli`, which implies `provider-genai`)

Build with the `cli` feature (which implies `provider-genai`, D32) and select the provider in
config:

```toml
provider = "genai"
provider_model_id = "open_router::<vendor>/<model>"
provider_base_url = "https://openrouter.ai/api/v1/"
```

`provider_model_id` is a genai **model id with its adapter namespace** — `openai::…`,
`open_router::…`, `deepseek::…`, `anthropic::…` (the namespace selects the wire adapter).
`provider_base_url` is required for `provider = "genai"` (D34); it names the endpoint and does not
select the adapter. A model string
without a namespace is routed by genai's name heuristics and, when nothing matches, falls back to
the **Ollama** adapter — so a bare `vendor/model` against a base URL fails (e.g. 404).

`INNERVATE_PROVIDER_KEY` is the only credential source (R21): it is read once at boot, moved into
the adapter's auth resolver and never enters the config file, an event, a tool description or a
log line. If the feature is not compiled, or `provider = "demo"`, or no model id is set, boot wires
the demo provider — the default stays unchanged.

The adapter maps `genai`'s stream onto the five neutral provider events and owns tool-call
accumulation (D6): fragments are concatenated per `call_id` and a call becomes dispatchable only at
the provider's turn/stop signal — a partial that happens to parse never dispatches (R22). Malformed
arguments at that boundary are a typed `tool_invalid_input`; a duplicate id with a conflicting name
fails closed. Usage counters stay `Option` (a counter the provider did not report is `null`, never
`0`) with the provider's own usage object kept opaquely in `details`. Cancellation ends the turn as
`cancelled`, not as a generic failure.

`ModelRequest::selection` carries a typed `{ provider, model, effort? }` override for one request
(`None` = the boot default). A request with an empty `ToolCatalog` publishes **no** `tools` field
and streams text only: that is the seam the reasoning-only expert capability (D10/R31) composes, so
an expert runs a cheaper model than its parent without a second adapter. The effective selection
is recorded in the session log (`provider_selected`, with `effort` only when set) and usage is
priced against it, never inferred from the boot model. A request naming an unregistered provider
fails closed (`capability_missing`) rather than silently running on the default model. When a
selection carries `effort`, `off` maps to genai's explicit no-reasoning (`Zero`) and the other
words map one-to-one to `reasoning_effort`; an absent effort sends no `reasoning_effort`.

### `fs.*` (the first real tool family)

One verb over one resource domain each, executed through the `Fs` contract behind the
`facades/fs.rs` facade (dirfd-relative `cap-std` access — R15):

| Tool | Effect | Arguments | Result |
|---|---|---|---|
| `fs.list` | read-only | `path` | `path`, `entries` (sorted), `count` |
| `fs.stat` | read-only | `path` | `path`, `exists`, `is_file`, `is_dir`, `size_bytes` |
| `fs.read` | read-only | `path` | `path`, `contents` (UTF-8, lossy), `size_bytes` |
| `fs.write` | write | `path`, `contents` | `path`, `bytes_written` |
| `fs.write_tmp` | write | `contents` | `path` (inside the run temp dir), `bytes_written` |

Schemas are strict: a missing or unknown field is `tool_invalid_input`. The run loop canonicalises
the resource argument the tool declares (`path` here) and authorises the result before the tool
executes, and hands the tool the canonical value.

### `process.run` and `git.read` (the process-backed pair)

Both execute through the `Process` contract behind the `facades/process.rs` supervisor: argv only
(no shell), a **new process group** per call, a cleared environment replaced by a scrubbed map
(R21), piped stdout/stderr capped per stream, and a deadline. On cancel or deadline the whole group
is SIGTERMed, SIGKILLed after a short grace and reaped, so a grandchild never outlives the call
(R16/R23). A cancel is `cancelled`; a deadline is `tool_failed` with `kind: "process_timeout"` —
never a partial success (R20). A non-zero exit is a completed run: the result carries `exit_code`
and `success`.

| Tool | Effect | Arguments | Result |
|---|---|---|---|
| `process.run` | destructive | `argv` (non-empty string array), `cwd` | `argv`, `cwd`, `exit_code`, `stdout`, `stderr`, `*_truncated`, `success` |
| `git.read` | read-only | `path` (repository root), `verb` (`status`/`log`/`show`), `limit`/`rev`/`file` | `verb`, `path`, `argv`, the same stream fields |

`process.run` refuses an empty argv, a shell as `argv[0]` (`sh`, `bash`, `zsh`, `dash`, …) even
when allow-listed, an executable outside the run's `allowed_executables`, and a `cwd` the loop has
not canonicalised and authorised (it is the tool's declared resource field). `git.read` builds its
argv itself: `git --no-pager -C <canonical root> <verb>`, with `GIT_PAGER=cat`, no terminal prompt
and no optional locks; the verb set is closed and `show`'s `<rev>:<file>` is validated, never
parsed from a model-chosen string. Landlock confinement is still to come.

### `http.get` (the egress surface)

One `GET` over one URL, executed through the `Network` contract behind `facades/network.rs`.
Egress is decided **at connect time**, not on the URL string (R18): the facade resolves the host
itself, refuses the whole name if **any** answer is loopback, private, link-local (including
`169.254.169.254`), CGNAT, unique-local, site-local, multicast, unspecified or broadcast, and then
pins one approved `SocketAddr` for the connection. Redirects are never followed (a 3xx is
`tool_failed` with `kind: "redirect_refused"`), proxy environment variables are never consulted,
the body is streamed and cut at the cap, and response headers are filtered to a canonical
allow-list (`cache-control`, `content-length`, `content-type`, `etag`, `last-modified`).

| Tool | Effect | Arguments | Result |
|---|---|---|---|
| `http.get` | read-only, external network, not idempotent | `url` (absolute https) | `url`, `status`, `headers` (`name`/`value`), `body`, `truncated` |

A run whose snapshot has `network_allowed = false` (the default) is refused with `policy_denied`
(`kind: "network_denied"`) before the transport is touched; a host outside `allowed_hosts`
(`kind: "host_not_allowed"`) and cleartext `http://` without `allow_plaintext_http`
(`kind: "scheme_not_allowed"`) are policy denials too. A URL the tool cannot read unambiguously
(no scheme, userinfo, unknown field) is `tool_invalid_input`, never a policy denial (R5).

### `expert.<name>` (reasoning-only experts)

The configured experts (see Configuration → Experts) are published beside the real tool families.
Each is one provider request with no tools; the result is a canonical, capped answer.

| Tool | Effect | Arguments | Result |
|---|---|---|---|
| `expert.<name>` | read-only, external network, credential-bearing, not idempotent | `task` (string, required), `material` (string, optional) | `answer`, `model`, `truncated` |

`material` larger than the profile's `max_material_bytes` is refused (`tool_invalid_input`,
`kind: "material_too_large"`) rather than truncated, and an answer longer than `max_output_bytes`
is cut on a UTF-8 boundary and flagged `truncated: true`. The provider's usage is recorded in the
run's totals but never in the model's view: it rides the reserved `$meta` envelope, which the loop
lifts into `ToolResult.meta` and strips from the output (D16). A cancelled or timed-out query is
`cancelled` / `tool_failed` (`kind: "expert_timeout"`); an unfinished stop reason is `tool_failed`
(`kind: "expert_stop_reason"`) — never a silent partial answer (R20).

## Platform

**The shipped build is Linux/Unix-only; the core is intended to be OS-free (D42).** What is built
and tested today is the Linux host surface: Unix-socket `Transport`, Unix supervisor, Landlock
confinement, XDG paths. The Unix socket is the current `Transport` implementation and the
`Transport` contract is the seam for a portable one (loopback TCP with a per-start bearer token);
no platform claim is made for anything not built and tested.

**Direction (D42, not yet implemented).** The engine core (contracts, domain, run loop, policy,
validation, registry) carries no OS API, no executor and no `std` OS surface, and every OS-specific
guarantee is a facade module optional at build and registration time — absent → the null object
(D17), reduced → an honest report. Target tiers, in order of intent:

| Tier | Status | Shape |
|---|---|---|
| Linux/Unix host | built and tested | full host surface as documented here |
| Windows/macOS host | planned (portability lane) | portable surface; TCP/named-pipe transport; supervisor/confinement reduced and reported honestly |
| ESP32-class embedded | planned (portability lane) | firmware is the host; registered peripheral capabilities; gateway provider; `std` tier (ESP32-S3 + esp-idf) first, then `no_std + alloc` |
| Browser/WASM | planned (portability lane) | the page's host imports are the capability set; browser sandbox is the confinement; gateway provider; DOM approvals; host storage; no threads/fs/process/sockets |

The analysis behind the direction is `reviews/2027-01-02-cross-platform-and-embedded-core-review.md`;
the work is the portability lane in `roadmap/ROADMAP.md`.

**Release artifacts (D35):** Linux `x86_64-unknown-linux-gnu` and `aarch64-unknown-linux-gnu`
archives from the GitHub release, plus the crate on crates.io; a version bump in `Cargo.toml`
pushed to `main` is the release (binaries + crate), idempotent per version.

### Panic policy (R32/D17)

The production paths have **no known panic points**, and that is mechanical rather than a promise:
`src/lib.rs` and `src/main.rs` carry a crate-level `cfg_attr(not(test), deny(clippy::unwrap_used,
clippy::expect_used, clippy::panic, clippy::todo, clippy::unimplemented))`, so an `unwrap` in
non-test code fails the lint gate (`just check`). Unit-test modules keep `expect` as the testing
idiom; integration tests are separate crates and unaffected. `just panic-free` is the human-readable
companion — a grep-shaped report over `src/` (stopping at each file's `#[cfg(test)] mod tests`) that
must print nothing.

Every expected failure is a typed `Error` (R5) plus, where the failure is reportable, a line on the
process's stderr; a failing startup is a typed `CliError`/exit code with a message (R1), never an
unwind. Counters in the audit and approval sequences use `saturating_add`, so a wrapped sequence can
never corrupt replay ordering. What remains is **residual and documented, not promised away**:
allocation failure, stack exhaustion, a panic while already panicking, and a panic in `Drop` during
unwinding. The claim is "no known panic points and a mechanical gate", not "panic-freedom".
`indexing_slicing` and `arithmetic_side_effects` are not yet enforced (a crate-level `warn` would be
overridden by the gate's `-D warnings`); raising them is a separate decision.

### Module containment (D17, S6b)

The gate covers our code; containment covers everything a module may still do. Two rules:

- **Null objects are the registry default.** `boot.rs` registers a null object for every contract
  type *first*, then replaces it with the real module when construction succeeds. `app::get` never
  answers "absent", so no call site branches on presence: a missing, failed or retired module *is*
  its null object, whose fallible methods return `capability_missing` with the module named
  (`{ "module": "fs", "kind": "null_object" }`) and whose infallible ones fail closed (deny,
  expire, report `unavailable`, store nothing).
- **One guard per module, applied at construction.** `components/containment.rs` owns the module's
  slot (`RwLock<Arc<dyn Trait>>`); the guarded instance is what the registry and every component
  receive. A call runs under `catch_unwind`; on a panic the guard reports an `error` through the
  injected diagnostics contract, **drops the instance, swaps the slot to that contract's null
  object**, and returns `internal { module }`. Later calls reach the null object and fail closed.
  Streams are guarded per poll too, so a panic mid-stream becomes the contract's own terminal
  event (`RunFailed { internal }` / a provider `RunEnded` error) rather than a truncated
  connection.
- **Retired until restart.** Nothing is retried, rebuilt or re-registered in the same process, and
  there is no nested containment: a retired module stays its null object and `runtime.status` names
  it. The mechanism must never become a place a bug hides.
- **`panic = "unwind"`** is recorded in `Cargo.toml` beside `[profile.release]`. The swap *needs*
  unwinding (`catch_unwind` is a no-op under `abort`). Choosing `abort` deliberately forfeits
  containment — a panic anywhere ends the process — while the strict-orchestration gate and the
  null-object default stand unchanged; the trade is written down so it stays a decision.
- **Residual.** Third-party code that aborts, corrupts its own invariants without unwinding, or
  panics while the process is already panicking is outside the guarantee. A contained panic still
  prints the standard Rust panic message to stderr before the guard's own report — both are honest,
  neither is a promise that the instance was sane.

### Kernel confinement (R15, D12)

The in-process pipeline is data governance, not a sandbox: `fs.rs` opens the object (dirfd-relative)
instead of the string, but symlinks, mounts and TOCTOU are exactly what a string check cannot make
safe. The boundary is the kernel, and it is optional in this milestone:

| Setting | Effect |
|---|---|
| `confinement = "off"` (default) | no kernel boundary; the daemon reports `state: "off"` |
| `confinement = "landlock"` | Landlock ruleset applied at daemon start; reports `confined` |
| `require_confinement = true` (policy) | Landlock is mandatory: a kernel without it (or a policy without `allowed_roots`) refuses to start |

- **Where it is applied.** On the daemon's own thread, **before** the async runtime is built
  (`main` → `commands::start::prepare_with_config`). Landlock confines the calling thread and
  everything it spawns afterwards; the runtime's worker threads are created later, so they — and
  every tool child — inherit the domain. Per-child application would need `Command::pre_exec`,
  which is `unsafe` and would not add coverage: a forked child inherits its parent's domain anyway.
  This is the lifecycle's single explicit pre-run step; it also materialises the run-scoped temp
  root, because a Landlock rule can only grant a path that exists.
- **What the ruleset grants.** Read on the policy's `allowed_roots`; write on them only when the run
  is not `read_only`; read-write on the daemon's own runtime directory (socket + lock) and the
  run-scoped temp root; `execute`+`read` on the policy's `allowed_executables` (resolved against
  `PATH`); read (and execute, for the interpreter) on the dynamic loader's library directories;
  read-write on `/dev/null` (`Stdio::null()` opens it `O_RDWR`). Everything else is denied by the
  kernel, whatever the loop later decides.
- **Honest reporting.** `runtime.status` and `tools.list` carry a `confinement` object:
  `{ "mode": "landlock", "state": "confined" | "partial" | "unavailable" | "off", "abi": 6|null,
  "detail": "…"|null }`. `partial` means the kernel's ABI downgraded some rights (`Refer`,
  `Truncate` on pre-v2/v3 kernels); `unavailable` means Landlock is missing and the daemon is
  **not** confined — the message says so on stderr too, and `require_confinement` turns that case
  into a refusal instead. Observed on the reference machine: kernel 6.12 → Landlock ABI v6.
- **What it does not cover.** Network egress (Landlock ABI v4+ could restrict TCP, not requested
  here — `http.get`'s connect-time decision stands) and anything the process does through an
  already-open file descriptor. A confined daemon cannot read files outside its startup roots even
  to reconfigure itself: the config and policy are loaded once, before `restrict_self`.

## Shape

```
src/
  main.rs              thin: bootstrap → commands::dispatch
  lib.rs               pub mod … (the crate is the real API)
  domain/              message, tool call, catalogue, policy, budget, usage, error, exit, event,
                       config, approval, protocol (the versioned wire envelopes)
  contracts/           Provider, Tool, Policy, Transform, Transport, Session/SessionStore, Clock,
                       Fs, Process, Network, Confinement, Config, ApprovalSource/ApprovalRegistry,
                       RunService, Diagnostics
  facades/             clock, socket (transport + runtime dir + lock), config/policy loader,
                       fs (cap-std, the only file-system touch), process (the supervisor),
                       network (the only outbound connection), confinement (the only Landlock
                       touch), session_file (the append-only NDJSON log), diagnostics (stderr),
                       demo provider + tools, random
  components/          run loop (state machine), fragment accumulator, session storage,
                       approval bridge, runtime (daemon), client, tools (`fs.*`, `process.run`,
                       `git.read`, `http.get`), null objects, the containment guard and its
                       per-contract adapters
  commands/            CLI surface, one module per subcommand, thin handlers
  registry.rs          the singleton registry (define_registry!)
  boot.rs              the only place that constructs and registers (construct → register; every
                       side-effecting setup is lazy on first access, plus one pre-run step in
                       commands/start.rs that applies confinement before the async runtime)
tests/                 hygiene guard + in-process conformance suite + CLI surface lock +
                       socket conformance re-run + the S4d kernel-refusal/confined-daemon cases;
                       tests/integration/ = TypeScript black-box suite
docs/                  proposal.md + index.md + decisions.md + reference.md
roadmap/               ROADMAP.md + followups/
```

## Dependencies

| Crate | Why |
|---|---|
| `singleton-registry` | the JigsawFlow DI substrate — typed, thread-safe singleton registry (R8) |
| `serde` + `serde_json` | wire serialisation of domain types and the R5 error envelope |
| `tokio` | async runtime: channels, deadlines, Unix sockets, signals, process supervision |
| `tokio-util` | `CancellationToken`, threaded through provider, tool and deadlines (R23) |
| `futures-core` / `futures-util` | the `Stream` contract and its construction/consumption |
| `clap` | the CLI surface (R1): derive-based parsing of the full command set |
| `toml` | the config file and policy profile (R13/R21) |
| `libc` | `flock` (advisory lock) and the demo tool's process-group signalling — std exposes neither |
| `nix` | the *safe* wrapper around `killpg` for the process supervisor — `libc` needs `unsafe`, which the crate denies (R16/R23) |
| `cap-std` | dirfd-relative (capability-relative) file-system access for the `fs.*` tools — the checks apply to the object actually opened (R15) |
| `reqwest` (no default features: `rustls`, `stream`) | the `http.get` transport. Chosen because R18 needs exactly three things a smaller client does not offer together: redirects can be disabled, a resolved `SocketAddr` can be pinned for one host (the connect-time egress decision), and the body streams so it can be cut at the cap. No proxy, cookie or HTTP/2 feature is enabled |
| `genai` (optional, `provider-genai`) | the real provider protocol (D6/R10), pinned at 0.7.6 — the version whose streaming fragment shape the spike proved. `default-features = false` keeps the system proxy out (R18's network posture) and retains rustls. Compiled with `--features provider-genai` (implied by `cli`, D32); the demo provider remains the default |
| `landlock` | the safe front end to the Landlock LSM (R15/D12): `restrict_self`, path-beneath rules and an honest compatibility report, with no `unsafe` in our code. The syscall fallback would need `unsafe`, which the crate denies |
| `rmcp` (optional, `mcp`) | the MCP edge adapter (R19/D28): stdio client and server transport for import (`[[mcp_server]]`) and export (`innervate mcp serve`). Built with `default-features = false` and only the client/server + stdio transport features; the loop, contracts and domain stay MCP-free |
| `assert_cmd` + `predicates` (dev) | the Rust binary surface lock (R29) |

## Diagnostics (D19)

Operator messages go to **stderr** (R1: stdout is the result stream), one line per event:

```
2026-12-02T11:22:33Z info  boot           registered fs
2026-12-02T11:22:33Z info  start          listening on /run/user/1000/innervate/v1/control.sock (instance ab12…, protocol v1)
2026-12-02T11:22:34Z info  runtime        request #0 runs.start
2026-12-02T11:22:34Z info  runtime        run ab12…-0 finished
2026-12-02T11:22:35Z warn  fs             degraded
```

The leading field is a **UTC** timestamp (`YYYY-MM-DDTHH:MM:SSZ`), so lines grep and sort without a
locale; the product name is not repeated on every row — the start banner says who is talking.

| Variable | Values | Meaning |
|---|---|---|
| `INNERVATE_LOG` | `trace`, `info` (default), `warn`, `error`, `off` | Minimum level. `trace` adds one line per registry access (`register`, `get`, `contains`) with the type name. `off` silences the sink. Under `cargo test` the sink is silent unless this variable is set explicitly — the gate's output stays readable. |
| `INNERVATE_COLOR` | `auto` (default), `always`, `never` | `auto` colours only a TTY with `NO_COLOR` unset and `TERM != dumb`. `always` is for `less -R`. Colour is presentation only — every line is parseable plain. |
| `INNERVATE_BANNER` | `auto` (default), `always`, `never` | `auto` prints the five-row wordmark only when stderr is a TTY. It is a terminal affordance: a piped or supervised start stays plain log lines. |

The start banner names the build and the instance:

```text
##### #...# #...# ##### ####. #...# .###. ##### #####
..#.. ##..# ##..# #.... #...# #...# #...# ..#.. #....
..#.. #.#.# #.#.# ####. ####. #...# ##### ..#.. #....
..#.. #..## #..## #.... #..#. .#.#. #...# ..#.. #....
##### #...# #...# ##### #...# ..#.. #...# ..#.. #####

        innervate 0.1.0 - capability runtime
       instance 26af9cf43475eb3c - protocol v1
```

What is logged, and what never is: module registration and boot outcome, readiness and shutdown,
each request (method + id), each run's lifecycle (started / finished / failed / cancelled), and
module retirement. Never the prompt, a tool payload, or a credential (R21).

A **failed** run records a terminal session entry (`outcome` with an `error` code), so `replay`
shows *how* it failed — `budget_exceeded`, `budget_unenforceable`, `policy_denied`, `provider_limited`, `context_window_exceeded`, `internal` — instead
of a log that stops (D21). A provider limit is `provider_limited` (exit 10, detail carries the
reason, required wait, budget and opaque raw payload); every other provider transport failure is
`internal` (exit 1), never `tool_failed` (D23/S8).

## Exit codes (R1)

| Code | Meaning |
|---|---|
| 0 | ok |
| 1 | internal / other |
| 2 | usage |
| 3 | config |
| 4 | runtime not running |
| 5 | policy denied (also: a human denied an approval) |
| 6 | approval required (the client could not ask, or nobody answered in time) |
| 7 | tool failure (a tool refused or failed; the call itself was valid) |
| 8 | cancelled |
| 9 | budget exceeded (an operational limit: turns, tool calls, wall time, spend caps; also `budget_unenforceable`) |
| 10 | provider limited (provider pacing/quota state; D23) |
| 11 | context window exceeded (declared per-model window; D38) |
