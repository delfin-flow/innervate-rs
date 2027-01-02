# Decisions

The decision record (ADR-style). `proposal.md` is the authoritative design; this is the "why" and
"what it forecloses" for each decision. Newest first.

---

## D42 — The core is OS-free and executor-agnostic; host surfaces are opt-in per target (amends D35 clause 3)

- **Date:** 2027-01-02 · **Status:** accepted — direction; implementation queued as the portability
  lane (`roadmap/ROADMAP.md`), after S18b
- **Decision:**
  1. **The core carries no machine concept.** `contracts/`, `domain/`, the R22 run loop, policy,
     validation and registry reasoning use no OS API, no executor and no `std` OS surface
     (`std::fs`, `net`, `process`, `env`, `time`); the core is `core` + `alloc`-shaped
     (`no_std + alloc` capable) and executor-agnostic (no `tokio` in contracts or the loop).
  2. **Every OS-specific guarantee is a facade module, optional at build and registration time.**
     Not registered → the registry's null object (D17); registered with a reduced backend, an
     honest report in diagnostics, never an equivalent claim. No platform may claim confinement or
     supervision parity without a tested backend.
  3. **Two mechanisms, not interchangeable.** Cargo features express *choice* (which surface or
     backend a build carries); target gating expresses *OS facts* (`cfg(target_os)`/`cfg(unix)` on
     call sites, target-scoped dependencies). The coarse `cli` feature splits into the portable CLI
     surface and the daemon/ipc surface; daemon-bound subcommands are `cfg`-gated out of a build
     without the daemon, not advertised as dead commands in `--help`.
  4. **The daemon transport is a `Transport` implementation.** The portable shape is loopback TCP
     with a per-start bearer token and a per-platform single-instance lock (`flock` / `LockFileEx`);
     the Unix socket implementation stays. **R3 is not applicable** on a target without the daemon
     surface, and is preserved by token + lock + handshake where a port daemon exists.
  5. **Platform tiers (intent, not claims):** (a) **Linux/Unix host** — full, as today; (b)
     **Windows/macOS host** — portable surface with honest reductions; (c) **ESP32-class embedded**
     — firmware is the host, gateway provider by default, `std` tier first (ESP32-S3 + esp-idf),
     `no_std + alloc` next; (d) **browser/WASM** — the page's host imports are the capability set,
     the browser sandbox is the confinement, provider through a host gateway by default, no
     threads/filesystem/process/sockets.
  6. **Hardware and browser APIs enter the loop only as host-registered capabilities with schemas.**
     The engine has no "device" or "browser" concept; the model sees capability descriptions and
     the host executes them.
- **Why:** the engine is already a capability-driven loop over contracts with replaceable facades;
  what is OS-bound is the build and the unconditional facades, not the design. ESP32-class embedded
  and browser/WASM are the two stress environments that press the same properties from opposite
  sides (no OS services at all vs. OS services removed by sandbox), and every OS assumption that
  survives in the core is exactly what breaks a port. The analysis is
  `reviews/2027-01-02-cross-platform-and-embedded-core-review.md`.
- **What it forecloses:** platform guarantees in the core; a facade compiled unconditionally into
  an engine build; claiming confinement/supervision parity without a tested backend; a device or
  browser concept inside the engine; provider keys held in browser bundles or device flash by
  default (gateway provider is the default for both); re-opening "Linux/Unix-only" as a property
  of the core rather than of the current host surface.
- **Not yet built:** nothing in this decision is implemented. D35 clause 3 (Linux/Unix-only v1)
  still describes the shipped build; the portability lane is the work that changes it.

---

## D41 — Approvals over the API are a durable request/response, default-deny (S18b)

- **Date:** 2026-12-31 · **Status:** accepted (booked for S18b; delivered with S18b)
- **Decision:** the host-facing API exposes approvals as a durable request/response pair, not a
  prompt on a terminal:
  1. A pending approval is a request carrying the call id, the canonical resource, the effect
     class, the reason, and an expiry; it is visible in the event stream (`approval_requested`).
  2. A host answers it asynchronously with the decision; the existing expiry/timeout
     (`approval-wait-ms`) and every resolution audit entry (D13) stay.
  3. Default-deny: an expired, unanswered, or disconnected approval is a refusal, never an
     implicit yes; the refused call is returned to the model as a typed result (D22) and the run
     continues.
  4. Both shapes coexist: the interactive CLI/socket protocol (D13, y/a/n, client-side standing
     answers) and the API request/response. Neither replaces the other.
- **Why:** an API caller — a script, a service in a compose stack — is non-interactive by
  definition; today the only answer paths are the CLI prompt and a pre-set standing answer, which
  is not a durable request.
- **What it forecloses:** API approvals behind a TTY; an approval that defaults to allow on
  timeout; a second, parallel audit path for API answers.

## D40 — The system prompt is a per-run request field, never session history

- **Date:** 2026-12-31 · **Status:** accepted (implemented with S18a)
- **Decision:** a `Message::system` in a run's request is placed at the front of that request's
  message list by the adapter and is **not** written to the stored session transcript. On a
  continued session (`--session`/`session_id`) the transcript contributes conversation messages
  only; a saved transcript that already contains System messages has them stripped on the next
  write.
- **Why:** today `messages = history; messages.extend(request.messages)` followed by saving the
  extended list means run *N* carries *N* system messages (joined with `"\n\n"` by the adapter),
  bloating the transcript and invalidating the whole prefix cache whenever the system text changes.
- **What it forecloses:** a system prompt accumulated as history; multiple system messages in
  one provider request; a continued session that silently inherits a previous run's system prompt.
- **Implemented in S18a (2026-12-31):** `RunRequest.system_prompt`, `runs.start.system_prompt`
  and `--system-prompt` on `run`/`-p`/the bare prompt; a `Message::system` in the request is
  hoisted with it into a single System message at the front of each provider request. The loop
  strips System messages on load and filters them out of every save (legacy transcript
  normalised on the next write), and the per-run audit input entries never contain it.

## D39 — Per-turn usage is recorded in the session log (OTel GenAI shape)

- **Date:** 2026-12-31 · **Status:** accepted (implemented with S18a)
- **Decision:** each provider turn appends a `SessionEntryKind::TurnUsage { turn, provider, model,
  usage }` entry to the per-run log with the provider-reported counters that the `Usage` contract
  already carries (input, output, reasoning, cache read, cache write) plus the host price estimate
  when the model is priced. Field semantics follow OTel GenAI semantic conventions (map), not a
  copy of the wire format. The cumulative `Outcome` totals and the live `UsageUpdated` event are
  unchanged; the new entry is what makes a run's cache-hit ratio and fallback cost reconstructable
  from `replay` alone.
- **Why:** usage is currently cumulative-only in the log, so per-turn cache behaviour and the
  cost of a model fallback (D33) cannot be audited from the replayable record.
- **What it forecloses:** cache-hit telemetry that exists only in a live stream; zero-filled
  counters for missing provider data (the `Option` discipline stays).
- **Implemented in S18a (2026-12-31):** `SessionEntryKind::TurnUsage { turn, provider, model,
  usage, cost_micros? }` appended after every completed provider turn (`turn` is 1-based,
  `cost_micros` present when the effective model has a pricing entry); recorded even when the
  turn's usage later trips a spend cap, so the audit shows what was spent.

## D38 — Context growth is bounded by a declared window and a switchable policy

- **Date:** 2026-12-31 · **Status:** accepted (implemented with S18a)
- **Decision:**
  1. **Declared window.** A per-model context window can be declared in host config (strict
     schema, CLI mirror per D31, listed by `config init`/`config validate`). With a window
     declared, the loop guarantees the request it dispatches fits: when the estimated request
     exceeds the window even after the policy ran, the run terminates **before dispatch** with a
     typed error (`context_window_exceeded`) — never provider-side as `internal`.
  2. **Switchable policy, both provided.** A `ContextPolicy` seam is invoked before each
     `ModelRequest`. Two implementations ship: the **engine default** (deterministic, prunes the
     oldest tool results first — already canonicalised — keeping the system prompt, decisions and
     the current task) and a **host-supplied** policy (crate-level hook) for an embedder that owns
     its own policy. Config selects which is used; the host hook wins when both are configured.
  3. **Audit.** Each application records a session entry (policy used, declared window, estimated
     tokens in, what was removed) so `replay` shows why a request was trimmed or stopped.
  4. **Out of scope:** summarisation/LLM compaction inside the engine; retrieval; vector stores.
- **Why:** it is the one gap both independent reviews rank first and the only failure that currently
  bites in production; the `ConversationStore` seam is already workable but undocumented as a
  compaction point, and a public API must not publish the transcript shape before this seam exists.
- **What it forecloses:** silent provider-side overflow; a host-only undocumented compaction
  recipe; a single mandatory policy; an unbounded `--session` growing without limit until the
  provider refuses.
- **Implemented in S18a (2026-12-31):** `context_policy = "prune" | "none"` (default `prune`;
  `--context-policy` mirror) and `[context_windows."<provider>"."<model>"] tokens = <n>`
  (`--context-window '{provider,model,tokens}'` repeatable mirror, whole-table replace) in host
  config and `config init`/`validate`; the `ContextPolicy` trait in `contracts/context.rs` with
  `PruneContextPolicy`/`NoContextPolicy` in `domain/context.rs` and a crate-level
  `RunRequest.context_policy_hook` that wins over config. The estimate is deterministic
  (`ceil(bytes / 4)` over neutral message content including framing). Policy applications are
  audited as `SessionEntryKind::ContextPolicy { policy, window_tokens?, estimated_tokens_in,
  estimated_tokens_out, removed_tool_results, removed_messages }`. An over-window request after
  the policy ran terminates before dispatch as `ErrorCode::ContextWindowExceeded`
  (`context_window_exceeded`, new exit code **11**) with detail
  `{ window, estimated_tokens, policy, provider, model }`.

## D37 — Capabilities and media live outside the engine

- **Date:** 2026-12-31 · **Status:** accepted (scope boundary)
- **Decision:**
  1. **The product shape is the engine plus a host-facing API.** innervate is the run loop, policy,
     budgets, audit and replay exposed as a callable process (daemon/today socket, host-adaptable
     transport), deployed as a service. It has no UI, TUI or web surface — any UI is a separate
     consumer over the API.
  2. **Capabilities are host-owned.** Registered host tools, the `fs.*`/`process.run`/`git.read`/
     `http.get` families, or MCP servers (`mcp.<server>.<tool>`, D28). Screen, input, browser and
     audio operations are tools, not engine features.
  3. **Multimodal content is out of scope for the model layer.** No image/audio/file content
     blocks, no media store, no provider media mapping. Media work belongs to a third-party tool
     or to a multimodal provider model invoked by the host/tool.
  4. **No artifact store and no output-manifest contract.** Outputs stay files under
     `allowed_roots` or JSON tool results; the host registered the tools, so the host owns the
     paths, and the workspace volume is the deliverable.
  5. **The container is the deployment artefact.** A Dockerfile + compose recipe to run the engine
     on a server or as a compose service (Focus 1 step 2). The container owns network,
     credentials, lifecycle and resource caps; the engine contributes the per-run policy snapshot.
     One container = one service = one project volume = one kernel domain (Landlock is daemon-wide,
     D12); per-run kernel domains are not promised.
- **Why:** the 2026-12-31 container review scoped its high findings (multimodal content, an
  operational tool family, an artifact store) against an operational-environment-with-a-screen
  goal the engine does not have. Under the engine-plus-API goal those findings vanish as engine
  features; what survives from that review is the deployment artefact, the network-boundary
  contract, the daemon-wide Landlock note and the R17 interpreter question.
- **What it forecloses:** multimodal content blocks, media stores, artifact stores and output
  manifests as engine features; screen/input/browser/audio tool families inside the engine;
  re-opening these from the container review's text alone.

---

## D36 — JigsawFlow compliance remediation (2026-12-31 review)

- **Date:** 2026-12-31 · **Status:** accepted (implemented)
- **Decision:** close the architecture review against the JigsawFlow pattern by making the
  registry the host's capability boundary, with four concrete shapes:
  1. **Every declared contract is registered or produced by one that is.** `Config`,
     `Diagnostics`, `ToolRegistry` (the `Tool` seam), `Control` (the socket surface) and
     `Daemon` (the runtime) are registered modules with a null object registered first and a
     containment guard; `Transport` is a per-connection object produced by `Control` (like
     `Session` from `SessionStore`), never constructed by a component.
  2. **Boot is the only registrar.** `module_builder`, `containment`, `guarded` and `null` moved
     under `boot/` (private or boot-owned), so no component can register or import the wiring
     machinery; the layer graph is surface → components → contracts → domain with facades as
     leaves.
  3. **The surface touches no OS directly.** Commands resolve `Fs` (host prep, config writes),
     `Control` (runtime dir, lock, bind, connect, unlink), `SessionStore` (replay), `Config`
     (resolved app config, policy loading, candidate validation) and `ToolRegistry`; the client
     adapter lives in `commands/` as a surface module. `FileSessionStore` is constructed only in
     boot. A residual pre-boot file loader (`FileConfig`) remains an implementation detail of
     the `Config` facade, not a command import.
  4. **Constructor injection stays for orchestration collaborators; lookup-on-use is not
     retrofitted.** The guarded slot *is* the retirement mechanism (a registry-level swap cannot
     reach cached references), and the run loop/runtime are wired once per process with no
     swapping operation to exercise. The registry is the boot-time wiring and host capability
     boundary; per-use lookup is retained only where a swap is a real operation. This deviation
     is accepted explicitly rather than silently, and is revisited if S18's embedding seam
     introduces a swappable host capability.
- **Why:** the review's high findings were real gaps between the claimed registry boundary and
  the code (dead contracts, concrete transport in component signatures, a facade→component
  inversion, the surface bypassing contracts). Closing them without turning the run loop into a
  service locator keeps the containment guarantee intact.
- **What it forecloses:** declaring a contract that is never registered; components naming a
  concrete facade/transport type; commands calling `std::fs` or constructing storage/facades;
  and the wiring machinery living in a layer a component can import.
- **Deferred explicitly:** L3 (curated compiler-enforced public API surface, internal modules
  private) belongs to S18's embedding seam per `reviews/plan.md`; test doubles are already gated
  behind the non-default `test-support` feature so they do not ship in the published API.

## D35 — Release packaging: Linux x86_64 + aarch64 binaries, crates.io publish from CI

- **Date:** 2026-12-29 · **Status:** accepted (implemented)
- **Decision:**
  1. **Version** `0.1.0` is the first production release.
  2. **CI (push to main only, after the gate)** checks the crate version against GitHub Releases and
     crates.io; when `v<version>` is not released it builds Linux binaries and creates the release
     with archives `innervate-<version>-<target>.tar.gz` (binary + LICENSE + README): `x86_64-unknown-linux-gnu`
     (built on Ubuntu 22.04, glibc 2.35) and `aarch64-unknown-linux-gnu` (cross, Raspberry Pi 4 /
     Debian arm64), both with `--features cli,mcp` (real adapter + MCP edge, no demo tools). When the
     version is not on crates.io it runs `cargo publish --locked` (needs the `CARGO_REGISTRY_TOKEN`
     secret; a missing secret warns and skips rather than failing the gate). A push that changes no
     version skips release and publish — the workflow is idempotent.
  3. **Platforms:** Linux/Unix only for v1. Windows and macOS are not built: the transport is a Unix
     socket (`tokio::net::unix`), the process supervisor relies on `nix`/process groups/`pre_exec`
     rlimits, and confinement is Linux Landlock — `nix` alone cannot compile on Windows and there is
     no `cfg(target_os)` split anywhere in `src/`. A cross-OS port is a real card (named-pipe/HTTP
     transport, platform-gated supervisor/confinement), not a target-triple addition.
     **Amended 2027-01-02 by D42:** Linux/Unix-only describes the shipped *build and host surface*,
     not the core; the core is OS-free and platform tiers (Windows/macOS host, ESP32-class embedded,
     browser/WASM) are the portability lane.
- **Why:** release from the same CI that runs the gate, keyed on the version already in Cargo.toml,
  so a version bump plus a push to main is the whole release procedure; Linux-only because that is
  what is built and tested.
- **What it forecloses:** manual local publishing/releasing as the only path; unversioned rebuild
  churn on every push; claiming Windows/macOS support without the portability work.

## D34 — Real-provider configuration is explicit: endpoint required, empty strings are errors

- **Date:** 2026-12-29 · **Status:** accepted (implemented, amends D20/D31)
- **Decision:**
  1. `provider = "genai"` requires a non-empty `provider_base_url` as well as `provider_model_id`.
     The `genai` adapter's built-in vendor endpoint is no longer an implicit fallback for a
     configured real provider; the endpoint is part of host configuration.
  2. A present-but-empty string setting (`provider_base_url = ""`, `policy_profile_path = ""`, an
     empty model/fallback entry) is a configuration error naming the field — empty is a typo,
     never "not set".
  3. Errors surface as typed `Result` config errors: the crate returns `Err`; `start`, `-p` and
     `config validate` print the diagnostic and exit 3; nothing panics or exits from a library
     call (JigsawFlow/D17 error path).
  4. The opt-in live smoke (`integration-live.env`, `just integration-live`) carries every
     provider setting explicitly — endpoint, model, effort per provider (`deepseek`: endpoint
     `https://api.deepseek.com/v1/`, model `deepseek::deepseek-flash`, effort `off`;
     `openrouter`: endpoint `https://openrouter.ai/api/v1/`, model
     `open_router::meta-llama/llama-3.1-8b-instruct`, effort `off`) — and requires them; a
     missing or empty value fails naming the variable instead of falling back to an adapter
     default.
- **Why:** a host-configured provider should have no hidden network destination and no hidden
  defaults in source; the configuration is complete and reviewable in one place; a missing or
  empty value is an error to report, not a default to guess.
- **What it forecloses:** implicit adapter endpoints for `provider = "genai"`; empty-as-unset;
  a test (or runtime) path that relies on omitted provider settings.

## D33 — Model fallback chain: a provider-turn failure moves the run to the next model

- **Date:** 2026-12-29 · **Status:** accepted (implemented with S17)
- **Decision:**
  1. **Chain.** Config top-level `provider_fallback_models = ["<model>", …]` (optional list, default
     empty, strict schema): complete genai model ids like `provider_model_id` (namespace included),
     non-empty, no duplicates, never repeating the primary. CLI `--fallback-model <MODEL>`
     repeatable: a config mirror on `start`/`-p`/`config validate` (a set of flags replaces the
     file's list, D31) and a per-run override on `run`, forwarded in `runs.start` as optional
     `fallback_models: [String]`. Crate: `RunRequest.fallback_models: Vec<String>`. Order is
     significant. With `provider = "demo"` a non-empty chain is refused (demo ignores model ids),
     like `provider_model_id`.
  2. **Semantics.** A run starts on the primary selection. When a provider turn fails **before the
     adapter yields any neutral event** (the `Provider` contract's `Err` path — D23 limit states,
     HTTP 4xx/5xx, connect/stream-open failures) and a fallback model remains, the loop advances
     to the next model and retries the **same turn** immediately: no wait is consumed, and the
     rest of the run stays on the new model (the transcript is model-neutral). Error classes
     outside the provider turn (tool, policy, approval, cancel, budget) never trigger fallback;
     a mid-stream in-band provider error keeps the existing `internal` terminal (no fallback after
     partial events).
  3. **Limits and the retry budget.** The D23 wait still applies, but only on the **last** model
     (no fallback remains): recoverable limit + remaining `provider_retry_budget_ms` → wait and
     retry; otherwise the existing terminal (`provider_limited` / `internal`). A chain switch does
     not consume the retry budget. Each model is tried at most once per turn; the chain never
     resets or loops.
  4. **Audit and events.** New `RunEventKind::ProviderFallback { from, to, reason }` and a session
     entry `provider_fallback { from, to, reason }` (model ids as configured, e.g.
     `openai::test-model` → `openai::alt-model`). `reason` is the D23 limit reason
     (`rate_limited`, `in_flight_budget_exhausted`, `insufficient_credits`) when the failure was
     classified as a provider limit, else `"provider_error"`. `ProviderSelected` records the
     initial selection; replay and human rendering summarise the fallback entries; usage pricing
     from that point uses the new effective model.
  5. **Pricing completeness.** When `max_cost_micros` is set, every fallback model must have a
     `[pricing]` entry (startup and `config validate`), like the boot and expert models (D24).
  6. **Not in scope:** per-expert fallback lists, fallback after partial content, multiple
     adapters/providers in one chain (the chain is models on the boot adapter).
- **Why:** aggregated/free pools intermittently rate-limit or lose a model; a host-declared chain
  lets a run survive a dead model, tells the audit which model actually answered, and stays
  deterministic and bounded by the chain length — no hidden retry loop.
- **What it forecloses:** implicit provider switching; switching after partial content; unbounded
  retries; a silent fallback without an event and a session entry.

## D32 — The CLI build always includes the real provider adapter (`cli` implies `provider-genai`)

- **Date:** 2026-12-29 · **Status:** accepted (implemented with S16)
- **Decision:** `provider-genai` stays an optional Cargo feature of the library (`default = []`
  unchanged: the published crate is the engine, no provider dependency tree — D6/D25/R10;
  `cargo test --no-default-features` stays the engine lock), but the **`cli` feature implies
  it**: `cli = ["dep:clap", "provider-genai"]`. Every binary build has the real adapter —
  `cargo run --features cli` and `cargo install innervate-rs --features cli` yield a real-provider
  CLI. `demo` (stand-in tools and the scripted TOOL mode) and `mcp` stay opt-in; optional
  convenience: `full = ["cli", "demo", "mcp"]`. The build matrix follows: `just build`
  (`cli,demo,mcp`) includes genai through `cli`; `build-integration` drops the separate
  `target/genai` provider build (the demo build has the adapter; the demo/genai distinction is
  `provider` config, not adapter availability) and keeps `target/nodemo` (`cli`) for the D26
  check.
- **`provider` / `--provider` stay.** They are the adapter selector / routing key (demo vs genai
  in the binary; named providers in the crate and `[[expert]]` path) — not a vendor switch. The
  vendor is the model namespace + base URL; one shipped adapter (genai) covers every vendor.
- **Why:** a CLI without the real adapter is a demo runner, and requiring `provider-genai` by
  memory was the friction that made `-p --model …` answer "demo". The library keeps the
  dependency optional for embedders that bring their own `Provider`.
- **What it forecloses:** a CLI build without genai; a separate "provider binary" target; the
  provider feature as an installation trap.

---

## D31 — `config` subcommand; every config option has a CLI mirror (CLI > env > file > default)

- **Date:** 2026-12-29 · **Status:** accepted (implemented)
- **Decision:**
  1. **Precedence is real.** The existing `ConfigLayer::Cli` layer is populated: on the commands
     that load config (`start`, `-p`/bare prompt, `config validate`) the CLI mirror flags are
     merged as the highest layer over `Env > File > Default`. Per-run flags on `run` (D29) are
     unchanged. `--config` remains global; `run`/client commands still use the daemon's config.
  2. **Every scalar config option has a CLI mirror** (same semantics, kebab-case):
     `--provider <demo|genai>`, `--model <MODEL>` (`provider_model_id`), `--provider-base-url`,
     `--effort` (`provider_effort`), `--policy-profile <PATH>`, `--session-store <memory|file>`,
     `--confinement <off|landlock>`, and the thirteen `[limits]` flags
     (`--max-turns`, `--max-tool-calls`, `--max-outstanding-calls`, `--approval-wait-ms`,
     `--run-deadline-ms`, `--tool-deadline-ms`, `--provider-retry-budget-ms`, `--max-total-tokens`,
     `--max-cost-micros`, `--max-bytes-in`, `--max-bytes-out`, `--max-subprocess-cpu-ms`,
     `--max-subprocess-memory-bytes`).
  3. **Structured options** take one JSON object per repeated flag with the same keys as the TOML
     table: `--price '<json>'` (`{provider, model, input?, output?, cache_read?, cache_write?}`),
     `--expert '<json>'` (one `[[expert]]`), `--mcp-server '<json>'` (`{name, command, args?}`; only
     compiled with `mcp`). A set of repeated flags **replaces** the file's whole block for that
     option (field-level layer semantics; no per-entry merge). Malformed JSON, an unknown field or
     a missing required field is a usage error (exit 2) naming the flag. Duplicate keys
     (provider+model, expert name, mcp name) are a configuration error (exit 3).
  4. **Semantics on `start`/`-p` vs `run`.** On `start`, `-p` and the bare-prompt form,
     `--provider`/`--model`/`--effort` are **config mirrors**: `--provider genai` alone is legal
     (the model comes from `--model` or the config), and with no config file at all
     `INNERVATE_PROVIDER_KEY=… innervate -p --provider genai --model open_router::… --json "…"`
     works. On `run` they remain per-run overrides forwarded in `runs.start` (D29: `--provider`
     still requires `--model`). Config-mirror flags given to a client command (e.g.
     `innervate --max-turns 1 status`, or before a subcommand) are a usage error (exit 2) — they
     only apply where config is loaded. `--config` remains global.
  5. **Config consistency rules (boot and `config validate`).** New `AppConfig::validate`:
     - `provider = "genai"` requires `provider_model_id` (no silent demo fallback);
     - `provider = "demo"` with `provider_model_id` set is refused (`demo` ignores a model id);
     - existing rules: strict schema (D27), `max_outstanding_calls >= 1`, expert/cap validation,
       pricing completeness for the boot and expert models when `max_cost_micros` is set (D24),
       policy profile readability when `policy_profile_path` is set.
     Missing `INNERVATE_PROVIDER_KEY` when a real provider is configured is an **environment**
     note (warning), not a config error; `start` keeps its existing credential refusal.
  6. **`innervate config` subcommands.**
     - `config init [--path <PATH>] [--force]` — writes a valid, fully commented example config
       to `--path` or the XDG default (`$XDG_CONFIG_HOME/innervate/config.toml`), creating parent
       directories; every option is shown (provider/model/base-url/effort, policy path,
       session_store, confinement, all `[limits]`, `[pricing]`, `[[expert]]`, `[[mcp_server]]`).
       Refuses to overwrite an existing file without `--force` (exit 3); success prints the path
       and exits 0. The generated file passes `config validate`.
     - `config validate [--config <PATH>]` — loads the file strictly at `--config` or the XDG
       default (a missing file is an error here, exit 3 — no defaults fallback) and validates the
       **resolved** config (file + env + any CLI mirror flags on the command) per point 5,
       including the referenced policy profile. Valid: exit 0 and a one-line `config ok: <path>`
       plus warnings on stderr; invalid: exit 3 with the offending key/model in the message.
       With `--json` both commands emit the standard result envelope
       (`{"schema_version":1,"type":"result","result":{…}}`; validate carries
       `{valid, path, warnings}`).
- **Why:** a smoke run must not need a config file, and a real config must be creatable and
  checkable without guessing; config and CLI must never disagree on what an option means. Making
  the CLI a real config layer reuses the precedence machinery and removes the config-only
  corner where `-p --model …` silently ran on the demo provider.
- **What it forecloses:** a config option without a CLI mirror; a CLI flag that is silently
  ignored by the command it was given to; `--provider`/`--model` meaning different things on the
  same command line; boot falling back to demo on a misconfigured `provider = genai`; a validator
  that accepts a config `start` would refuse.

---

## D30 — Long conversations: an engine-owned session transcript

- **Date:** 2026-12-29 · **Status:** accepted (implemented)
- **Context.** Chat-completions endpoints (the `genai` chat stream) are **stateless**: the provider
  returns a completion id, never a conversation handle; every turn must resend the full message
  history. "Session ids" therefore belong to innervate, not the provider — a future provider-side
  state feature (e.g. a `previous_response_id`-style handle) would be an opaque provider-detail
  optimisation behind the `Provider` contract, never the session model.
- **Decision:**
  1. **Conversation session.** A session is a named, ordered transcript of `Message`s that spans
     runs. New contract `contracts/conversation.rs`:
     `ConversationStore::load(session_id) -> Result<Vec<Message>, Error>` and
     `save(session_id, &[Message]) -> Result<(), Error>` — a memory implementation and a file
     facade. The file store keeps `$XDG_STATE_HOME/innervate/conversations/<id>.ndjson` with the
     run-log privacy discipline: id validated `[A-Za-z0-9._-]` before it becomes a filename,
     `0700` directory / `0600` file, symlink/ownership refusal, atomic whole-transcript write
     (temp + rename), a torn trailing line dropped on read, middle corruption refused. Durability
     follows `session_store` (`memory` = daemon-lifetime only; `file` = survives restart). `-p
     --session` refuses a memory store as a config error (exit 3) — a process-local transcript
     cannot continue an earlier invocation; the daemon accepts memory inside its lifetime.
  2. **Run loop.** `RunRequest` gains `session_id: Option<String>`. With `Some(id)` the loop loads
     the stored transcript and prepends it to the request's messages, then runs as normal; on a
     clean `RunFinished` it saves the extended transcript (history + tool calls/results + final
     answer) before emitting the terminal. A failed, cancelled or save-failed run leaves the
     stored transcript at its last committed state (save failure fails the run closed). A missing
     session is an empty transcript; an unreadable/corrupt one fails the run (`internal`, detail
     `kind: "conversation_unreadable"`), never a truncated history. `None` behaves exactly as
     today. The per-run audit log is unchanged — one run, one log; a continued run's log records
     the whole input message list it issued.
  3. **Surfaces (parity).** CLI `--session <id>` on `-p` and `run` (id validated, usage error exit
     2 on a malformed id); daemon `runs.start` optional `session_id`; crate `RunRequest.session_id`.
     One active run per session in the daemon: a second start for a live session fails closed
     with a `session_busy` protocol error; crate embedders serialise their own runs. Switching
     model/effort between runs of one session is just another per-run override (D29) — the
     transcript is model-neutral and the selection is per run.
  4. **Not in scope:** transcript compaction/summarisation, a `conversations` listing/management
     command, provider-side state handles.
- **Why:** a long conversation is engine state, not a UI trick; one transcript store in the engine
  gives `-p`, the daemon and embedders the same continuation semantics, and makes model/effort
  switching between runs natural.
- **What it forecloses:** provider-returned session ids as the continuity mechanism; implicit
  continuation; a failed run mutating a session transcript; concurrent runs mutating one session.

---

## D29 — Per-run model, provider and effort overrides across the three surfaces

- **Date:** 2026-12-29 · **Status:** accepted (implemented)
- **Decision:**
  1. **Effort.** New domain enum `Effort` with the words `off`, `minimal`, `low`, `medium`, `high`,
     `xhigh`, `max` (serde snake_case; CLI case-insensitive). The `genai` adapter maps it onto
     `ChatOptions::reasoning_effort` (`off` → `Zero`, the rest one-to-one); an absent effort sends
     no `reasoning_effort` (provider default). It is a provider pass-through setting (R10).
  2. **Config.** `provider_effort = "<word>"` (optional, top-level, strict schema) is the boot
     default effort for every run/one-shot; an invalid word is a config error (exit 3).
     `provider_model_id`/`provider_base_url` stay the boot model/endpoint.
  3. **Crate.** `ModelSelection` gains an optional `effort` (`#[serde(default, skip_serializing_if
     = "Option::is_none")]`, `ModelSelection::new` leaves it `None`, `with_effort` sets it).
     `RunRequest` gains `model: Option<String>`, `provider: Option<String>`, `effort: Option<Effort>`.
     The loop resolves the effective selection once per run: provider = override or the boot
     provider identity name; model = override or the boot model; effort = the request's (hosts
     fold the config default into the request). It prices usage and records `ProviderSelected`
     against the effective selection (correcting S9's boot-model-only assumption), and passes
     `Some(effective selection)` on each `ModelRequest` only when an override is present (else
     `None`, as today). `ProviderMap::resolve` returns the default provider when the selection
     names its own identity (so a `ProviderMap::new(default)` works); an unknown provider fails
     closed (`capability_missing`).
  4. **CLI.** `--config <PATH>` is global and honoured by `start` and `-p` (the daemon owns the
     config for `run`/client commands). `--model <MODEL>`, `--provider <PROVIDER>`,
     `--effort <EFFORT>` are accepted by `-p` (and the bare-prompt form) and by `run`; `run`
     forwards them as optional `runs.start` params (`model`, `provider`, `effort` strings —
     additive, same protocol version). `--provider` without `--model` is a usage error (exit 2).
     An unknown `--effort` word is a usage error naming the valid words. An unknown provider fails
     the run closed (`capability_missing`, exit 7).
  5. **Parity.** The CLI is a thin interface over `RunService` (in-process for `-p`, socket for
     `run`); the daemon builds the same `RunRequest` from its config plus request overrides; the
     crate takes the same fields directly. No surface has an override the others lack.
- **Why:** model and effort are per-request provider parameters; the request must say what it ran
  on and the audit must record it; the provider default stays the default.
- **What it forecloses:** per-provider config blocks; a CLI capability the crate/daemon lacks; an
  effort word silently ignored; pricing or audit reporting the boot model while another ran.

---

## D28 — MCP is an edge adapter: import MCP tools, export innervate tools, loop unchanged

- **Date:** 2026-12-28 · **Status:** accepted (implemented)
- **Decision:** MCP (R19) is an optional edge adapter behind a Cargo feature **`mcp`** (optional
  `rmcp` dependency; default features stay `[]`). The loop, `contracts/` and `domain/` stay
  MCP-free: the loop only knows `Tool`, and MCP lifecycle never shapes run state.
  1. **Import (client).** Config `[[mcp_server]]` (strict schema, D27):
     `name` (`[a-z0-9-]+` catalog prefix), `command` (argv[0], spawned directly — never through a
     shell), `args` (optional, default `[]`). At boot each server is started over stdio,
     `initialize` + `tools/list`; each advertised tool is registered as a normal `Tool` named
     `mcp.<server>.<tool>`, with the MCP description and `inputSchema`, declaring the
     conservative effect (read-write, external network, not idempotent). Policy gates it by that
     name like any tool (approvals apply as usual). Execution sends MCP `tools/call`; success
     returns `{"content":[<MCP content items verbatim>]}`; an MCP `isError` result is a typed
     `tool_failed` with detail `{"kind":"mcp_tool_error"}`. A server that fails to start,
     list, or dies is logged and its tools are absent (or fail closed) — never a daemon crash
     (D17); the adapter owns the child process and kills/reaps it on stop.
  2. **Export (server).** `innervate mcp serve [--policy-profile <path>]` (needs `cli` + `mcp`): a
     stdio MCP server publishing the registered innervate tools. `tools/list` mirrors
     `innervate tools` (narrowed by the profile when supplied); `tools/call` runs the tool through
     validation, the host policy (policy from `--policy-profile` or config `policy_profile_path`),
     the real supervisors and the transform; with no interactive client an approval-gated call
     fails closed (`approval_required`). Success returns the transformed JSON result as MCP text
     content; failures return MCP `isError: true` with the innervate error code
     (`policy_denied`, `tool_failed`, …) in the text. `mcp serve` starts no daemon/socket and no
     run loop.
- **Why:** MCP is the standard edge protocol for tool exchange, but using MCP types internally
  would import an external lifecycle into the engine's contracts. Wrapping it as a `Tool` (import)
  and reading the registered catalogue out (export) keeps the loop, policy and budget paths
  exactly the ones already tested.
- **What it forecloses:** MCP types in `contracts/`/`domain/`; MCP server lifecycle in the run
  loop or daemon state; a shell-spawned MCP server; MCP as the internal tool representation.

---

## D27 — Configuration is strict: unknown keys fail loudly

- **Date:** 2026-12-28 · **Status:** accepted
- **Decision:** the config and policy TOML schemas reject unknown keys (`deny_unknown_fields`); a
  misspelled or unknown key is a configuration error (exit 3) naming the key, never silently
  ignored.
- **Why:** the loader previously ignored unknown keys (TOML default), so a misspelled
  `max_cost_micros` or `max_total_tokens` silently disabled a spend cap. A safety control must not
  be dropped by a typo.
- **What it forecloses:** forward-compat-by-ignoring. A new key must be added to the schema
  deliberately; the error names the key so a human can fix it.

---

## D26 — Demo tools are a feature, absent from production builds

- **Date:** 2026-12-28 · **Status:** accepted
- **Decision:** `demo.echo`, `demo.secret`, `demo.slow`, `demo.spawn` and the demo provider's
  scripted `TOOL` mode are gated behind a `demo` Cargo feature — on in dev/test builds, off in a
  production build. The demo provider's plain `TEXT` path stays always-compiled as the zero-key
  smoke default, so a build with no credential still runs one deterministic answer.
- **Why:** the demo tools are test stand-ins, not host capabilities; publishing them in a
  production catalogue leaks test surface into the model's tool list. The demo provider itself is
  the honest no-key fallback, distinct from the stand-in tools.
- **What it forecloses:** demo tools in a production catalogue. The black-box suite builds with
  `demo` so its assertions stay.

---

## D25 — The crate is the engine; the binary is a thin host (embed · one-shot · serve)

- **Date:** 2026-12-28 · **Status:** accepted
- **Decision:** innervate ships as one identity over three surfaces, all over the same library core:
  1. **embed** — the `innervate-rs` library API (primary): the host registers typed capabilities
     and calls the run loop in-process.
  2. **one-shot** — `innervate -p "prompt"`: boot in-process, run one loop, render, exit. No
     daemon, no socket, no TUI. The quick-start and live-smoke surface.
  3. **serve** — `innervate start` (a foreground long-running CLI process; the client keeps
     `run`/`status`/`cancel`/`sessions`/`replay`). No systemd/service integration: daemonisation is
     the operator's, exactly like any other foreground process.
- The CLI surface (`commands`, the socket `Transport`/client, single-instance, rendering) is not
  part of the library's public API: it is feature-gated, so a published `innervate-rs` crate
  contains the engine and **no serve code**. Demo tools are gated separately (D26).
- No second repository for the assistant/TUI experience: that is a future consumer project
  depending on `innervate-rs` through the library API (the seam a Rust rewrite of pi.dev crosses),
  not a fork. A Cargo-workspace split (lib + bin + protocol crates) is the documented escape hatch
  if the host surface grows — not the plan now.
- **Why:** the engine is the durable, shared thing; the daemon and the one-shot are two thin ways
  to host it. Publishing the engine without the serve code keeps the crate lean and the embed path
  free of socket/single-instance weight; one identity avoids forking the model.
- **What it forecloses:** serve/client code in the library's default build; a TUI/assistant inside
  this crate; a second repository now.

---

## D24 — Host-side spend limits: token and cost caps at the turn boundary, host-owned pricing

- **Date:** 2026-12-27 · **Status:** accepted (implemented)
- **Decision:**
  1. **Config.** `[limits] max_total_tokens` (cumulative input + output + reasoning tokens per run)
     and `[limits] max_cost_micros` (cumulative micro-units per run); both optional (`None` =
     unbounded). Price table per model: `[pricing."<provider>"."<model>"]` with integer
     micro-units per million tokens — `input`, `output`, `cache_read`, `cache_write` (omitted =
     0). `provider` is the provider identity name (`genai`, or an expert's configured `provider`);
     `model` is the model string as configured (e.g. `openai::test-model`).
  2. **Metering.** Token total = accumulated `input_tokens + output_tokens + reasoning_tokens`.
     Cost = Σ over classes of `ceil(tokens_class × rate_class / 1_000_000)`, integer only (u128
     intermediates, ceiling so spend is never understated, no floats). Reasoning is not priced
     separately — the protocol counts it inside output tokens.
  3. **Enforcement point.** At the turn boundary, before issuing the **next** provider request:
     accumulated tokens ≥ cap or accumulated cost ≥ cap terminates the run. A turn that ends the
     run with its final answer finishes normally even when its own usage crossed the cap (the cap
     bounds further requests; there is no further request). A turn in flight may overshoot; never
     mid-stream. When both caps are exceeded, the token cap is reported first.
  4. **Terminal shape.** `run_failed` with `budget_exceeded` (exit 9) and detail
     `{ cap: "max_total_tokens" | "max_cost_micros", limit, used, usage }`, where `usage` is the
     run's `Usage` totals; the loop appends a `spend_limit` session entry carrying the same
     `{ cap, limit, used, usage }` before the failure (the daemon's D21 `Outcome` records
     `error: "budget_exceeded"`).
  5. **Fail closed on missing usage.** When a cap is set, required counters must be present after
     every completed turn: `input_tokens` and `output_tokens`; `cache_read_tokens` /
     `cache_write_tokens` only when their configured rate is non-zero. Missing or incomplete
     usage terminates as `budget_unenforceable` — new `ErrorCode::BudgetUnenforceable`, wire code
     `budget_unenforceable`, exit **9** (a host budget that cannot be honoured is a limit, not a
     fault; R5's code list gains the row) — with detail
     `{ reason: "usage_unreported", cap, limit }`. Never treated as zero or silently bypassed.
  6. **Pricing completeness at startup.** When `max_cost_micros` is set, every model the config
     can call — the boot `provider_model_id` and each `[[expert]]`'s `(provider, model)` — must
     have a `[pricing]` entry; a missing entry refuses startup as a configuration error (exit 3,
     diagnostic names the unpriced model).
  7. **Zombie `Budget` fields removed.** `max_bytes_in`, `max_bytes_out`,
     `max_subprocess_cpu_ms`, `max_subprocess_memory_bytes` were declared and enforced nowhere;
     they are deleted (no config surface existed). No declared-but-unenforced limit survives.
- **Why:** spend is a host control, not a provider courtesy — tokens are provider-reported, price
  is host-owned. Integer micro-units and a host table keep enforcement deterministic and
  provider-independent; failing closed on unreported usage prevents an unpriced unlimited run.
- **What it forecloses:** floats in cost arithmetic; trusting provider-reported cost figures;
  treating a missing counter as zero; enforcing mid-stream or before the answer turn; running an
  unpriced model under a cost cap; declared-but-unenforced budget fields.

---

## D23 — A provider limit is a recoverable provider state; waiting is a host budget

- **Date:** 2026-12-27 · **Status:** accepted (implemented)
- **Decision:**
  1. A provider-signalled limit is classified as its own state, never `internal`: HTTP 429 (reason
     `rate_limited`), and HTTP 402 when the provider body names a pacing/quota condition such as
     `in_flight_budget_exhausted` (that reason is carried through). Any other HTTP 402 (e.g.
     `insufficient_credits`) is an **unrecoverable** refusal and is not retried. Every other
     failure (5xx, transport, mid-stream close) stays `internal` (D21).
  2. New `ErrorCode::ProviderLimited` (`provider_limited`) and a new exit code **10** — a provider
     limit is neither an internal fault (1) nor a host budget overrun (9). R5's code list and R1's
     exit table gain the row. A run that terminates on a provider limit ends as `run_failed` with
     that code (and, per D21, a session `Outcome` error); the detail carries the reason, the wait
     the provider required, the budget, and the provider's raw payload kept opaque.
  3. Waiting is opt-in and bounded by the host: `[limits] provider_retry_budget_ms`, a cumulative
     wait budget per run, default **0** (a limit is surfaced as `provider_limited`, the run does
     not sleep unless the host grants wait). When a recoverable limit arrives and the required
     wait fits the remaining budget, the loop emits a `provider_limited` run event and a
     `provider_limited` session entry (`{ reason, wait_ms }`), waits, and retries the same turn.
     `Retry-After` (delta-seconds) and `retry-after-ms` are honoured; neither present (or
     unparseable) falls back to a fixed 1000 ms wait. A required wait larger than the remaining
     budget does not sleep and does not emit a pause — it terminates as `provider_limited`.
  4. The wait is cancellable: `cancel` during a wait ends the run as `run_cancelled` (exit 8)
     without issuing the retried request.
- **Why:** the provider's pacing signal is not breakage; whether the host is willing to wait, and
  for how long in total, is policy. Defaulting the budget to 0 keeps the default fail-closed and
  silent — no surprise multi-minute sleeps — while making the refusal a typed, scriptable outcome.
- **What it forecloses:** collapsing a 429/402 into `internal`; retrying forever or retrying
  against the provider's stated wait; retrying an unrecoverable quota refusal; sleeping through
  cancellation; reading the provider's raw metadata into new typed fields.

---

## D22 — A refused call is a result the model sees; budgets and cancellation stay terminal

- **Date:** 2026-12-01 · **Status:** accepted (amends the *reading* of R20, not its intent)
- **Decision:** a call refused at admission (unresolvable resource, policy denial, denied/expired
  approval) or failing in execution (tool error, refused transform) is committed as **that call's
  typed result** — a `tool_finished` whose output is `{ "error": { code, message, detail } }` — and
  the run continues. The refused call never executes and never "starts" (`tool_started` is not
  emitted). Cancellation and the host's budgets (`max_turns`, `max_tool_calls`, the run's wall
  deadline) stay **run-level terminals**; a tool's own deadline is the tool's result.
- **Why:** this is what an agentic loop requires and what every comparable assistant does — the
  model must see `policy_denied`/`tool_failed` to adapt, and R20's own clause says a no-op teaches
  it to invent success. The old behaviour collapsed "distinct error code" and "run dies" into one,
  which R20 never asked for; the run-fatal reading was an implementation choice. A non-interactive
  client now answers **no** explicitly instead of dropping the connection, so the refusal is
  immediate rather than a bounded wait.
- **What it forecloses:** aborting a run on the first recoverable tool error; reporting a call as
  "started" when it was refused; a `no-op` success for anything the host refused.
- **Consequences:** the exit code reports the **run**, not the refusal (a run that absorbed a
  `policy_denied` and answered exits 0; the code is in the stream and the session log). A refusal is
  bounded by the same turn/tool budgets as any other call, so probing is not unbounded.

---

## D21 — A failed run is recorded, and a provider failure is `internal`

- **Date:** 2026-12-01 · **Status:** accepted
- **Decision:** two corrections found by the agentic-loop suite:
  1. **A failed run writes a terminal session entry.** `SessionEntryKind::Outcome` gains an optional
     `error: Option<ErrorCode>`; the daemon's run driver writes it for every `RunFailed` (one place,
     since every failure funnels through the event stream). `SessionState` gains `failed`. Before
     this, replaying a failed run showed a log that simply stopped — a budget or policy failure was
     indistinguishable from a crash.
  2. **A provider transport failure is `ErrorCode::Internal`** (exit 1), not `ToolFailed` (exit 7).
     A broken provider stream is not a tool failing: `tool_failed` is a tool's answer, `internal` is
     "the dependency or our side broke", and R20 requires provider/network failure to stay
     distinguishable from a policy denial and from tool failure.
- **Why:** the audit trail must answer "how did this run end" for *every* run, and the exit-code
  table is a scripting contract: a 429 from a provider is not a tool defect.
- **What it forecloses:** treating a failed run as "no outcome" in replay, and overloading
  `tool_failed` for anything that is not a tool.

---

## D20 — `provider_base_url` is a product setting: local model servers are first-class

- **Amended by D34 (2026-12-29):** `provider_base_url` is now **required** for `provider = "genai"`; the adapter's built-in endpoint is no longer an implicit fallback.
- **Date:** 2026-12-01 · **Status:** accepted
- **Decision:** the configuration accepts `provider_base_url` (env `INNERVATE_PROVIDER_BASE_URL`,
  which outranks the file like every other environment layer). The `genai` adapter, when the value
  is present, replaces only the **endpoint** through genai's own `ServiceTargetResolver`; auth and
  model resolution are untouched, so a per-request model selection still cannot fall back to
  another provider's credential.
- **Why:** the stack was chosen for provider neutrality (D6), and the common local runtimes —
  Ollama, llama.cpp, vLLM, LM Studio — all expose the OpenAI-compatible protocol on a
  configurable base URL. Treating that as a test-only hook would mean shipping a test seam users
  would want, and then hiding it. It is also what makes an honest end-to-end suite possible: the
  black-box tests drive the **real** adapter against a scripted local server instead of a
  test-only provider.
- **What it forecloses:** a separate "local provider" adapter (genai already normalises the
  protocol), and any notion that the base-URL override weakens credential handling — it changes the
  endpoint only.
- **Safety note (owner, 2026-12-01):** the agentic-loop suite must stay inside its sandbox — every
  such test sets `allowed_roots` to its own temp dir, runs with `confinement = "landlock"`,
  denies network and process execution, and asserts the daemon reports `confined`. A product bug
  must fail the test, not touch the host.

---

## D19 — The runtime directory is the instance identity; clients announce it and the daemon logs

- **Date:** 2026-12-01 · **Status:** accepted
- **Decision:** single-instance (D1) is scoped to the **runtime directory**, and that scope is now
  visible instead of implicit:
  - a client reports the daemon it reached — `target instance <id> at <socket>` on stderr, and
    `socket:` in `status` — so two runtimes can never be confused silently (R1: stderr carries
    operator messages, stdout stays the result);
  - the daemon logs one line per request and per run terminal (`request #N runs.start`,
    `run <id> started|finished|failed|cancelled`) through the diagnostics contract. Never the
    prompt, never a tool payload (R21).
- **Why:** the failure mode reported in practice was not "two instances must be impossible" but "I
  cannot tell which one I am talking to, and the daemon looks dead". Making the boundary legible is
  cheaper and more honest than removing the capability.
- **What stays, deliberately:** two runtimes *can* coexist under different `XDG_RUNTIME_DIR` values.
  That is the isolation seam the whole black-box suite depends on (every test gets its own runtime
  directory and socket), and the seam an embedder will need. Removing it would mean a global
  per-user lock plus a test-only override — more machinery for a property v1 never used.
- **Volume and colour:** `INNERVATE_LOG=trace|info|warn|error|off` (default `info`) and
  `INNERVATE_COLOR=auto|always|never` (default `auto`: a TTY and no `NO_COLOR`). `trace` adds one
  line per registry `register`/`get`/`contains` through the registry's own trace hook — the
  diagnostic names the type, so "what was registered when" and "who resolved what" are answerable
  from the terminal. Boot logs one line per module (`registered <name>`) and the readiness line
  (`listening on <socket> (instance …, protocol v1)`), so the process timeline is visible without a
  debugger. Colour is presentation only: a non-TTY or `NO_COLOR` gets plain lines, and nothing
  parses the coloured form. A five-row ASCII wordmark is printed on `start` when stderr is a
  terminal (`INNERVATE_BANNER=auto|always|never`), after one blank line, so a foreground daemon is
  recognisable at a glance while a supervised or piped start stays plain lines. Every log row is
  `timestamp level module message` with a UTC `YYYY-MM-DDTHH:MM:SSZ` stamp and no repeated product
  name: the banner names the process, the timestamp makes the timeline sortable.
- **What it forecloses:** instance *discovery* or named instances (still D1): no registry of daemons,
  no `--instance` selector, no cross-directory routing. A future multi-instance feature is a new
  decision, not a change to this one.

---

## D18 — A budget overrun is exit 9, not "internal"

- **Date:** 2026-12-01 · **Status:** accepted
- **Decision:** `ErrorCode::BudgetExceeded` maps to a **new exit code 9** instead of `1`
  (internal). R1's table gains the row: `9 = budget exceeded` — an operational limit the host set
  (turns, tool calls, wall time, bytes) was reached.
- **Why:** exit `1` says "something is broken"; a consumed budget says "your policy worked". Every
  other deliberate refusal already has its own code (`5` denied, `6` approval, `7` tool failure),
  and scripts that branch on exit codes could not distinguish a fault from a limit. The machine code
  in the JSON envelope already distinguished them; the process-level signal did not.
- **What it forecloses:** reusing exit `1` for "any failure we did not classify", and folding budget
  exhaustion into `7` (a tool failure would then hide a host-imposed limit, and a run that never
  reached a tool would report a tool failure).
- **Also records:** the run-level wall deadline (`run_deadline_ms` → `Budget::max_wall_time`) was
  carried in the config but never enforced by the loop; it is now checked at the turn boundary, and
  a tool's own deadline is the smaller of its configured deadline and the run's remaining time, so
  no tool can overshoot the run.

---

## D17 — A singleton that fails is logged, swapped for its null object, and the app keeps serving

- **Date:** 2026-12-01 · **Status:** accepted · **implemented in S6b** (`components/containment.rs`,
  `components/guarded.rs`, `components/null.rs`; `panic = "unwind"` in `Cargo.toml`)
- **Decision:** strictness where it can be enforced mechanically, containment where it cannot.
  1. **Orchestration is strict.** Any JigsawFlow singleton (a module registered in `boot.rs`), the
     code that calls one, and business logic in general have **no panic points**: every path has an
     explicit nice and non-nice branch, a failure is a typed error (`R5`) plus a log line, and
     `unwrap`/`expect`/`panic!`/`todo!`/`unimplemented!` are denied in non-test code by a crate-level
     lint gate. Panic is never control flow.
  2. **The registry never answers "absent".** `boot.rs` registers a **null object for every contract
     type first** (`R8`'s null-object rule, made the default), then replaces it with the real module
     when construction succeeds. `get` therefore always returns something that fills the contract,
     and no caller branches on presence: a missing, failed or retired module *is* its null object,
     whose every method returns `capability_missing` with the module named. Boot logs the failure and
     continues.
  3. **A panic is contained at the singleton boundary and the singleton is retired.** Each module is
     wrapped once, at construction, in a guard holding its slot. A call into it runs under
     `catch_unwind`; on panic the guard logs an error through the injected diagnostics contract,
     **drops the instance and swaps the slot to that contract's null object**, and returns
     `internal { module }`. Later calls reach the null object and fail closed as
     `capability_missing`. The real instance is never touched again — "log, isolate, retire, keep
     serving".
  4. **Nothing is retried and nothing is rebuilt.** There is no health state machine, no recovery
     loop, no re-registration of a retired module in the same process, and no nested containment.
     A retired singleton is retired until restart. This is the deliberate limit: the mechanism must
     never become a place where a bug hides ("panic of panic of panic").
- **Why:** this is a daemon serving concurrent runs and its singletons are assumed reliable by
  construction — battle-tested wrappers, small adapters, plain logic. The containment exists for the
  ones that are not, without asking every call site to check, retry or branch: correctness lives in
  the wrapper and the null object, so the rest of the application stays ordinary code.
  The three pieces are independent, which is why they are separate cards: the lint gate pays off even
  with no containment, the null-object default pays off even without panics, and the swap pays off
  only when the first two hold.
- **Load-bearing note on `panic = "abort"`:** the swap mechanism requires unwinding (`catch_unwind`
  is a no-op with abort). This design does **not** forbid `panic = "abort"`; choosing it deliberately
  forfeits clause 3 (a panic anywhere ends the process) while clauses 1, 2 and 4 stand unchanged.
  Record whichever profile is chosen beside the profile, so the trade is visible rather than
  accidental.
- **What the swap cannot reach:** `singleton-registry` replaces atomically but keeps existing `Arc`s
  valid, and the run loop holds its collaborators as injected fields — so a registry-level swap alone
  would never reach the call sites. The guard must own the slot (`RwLock<Arc<dyn Trait>>` inside the
  wrapper, or `arc-swap`), and may *additionally* re-register the null object so the registry tells
  the same truth. Any component that caches a contract value outside its guarded slot is outside the
  mechanism.
- **Residual, documented rather than promised away:** allocation failure aborts, stack exhaustion
  aborts (or faults), a panic while already panicking aborts, and a panic in `Drop` during unwinding
  aborts. Panic-unwinding still runs drop guards, so a contained panic in a tool call still SIGKILLs
  its process group (`D9`) — containment composes with reaping instead of bypassing it.

---

## D16 — A tool's out-of-band accounting rides a reserved `$meta` envelope, never model-visible text

- **Date:** 2026-12-01 · **Status:** accepted
- **Decision:** a tool whose result carries accounting the model must not pay for may return an
  object with a reserved `"$meta"` key. The run loop lifts that value into `ToolResult.meta`,
  strips the key from the output that enters the transcript, and — when the envelope carries a
  `usage` block that deserialises as `Usage` — accumulates it into the run's totals at commit
  time (R25). The convention exists for the reasoning-only expert (S5/D10): its provider usage is
  the parent's delegated spend, so the parent's `RunFinished.usage` must include it, while the
  model must never see accounting it did not ask for. `ToolResult.meta` already existed (always
  `None`); this fills it without changing the `Tool` contract.
- **Why:** the alternatives are worse. A second `Tool` method (`fn usage(&self) -> Usage`) widens a
  deliberately narrow contract for one tool; putting the counters in the output text makes the
  model pay tokens for them and lets a tool lie in the same channel as its data; teaching the loop
  each tool's accounting shape would couple it to concrete tools (R7). A single reserved key is a
  shape convention the loop can apply uniformly, keeps the output the model sees exactly the
  answer, and records the same envelope in the audit log beside the result (R26).
- **What it forecloses:** ordinary tools using `"$meta"` as a data field (it is reserved), and any
  expectation that `meta` is part of the model conversation — it is a loop side channel, not
  content. A malformed `usage` block is **ignored**, not guessed or defaulted: accounting is not a
  gate, and a wrong number is worse than no number.
- **Requires:** nothing new in the contracts. The key is stripped even when its value is not an
  object, so it cannot leak through a malformed envelope.

---

## D15 — Bounded parallel fan-out: pure planning, atomic admission, declared-order commit

- **Date:** 2026-12-01 · **Status:** accepted
- **Decision:** a multi-call model message is executed in **waves** chosen by a pure planner
  (`domain/concurrency.rs`). A call is eligible to share a wave **iff** it is declared `ReadOnly`
  and `idempotent`; every `Write`, every `Destructive` call and anything without a declared
  idempotence is its own barrier wave (`Solo`). The planner emits maximal runs of consecutive
  eligible calls, so two reads of the same resource may overlap (read-vs-read cannot conflict) and
  no read is ever placed next to a barrier. An unrecognised future effect class is serialised — the
  rule is *declared*, not inferred (R23). Admission is **atomic for the batch**: canonical
  resource resolution, `policy.authorize` and approval resolution run for every call, in declared
  order, before any execution; one denial, expiry or unresolvable resource fails the run with the
  first call still unexecuted. This is a deliberate behaviour change from the serial loop (which
  had already executed call 1 when call 2 was denied) and the fail-closed improvement the batch
  admits. Execution then proceeds wave by wave: `ToolStarted` is emitted at launch in declared
  order, a `Semaphore` bounds in-flight work at `max_outstanding_calls` (default `4`, `Some(1)` is
  serial, `Some(0)` is a config error), and `FuturesOrdered` commits in declared order — transform,
  `ToolResult` append, transcript push, `ToolFinished`. Nothing is emitted or appended from inside
  a concurrent future, so the event and session sequences are identical under any cap. The first
  error **in commit order** fails the run (a denial keeps `policy_denied`, a tool failure keeps
  `tool_failed`, a cancellation keeps `cancelled`); remaining futures are dropped and the process
  supervisor's drop guards reap their groups (D9). Cancellation is one token and one
  `RunCancelled`, never one per call. Whole-batch `max_tool_calls` admission happens up front
  too.
- **Why:** parallel reads are the cheap part of latency; writes are where order is semantics. The
  planner being pure means the ordering rule is unit-testable without an async runtime, and the
  conservative eligibility rule means a new tool cannot accidentally acquire concurrency by being
  mislabelled — it must declare both properties. Declared-order commit is what keeps replay and
  the wire stream honest: timing changes, the record does not. Atomic admission closes a real
  fail-closed gap: today a batch can execute its first call and only then discover that the second
  is forbidden, leaving a partial effect with no authorising decision for the remainder. Pulling
  approvals forward has the same shape — the human is asked about the whole batch before any of it
  runs. `Some(1)` preserves today's *execution* serialism (the `ToolStarted` events for a wave are
  emitted at launch, so the event sequence still differs from the old strict interleaving, which
  is why determinism is asserted against the same committed order, not against the pre-D15
  stream).
- **What it forecloses:** parallel writes, speculative execution of an unauthorised call, ordering
  inferred from completion order, per-call cancellation events, and an unbounded fan-out (the cap
  is a ceiling, defaulted and clamped). It also forecloses treating effect metadata as authority:
  the planner only *schedules*; policy still decides per call during admission.

---

## D14 — A session log is one append-only file per run, and replay is a read of that file

- **Date:** 2026-12-01 · **Status:** accepted
- **Decision:** storage is split in two contracts. `Session` stays the single append-only log the
  run loop writes to (`append`/`entries`, no async, no database); a new `SessionStore` opens the
  log **for one run** and reads recorded runs back (`open`/`recorded`/`replay`). The loop holds the
  store and calls `open(&request.run_id)` when the run starts — so the run's identity travels in
  `RunRequest`, not inferred from the transcript, and two concurrent runs never share a file. Memory
  stays the default (one shared log, nothing on disk, `sessions` empty after a restart); the null
  object implements both traits; `NullSession`, `MemorySession` and the new
  `facades/session_file.rs` are the three implementations. The file store writes NDJSON under
  `$XDG_STATE_HOME/innervate/sessions/<run_id>.ndjson` (`0700` dir, `0600` files, `create_new` then
  append), validates a run id before it becomes a filename, and has no `fsync` per entry.
  `sessions.list` is the union of the live registry and the store's recorded runs; `replay <run_id>`
  is a **client-side read** of the log that prints one event envelope per entry.
- **Why:** R26 asks for an audit log that survives a restart and for a deterministic replay — not
  for a session *service*. A trait-opened per-run file keeps the loop's write path synchronous and
  cheap, keeps every OS call in the facade (R7), and makes "who is this log about?" a property of
  the request rather than of whichever process wrote it. The record is one flat, internally tagged
  entry so a `jq` can read it; the policy snapshot is recorded once per run because a decision
  without its rules cannot be re-read after the host edits the profile. The durability trade is
  deliberate: an `fsync` per entry would put a disk round trip in the run loop, so the reader
  tolerates exactly the crash case (a final line without its newline) and `replay` refuses a hole
  in the middle — a shorter run reported as complete would be a lie, while an unrelated I/O failure
  must not convert a finished run into a failed one. Replay therefore re-emits the recorded
  **order**, not the wire stream: no text deltas, no timings, no interleaving. It does not reproduce
  races, and the docs say so (R26).
- **What it forecloses:** mutating, rewriting or rotating a log in place (append-only, one file per
  run); a daemon-side `replay` (it needs no provider, tools, clock or socket — and therefore works
  with the daemon stopped); per-entry durability guarantees (the page cache is the horizon); and
  memory-mode `sessions` after a restart (a memory store records no run identity — nothing to list).

---

## D13 — The client answers approvals; standing answers stay client-side and every resolution is audited

- **Date:** 2026-12-01 · **Status:** accepted
- **Decision:** the approval path has two halves with one owner each. The **daemon** asks (one
  `ApprovalRequired` per gated call, a token, a bounded wait) and never decides; the **client**
  decides. `run` renders the request on stderr (tool, canonical resource, effect class, policy
  reason, a credential-redacted argument summary) and reads one line from a real terminal: `y` →
  `approved`, `a` → `approved_for_run`, `n` → `denied`. "Allow for the rest of the run" is a
  **client-side standing answer** keyed by tool + canonical resource: the daemon still asks for every
  call (it has no per-run grant to hand out) and the client answers matching requests
  `approved_for_run`, so the log shows the standing answer rather than pretending each call was
  decided fresh. `--auto-approve` answers `auto_approved` — an explicit host choice, never a
  default. `--non-interactive`, `--json`, piped stdin or a closed stdin never prompt: the run fails
  closed with `approval_required` (exit 6); a human denial exits `policy_denied` (5). The loop
  appends a `SessionEntryKind::ApprovalResolved { call_id, outcome }` entry after each gate, so the
  append-only log can say **who** allowed a gated call (`approved` / `approved_for_run` /
  `auto_approved`) or that nobody did (`denied` / `expired`).
- **Why:** R20 makes the approval a question, and a question is only fail-closed if the asker cannot
  answer it on the human's behalf. Keeping the standing answer in the client means no new daemon
  state, no protocol negotiation of "grant" lifetimes, and no way for a reconnecting client to
  inherit a grant it never gave. The prompt budget (`approval_wait_ms`) is surfaced rather than
  re-implemented: when it runs out the client sends nothing and the daemon's own expiry wins, so
  there is exactly one deadline. The audit entry is a deliberate extension of R26's "policy
  decision" record: recording only the *request* (the existing `PolicyDecision` entry) would make
  an auto-approval indistinguishable from a human one after the fact.
- **What it forecloses:** daemon-side approval grants (a later `allow-for-run` cannot skip the ask),
  prompting when there is no terminal (there is no "assume yes on a pipe" mode), and treating
  `--auto-approve` as provisioning a policy profile — it is a per-run flag, visible in the log, and
  it changes nothing about which calls the policy gates.

---

## D12 — The kernel boundary is applied by the daemon, before the async runtime, and it reports what it enforced

- **Date:** 2026-12-01 · **Status:** accepted
- **Decision:** confinement is a `Confinement` contract with one Landlock implementation
  (`facades/confinement.rs`). The daemon applies the ruleset **on its own startup thread, before
  `main` builds the tokio runtime** (`main` → `commands::start::prepare`), and never in a
  component, a tool or a per-child `pre_exec`. The ruleset is derived from the host-owned snapshot
  and is deliberately narrow: read on `allowed_roots`, write only when the run is not `read_only`,
  read-write on the daemon's runtime directory and the run-scoped temp root, `read`+`execute` on the
  policy's executables, `read`+`execute` on the dynamic loader's library directories, read-write on
  `/dev/null`. Once applied, the state is reported (`runtime.status`, `tools.list`) as
  `confined` / `partial` / `unavailable` / `off` with the negotiated ABI, so the host can never be
  told a boundary exists when the kernel declined one. A policy with `require_confinement = true`
  turns `unavailable` and "no `allowed_roots`" into a refusal to start (R20); `confinement =
  "landlock"` alone is a preference and reports the honest `unavailable` if the kernel has no
  Landlock.
- **Why:** R15 says the transform pipeline is data governance, not the perimeter, and that the real
  perimeter is the OS. Two facts decide the application point. First, Landlock's
  `landlock_restrict_self()` confines the **calling thread** and anything it creates afterwards;
  `all_threads()` is Landlock ABI v8, newer than the kernels this crate targets (the reference
  machine negotiates ABI v6 on 6.12). Applying it after the runtime exists would confine one worker
  thread and leave the rest of the daemon unrestricted — a guarantee that would hold or not
  depending on which thread the scheduler picked, which is worse than no guarantee because it is
  reported as one. Second, `Command::pre_exec` is `unsafe`, and the crate denies `unsafe_code`; a
  per-child application would therefore have to relax the lint to gain nothing, because a forked
  child inherits the parent's Landlock domain anyway. Loading config and policy **before**
  `restrict_self` and handing them to the daemon is part of the same decision: a confined daemon
  cannot re-read a config file outside its roots, so the second read must not exist. The rest of the
  ruleset is the minimum a dynamically-linked child needs, learned the hard way: `execve` requires
  `ReadFile` on the binary as well as `Execute`, and the kernel checks `Execute` on the ELF
  interpreter, so the loader's library directories are granted both.
- **What it forecloses:** per-run (as opposed to per-daemon) confinement — the boundary is fixed at
  daemon start, so a host that wants different roots per run must start the daemon with that policy;
  relaxing the ruleset after start (Landlock only tightens, which is the point); network confinement
  (`http.get`'s connect-time decision remains the egress authority — a later card may add Landlock's
  TCP rights); and any tool authority that needs a path outside the startup rules, including
  re-reading config. It also forecloses treating `confinement = "landlock"` as a promise: on a
  kernel without the LSM the daemon serves unconfined and says so, so a host that needs the promise
  must set `require_confinement`.
- **Requires:** the `landlock` crate (0.4), the safe front end to the syscalls. Kernel facts
  verified on the reference machine: Landlock is in the LSM list, `landlock_create_ruleset(NULL, 0,
  LANDLOCK_CREATE_RULESET_VERSION)` reports ABI v6, and the refusal of an open outside the allowed
  roots is `EACCES` from the kernel (the S4d tests assert exactly that, from plain `std::fs`).

---

## D11 — `http.get` decides egress at connect time on a pinned address, never on the URL string

- **Date:** 2026-12-01 · **Status:** accepted
- **Decision:** one narrow `Tool` (`http.get`) over one pure `Network` contract, implemented by
  `facades/network.rs`. A fetch parses narrowly (absolute `http(s)`, no userinfo), checks the
  scheme against a host-owned allow-list, **resolves the host itself**, refuses the whole name if
  *any* returned address is loopback, private, link-local (including `169.254.169.254`), CGNAT,
  unique-local, deprecated site-local, multicast, unspecified or broadcast, and then **pins one
  approved `SocketAddr`** for the connection. Redirects are never followed (a 3xx is
  `tool_failed` / `kind: "redirect_refused"`), proxy environment variables are never consulted
  (`no_proxy()` plus no `system-proxy` feature), the body streams and is cut at the cap with a
  `truncated` flag, and response headers are filtered to a canonical allow-list. The policy
  snapshot carries the host-owned gates — `network_allowed` (default false), `allowed_hosts`
  (exact, case-insensitive), `allow_plaintext_http` (default false), `max_response_bytes` and
  `network_timeout_ms` — into `ResourceLimits`, so the tool refuses before the transport and the
  limits are never the tool's own guess.
- **Why:** R18 says URL validation alone misses exactly the cases that matter — a redirect to
  loopback, a DNS answer that rebinds between check and connect, an IPv6 local range, an ambient
  proxy, a metadata endpoint. The only address a URL check can be wrong about is the one the socket
  dials, so the decision has to happen there: resolve, filter the union, and connect to the exact
  address that was filtered. Filtering the union (rather than picking a "good" answer) means a
  mixed DNS reply is a refusal, not a coin flip; pinning means a second lookup cannot move the
  target. Refusing redirects outright is cheaper and safer than re-validating each hop, and the
  canonical header form keeps the peer from using headers as a channel (R14/R15). Putting the
  host/cleartext rules in the snapshot keeps one authority (R13) — the facade re-checks the address
  as a second, independent layer and never falls back to an unvalidated connection (R20).
- **What it forecloses:** proxy support (a host that wants one must add an explicit, policy-owned
  proxy — never an environment variable); HTTP methods other than `GET`, request bodies and
  model-chosen request headers (that is a different capability with its own decisions); automatic
  redirect following; content-negotiation-based access to non-public address spaces (a host that
  needs an internal service needs its own explicitly permitted path, not a relaxed default); and
  treating the response headers as a general-purpose channel.
- **Requires:** `reqwest` with no default features (`rustls`, `stream`) — the smallest client that
  can disable redirects, pin a resolved address and stream a body; no cookie, HTTP/2 or system
  proxy feature is enabled. A test-only resolver seam (and a similarly named local-peer seam) exists
  for the R30 fixtures; `boot` uses neither.

---

## D10 — Secondary model queries ("experts") are reasoning-only tools, never nested runs

- **Date:** 2026-12-01 · **Status:** accepted
- **Decision:** an *expert* is a narrow `Tool`, not a second run loop. Its `execute` issues **one
  `ModelRequest` with an empty `ToolCatalog`** against the same `Provider` contract, and returns a
  canonical, capped text answer. Concretely, and by construction rather than by a counter:
  - **no tools** — an expert has no filesystem, process, git, network or expert capability; the
    parent supplies every piece of material in the call's arguments;
  - **no recursion** — an expert cannot consult another expert, so delegation depth is exactly 1;
  - **no nested `RunService`, no nested policy snapshot, no nested approval** — the parent loop
    authorises the expert call like any other call, and `R22`'s state machine stays the only loop;
  - **parallelism is the parent's batch fan-out** — two expert calls in one model message run
    concurrently with any other independent call in that message, and all results fan in to the
    next `Request` (R23);
  - **the answer is all the parent sees** — the expert's transcript, intermediate reasoning and
    internal turns never enter the parent's context; `reasoning_tokens` are recorded, hidden
    reasoning content is not portable text (R25);
  - **it hands work back, never down** — an expert's result may be a *work order*: what the parent
    should do next, or which expert it should consult next. The parent decides and acts; the expert
    gets no follow-up turn of its own and cannot address another expert directly. Delegation is
    therefore a **linear sequence of parent-bounded hand-offs**, not a tree — longer work progresses
    by the parent carrying state forward into the next call, not by the delegation going deeper;
  - **effect declaration is honest** — an expert tool declares the `read_only` class with
    `external_network: true`, `credential_bearing: true` and `idempotent: false` (a model call is
    not retry-safe), and is budget-gated;
  - **it may never substitute for retrieval** — reading material is `fs.read`/`git.read`; paying a
    model to fetch bytes is a loss under the token-economy directive, so expert charters say so in
    their "when not to use" clause (R12).
- **Why:** reasoning-only is what makes delegation safe *and* cheap. Because the expert can touch
  nothing, there is no authority to infer, clamp or escalate: R13's "the model can never raise its
  own permissions" holds transitively without intersection rules, the approval bridge needs no
  child-run keying, and the audit record for a delegated turn is one `ToolResult` plus the
  parent's rolled-up usage (R25/R26) instead of a session tree. It also keeps one loop (R22),
  which is the invariant that makes replay and cancellation tractable.
- **Why sequential rather than recursive:** a work item is *passed*, not *descended into*. The
  chain lives in the parent's transcript and the run's existing budgets `(max_turns`,
  `max_tool_calls`, `max_wall_time)`, so there is no new termination construct to get wrong, replay
  stays a single linear log, and the parent remains the only authority at every step. An expert's
  work order is **data, not an action**: it is untrusted text like any tool output (R15), and the
  call it motivates is authorised and executed from scratch, so advice can never become a granted
  permission. The cost is explicit too — each expert call is stateless and must be re-briefed, so
  the parent pays for carrying the state; that is the price of not maintaining hidden nested
  context, and it keeps cost growth linear in the number of hand-offs.
- **What it forecloses:** a "worker" expert that executes tools on the model's behalf — that is a
  different capability (it needs clamped policy inheritance, approval escalation, depth and
  fan-out caps, and a tree-linked audit log) and needs its own decision; an orchestrator that emits
  an explicit dependency graph — dependencies remain implicit in turn boundaries, the model is the
  planner; expert-to-expert messaging, and any recursion or tree of delegation — a chain is linear
  by construction; persisted expert conversations reused across calls (each call is stateless, so a
  continuation store is out of scope); and treating experts as a retrieval shortcut.
- **Requires:** a typed model selection on `ModelRequest` (R6's provider axis) so an expert can run
  a cheaper model than its parent; the `genai` adapter must honour it and must accept a request with
  no tools. Expert profiles (charter, system prompt, model, output cap, budget ceiling) are
  host-owned config, not model-supplied.
- **Seam status (2026-12-01, S4e):** implemented, not yet composed. `ModelRequest::selection`
  (`Option<ModelSelection>`) overrides the boot model per request; an empty `ToolCatalog` publishes
  no tool definitions and streams text only; the selection is recorded in the session log. A
  request naming an unregistered provider fails closed (`capability_missing`). S5 composes this
  seam as a `Tool`; no further adapter change is required.
- **Implemented in S5 (2026-12-01, commit `5f834fc`):** `domain/expert.rs` holds the host-owned profile; the
  `[[expert]]` config tables become `expert.<name>` tools (`components/tools/expert.rs`), each one
  a single `ModelRequest` with an empty catalogue, the profile's selection, no continuation state
  and a byte-capped answer. The published description is the charter plus a mandatory "Not for:"
  clause, the effect is `read_only` with `external_network`/`credential_bearing` and
  `idempotent: false`, and the call is policy-gated by name like any other. The provider's usage
  rides the reserved `$meta` envelope into the run's totals (D16).

---

## D9 — `process.run` is argv-only with a group-killing supervisor; a tool declares its resource

- **Date:** 2026-12-01 · **Status:** accepted
- **Decision:** `process.run` and `git.read` execute through a `Process` contract implemented by
  `facades/process.rs`. The supervisor spawns `argv` directly (no shell), in a fresh process group,
  with a cleared environment replaced by a scrubbed map, stdin null unless bytes are supplied, and
  stdout/stderr capped per stream. A cancel or deadline SIGTERMs the group, SIGKILLs it after a
  short grace and reaps it; a dropped future SIGKILLs the group from a drop guard. The executable
  allow-list, the per-stream output cap and the process deadline ride the policy snapshot into
  `ResourceLimits`, and a tool now declares the argument that names its resource through
  `Tool::resource_field` (`path` for the file and git families, `cwd` for `process.run`).
- **Why:** R16 calls the tool a controlled escape hatch, not `bash` renamed, and R23 requires the
  cancellation token to reach the process supervisor. A dropped child does not kill descendants, so
  group termination — not `Child::kill` — is the only honest guarantee. The process rules must come
  from the same immutable snapshot that decides everything else (D8); a facade-level allow-list
  would be a second authority. Checked *before* the supervisor is touched, a refusal runs nothing,
  and a deadline is reported as `tool_failed { kind: "process_timeout" }` rather than an empty
  success (R20).
- **What it forecloses:** shelling out (`sh -c …`) anywhere in the tool layer; per-tool executable
  lists that bypass the profile; and a `process.run` that inherits the daemon's environment,
  credentials, stdin or stdout. A shell is refused as `argv[0]` even when the host allow-listed it.
  `nix` is the one new dependency, justified in `docs/reference.md`: `libc::killpg` is an `unsafe`
  call and the crate denies `unsafe_code`.

---

## D8 — Resources are canonicalised before authorisation; caps ride the snapshot

- **Date:** 2026-12-01 · **Status:** accepted
- **Decision:** a tool call's resource (`path`) is resolved to a canonical absolute path by the
  `Fs` contract **before** the policy decides, the policy receives that canonical resource plus the
  tool's declared effect, and the tool then executes on the canonical path. Byte/entry caps travel
  from the `PolicySnapshot` into `Tool::execute` as `ResourceLimits`; the facade applies them while
  reading, never after buffering.
- **Why:** R15 is explicit that a string check does not make `fs.read` safe — symlinks, `..`,
  mount points and TOCTOU survive it. Authorising the canonical resource and opening the object
  dirfd-relative (`cap-std`) makes the check and the open refer to the same object. Caps in the
  snapshot keep the per-run host data the single source of authority: a per-boot facade limit would
  be a second authority that silently diverges from the profile.
- **What it forecloses:** tools that open paths on their own authority; a policy engine that only
  sees the model's spelling of a path; and per-tool limit configuration that bypasses the profile.
  Relative paths may not climb above the run's base directory; absolute paths are decided by
  `allowed_roots` alone (`None` = no resource rule, the documented permissive default).

---

## D7 — Milestone scope boundary (first commit)

- **Date:** 2026-12-01 · **Status:** accepted
- **Decision:** The first commit ships the JigsawFlow shape, the domain types, the contracts, boot
  and the run-loop state machine against a scripted fake provider — and **nothing else**. No CLI
  surface, no socket, no TypeScript suite.
- **Why:** the shape is hard to change later; land it whole first (R7). The loop's correctness
  depends on the domain types, not on loop code, so those are the first thing pinned.
- **What it forecloses** (deferred to later milestones, not silently assumed):
  - the `genai` adapter and `--features provider-genai`;
  - concrete tools (`fs.*`, `process.run`, `git.read`, `http.get`) and their facades (process
    supervisor, network), plus any Landlock confinement (R12, R15, R16, R18);
  - `python.run` (R17 — deferred by the proposal);
  - the MCP adapter (R19);
  - file-backed sessions and replay (R26 — `Session` and its memory/null split land, the file
    implementation does not);
  - the approval CLI (only the contract and domain state land);
  - the config **loader** facade (the schema + precedence resolver land; reading env/file is the
    CLI milestone's work).

---

## D6 — Provider is a contract; the loop is ours (resolved: ADOPT genai)

- **Date:** 2026-12-01 · **Status:** accepted
- **Decision:** `Provider` is a trait in `contracts/`. `genai` ships as a feature-gated adapter
  (`provider-genai`); `rig-core` is a fallback only if a provider gap forces it. `rig-agent` is not
  adopted — its loop leaves exactly the gap this crate fills (authorise → approve → execute →
  transform → audit), and wrapping it would make our public API a competitor's shape.
- **Why:** the provider protocol is not written from scratch, but the *loop* is ours. The spike
  (report stem `2026-12-01-01-v4-pro-innervate-provider-spike`) established that `genai` 0.7.6
  exposes raw per-delta argument fragments with no per-call completion signal — the R22 hazard. The
  contract therefore **owns the accumulator**: key by `call_id`, first non-empty name wins,
  concatenate argument fragments verbatim, parse JSON only at the completion boundary. The adapter
  is provider-agnostic because `genai` normalises every provider's fragment shape into one struct.
- **What it forecloses:** a second architecture for the socket path (the daemon is a thin adapter
  over `RunService`); and reliance on `genai`'s `capture_tool_calls` (a trap — still fragment-based,
  still tied to its captured-content shape). This milestone pins the contract and the accumulator;
  **S4e (2026-12-01) implemented the adapter** in `src/facades/provider_genai.rs` behind
  `--features provider-genai`, extending that accumulator rather than replacing it. The demo
  provider remains the default.

---

## D5 — Name: `innervate`, crate `innervate-rs`

- **Date:** 2026-12-01 · **Status:** accepted
- **Decision:** the artefact is the *innervation* — the pathways through which an intelligence acts
  on an environment. Not an agent, not a colleague.
- **Why:** the working name and the people-words promise a colleague with judgement; the product is
  a library and a daemon. crates.io/npm slots are free as of 2026-12-01.
- **What it forecloses:** re-litigating the rejected names (recorded in the proposal).

---

## D4 — Granular, policy-gated tool surface

- **Date:** 2026-12-01 · **Status:** accepted
- **Decision:** fewer broad tools, more narrow ones, host-set constraints.
- **Why:** research narrows *why* it matters — see the threat model.
- **What it forecloses:** a small number of broad tools (read/write/bash) as the v1 surface.

---

## D3 — Integration tests in TypeScript

- **Date:** 2026-12-01 · **Status:** accepted
- **Decision:** the integration suite is a private per-repo pnpm package, Vitest, `pool: "forks"`,
  binary path injected via env var, run against the built binary.
- **Why:** the preferred use-case layer; builds once then tests (never `cargo run` per test).
- **What it forecloses:** a Rust-only integration story for the socket protocol.

---

## D2 — No Cargo workspace

- **Date:** 2026-12-01 · **Status:** accepted
- **Decision:** one crate, lib + bin; the split is by module convention.
- **Why:** the `core`/`runtime`/`cli` boundaries are a single versioned artefact for now.
- **What it forecloses:** an independently-versioned leaf without revisiting this decision.

---

## D1 — Single instance only

- **Date:** 2026-12-01 · **Status:** accepted
- **Decision:** no named instances, no discovery: one runtime, one client, one socket. A second
  `--start` exits with an explanatory error.
- **Why:** simpler, and matches the daemon/client control-plane convention.
- **What it forecloses:** multi-tenant or discovery-based deployments in v1.
