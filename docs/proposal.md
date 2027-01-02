# innervate — proposal

> **Status:** proposal / initial requirements (2026-12-01). The name is `innervate`; it publishes
> as the crate **`innervate-rs`**. Research narrowed the product to a **host-capability boundary +
> run loop** that adapts the application's own typed registry. An earlier working name is retired.

## One line

A Rust library + single binary that attaches an LLM to an application's **own** capability registry:
the host registers what exists, the host owns the policy for what is allowed, and every tool call is
validated, authorised, executed with the least authority available, transformed and audited before
the model sees a result.

## Position after research

The ingredients are not novel — typed tool registries (`llm-tool`), middleware + schema + policy
groups (`opendev-tools-core`), per-tool allow/deny/ask (OpenCode, Codex), output sanitisation, MCP,
and OS isolation all exist. What the landscape does **not** offer in one small piece:

| Existing option | Where its boundary stops |
|---|---|
| Provider SDKs (`genai`, `async-openai`) | Call models; host capabilities and policy are the application's problem |
| Agent frameworks (`rig-core`/`rig-agent`, Octos, `agent-framework`, `langchainrust`) | Own a wider runtime — planning, memory, state, workflows — and impose their architecture |
| Protocols (MCP / `rmcp`) | Standardise remote tool exchange; do not own in-process host capabilities |
| Permission products (OpenCode, Codex, Gatehouse, Bulkhead) | Secure a generic agent or command surface; not built to adapt an application's compile-time traits |
| Local brokers (`sluicify`) | Policy-gated command execution over a socket; no model/provider runtime |

The gap to occupy: **a low-ceremony boundary that accepts the host's typed capabilities and the
host's policy, then runs a provider-neutral model/tool loop without taking over the application's
architecture.** That is a hypothesis to hold loosely, not a settled fact.

**v1 promise (the release sentence, and the test of scope):**

> Embed a provider-neutral model/tool loop in a Rust application. Register typed host capabilities;
> attach a host-owned policy profile; receive structured run events; ensure every tool result is
> validated, authorised, transformed and accounted for before the model sees it. The crate grants
> no capability the host has not registered, and it does not claim that in-process policy replaces
> OS isolation.

## What it is not

- **Not a pi.dev rewrite.** No port of its internals, no parity obligation.
- **Not an agent framework.** No planning graphs, no memory/RAG product, no skills system, no
  workflow engine, no multi-tenancy. Rig/Octos already occupy that ground.
- **Not a second service locator.** It adapts the host's registry; it never becomes the app's
  composition root.
- **Not a security product.** Policy intent, context transformation and execution confinement are
  three mechanisms; this crate owns the first two properly and integrates the third honestly.

## Decisions of record

| # | Decision | Date |
|---|---|---|
| D1 | **Single instance only.** No named instances, no discovery: one runtime, one client, one socket. A second `--start` exits with an explanatory error. Docker runs one daemon. | 2026-12-01 |
| D2 | **No Cargo workspace.** One crate, lib + bin; `core`/`runtime`/`cli` split by module convention. Revisit only if an independently-versioned leaf appears. | 2026-12-01 |
| D3 | **Integration tests in TypeScript**, the preferred use-case layer (a private, per-repo pnpm package; the binary path is injected via env var). | 2026-12-01 |
| D4 | **Granular, policy-gated tool surface** is the intent (fewer broad tools, more narrow ones, host-set constraints). Research narrows *why* it matters — see the threat model. | 2026-12-01 |
| D5 | **Name: `innervate`**, crate `innervate-rs`. The artefact is the *innervation* — the pathways through which an intelligence acts on an environment — not an agent, not a colleague. Retired: the working name and the people-words. | 2026-12-01 |
| D6 | **Provider is a contract; the loop is ours.** `Provider` trait in `contracts/`; `genai` ships as a feature-gated adapter (`provider-genai`), `rig-core` only if a provider gap forces it. `rig-agent` is **not** adopted — its loop leaves exactly the gap this crate fills, and wrapping it would make our public API a competitor's shape. **Precondition resolved:** the fragmented-tool-call spike passed — `ADOPT genai`, with a thin provider-agnostic accumulator adapter that we own (report stem `2026-12-01-01-v4-pro-innervate-provider-spike`). | 2026-12-01 |

## Requirements

### Surface and process model

| # | Requirement |
|---|---|
| R1 | **Usual CLI surface.** `-h`/`--help` and `--version` always work; every action reachable from the CLI; scriptable; deterministic errors with meaningful exit codes; logs on stderr, the requested result on stdout; artifact-writing commands report on stderr. **Exit 9 is a budget overrun** (`budget_exceeded`), distinct from an internal failure: a limit the host set was reached, which is a normal scriptable outcome, not a fault (D18). **Exit 10 is a provider limit** (`provider_limited`), distinct from both an internal fault (1) and a host budget (9): the provider's own pacing/quota state (D23). **Exit 9 also covers `budget_unenforceable`:** a host spend cap that cannot be honoured (missing usage or pricing) fails closed as a budget limit, never as a silent pass (D24). **Exit 11 is a context window overrun** (`context_window_exceeded`): the request exceeds a declared per-model context window even after the context policy ran, refused before dispatch (D38). |
| R2 | **Single binary, two modes.** One executable is the runtime (`--start`/`-s`) and the client (any other invocation; no positional command → the primary command). **Amended (research):** the split is a *protocol* split first — client and runtime share one versioned message contract, so in-process execution (library use) is the same code path as the socket path, not a separate implementation. |
| R3 | **IPC between the two modes.** Contract over transport. Socket at `$XDG_RUNTIME_DIR/<app>/v1/`, directory `0700`, socket `0600`, never a shared writable directory. **Length-prefixed framing with a hard maximum** (a Unix socket is a byte stream, not messages; reject an oversized length *before* allocating). Handshake negotiates protocol version, instance ID, features, max frame — **the client reports the instance it reached** (`target instance <id> at <socket>` on stderr) and the daemon logs one line per request and per run terminal (D19). Advisory lock held for the daemon's lifetime — **not a PID file**. Stale-socket handling: connect first; treat as stale only after verifying path type, ownership and expected directory; never blind-unlink. Transport behind a trait; socket specifics never leak into command handlers. |
| R4 | **Single instance only — D1/D19.** One runtime per runtime directory: a second `--start` on the same directory exits with an explanatory error; guard by binding the socket first; clean exit unlinks. The runtime directory *is* the instance identity, and it is announced (client) and logged (daemon) so no operator has to guess which daemon a client reached. |
| R5 | **Error envelope is contractual.** Stable machine codes (`unsupported_version`, `capability_missing`, `policy_denied`, `approval_required`, `tool_invalid_input`, `tool_failed`, `budget_exceeded`, `budget_unenforceable`, `cancelled`, `provider_limited`, `context_window_exceeded`, `internal`) + human message + retryable flag + optional structured detail. **Five states must stay distinguishable** and must never collapse into "tool unavailable": not registered · registered but not allowed · allowed but approval required · execution failed · succeeded but output transform refused. |
| R6 | **Four version axes, versioned separately.** Crate semver · CLI/socket protocol · tool identity + I/O schema · provider API. Crate semver does **not** protect a separately upgraded daemon/client pair — negotiate at connect. Tool catalogue is snapshotted per run so a tool cannot change shape mid-conversation. |

### Construction shape

| # | Requirement |
|---|---|
| R7 | **JigsawFlow application shape from the first commit**: `contracts/` (pure traits) · `facades/` (only place the OS is touched) · `components/` · `domain/` · `commands/`, wired once in `registry.rs` + `boot.rs`. |
| R8 | **`singleton-registry` (v2) is the DI substrate**: `get` only for boot-guaranteed types, `try_get` + logged warning for optional, hot-swap documented and tested, null objects, no registry access from trace callbacks. **Amended (research):** the crate provides *adapters from* the host's registry; it never introduces a second global locator. |
| R9 | **No Cargo workspace — D2.** One crate, lib + bin target, module convention inside. |
| R10 | **Minimal dependencies**, each justified in the README/ADR. **Decided (D6):** the provider protocol is not written from scratch — `Provider` is a contract, `genai` is the first adapter behind `--features provider-genai`. The neutral core keeps a provider-native escape hatch and opaque metadata; providers are never flattened to the weakest common denominator. `rig-core` is the second adapter if a provider gap appears — never a second architecture. |

### Tool surface, policy, confinement

| # | Requirement |
|---|---|
| R11 | **Effect taxonomy before tool count.** Every tool declares: read-only / write / destructive / external-network / credential-bearing / idempotency. The labels feed policy, audit and scheduling; they are metadata, **not authority** — host policy stays decisive. |
| R12 | **Narrow tools, curated per run.** `fs.list`, `fs.stat`, `fs.read`, `fs.write`, `fs.write_tmp`, `process.run` (argv only, no shell), `git.read`, `http.get` (only where the host needs network). A **task-scoped catalogue** is published to the model, not every registered tool; one verb + one resource domain per tool; "when to use / when not to use" descriptions. |
| R13 | **Policy is host-owned data, immutable for the run.** Allowed roots/resources, read-only mode, file/byte/row limits, per-tool and run deadlines, network rules, approval policy, budgets. The model can never raise its own permissions. Policy changes are host-controlled and recorded. |
| R14 | **One ordered pipeline, distinct stages — not an opaque chain of callbacks.** (1) parse + type-check → (2) canonicalise the resource → (3) authorise (allow/deny/approval) → (4) validate + budget → (5) execute with least authority → (6) transform output → (7) audit, then append to context. A transform never silently changes an operation's meaning: refuse, or return a well-defined canonical form. |
| R15 | **The transform pipeline is data governance, not the security perimeter.** Redaction, path normalisation, size/shape capping, refusal — for consistency, privacy and model-context hygiene. It is **not** a sandbox, **not** a prompt-injection detector, and it does not make `fs.read` safe: symlinks, mount points, special files, Unicode and TOCTOU all survive string checks. Authorise the actual opened object (dirfd/openat-style), and confine at the resource boundary (Landlock or equivalent) where the threat model needs it. |
| R16 | **`process.run` is a controlled escape hatch, not `bash` renamed.** Executable allow-list, argv-only, controlled cwd/env/fds, stdout/stderr caps, timeout, **process-group termination on cancel** (a dropped child does not kill descendants). |
| R17 | **`python.run` is deferred out of v1.** Without a real isolated runtime it is `bash` with different syntax and it defeats the premise — reintroduce only as a separately supervised WASM/container capability with explicit host functions and resource limits. |
| R18 | **`http.get` enforces egress at connect time.** URL validation alone misses redirects to loopback/private ranges, DNS rebinding, IPv6 local ranges, proxies and cloud metadata endpoints. |
| R19 | **MCP is an edge adapter, not the internal representation.** Native trait contracts internally; `rmcp` as an optional adapter for import/export interoperability; MCP lifecycle never shapes internal run state. |
| R20 | **Fail closed, and say why — to the model.** A refused call is never a no-op (a no-op teaches the model to invent success): the refusal is returned as that call's **typed result** — `capability_missing`, `policy_denied`, `approval_required`, `tool_invalid_input`, `tool_failed` — the model sees why, and the run continues. The refused call never executes, and raw output is never substituted for a refusal (a refused transform drops the untransformed value). **Cancellation and host budgets remain run-level terminals** (one documented terminal state, no orphaned work): a cancellation or an exhausted turn/tool/wall budget ends the run, it is not a result the model absorbs. Provider/network failure is `internal` and stays distinguishable from deliberate policy denial. **Amended 2026-12-01 (D22):** the original text said only "policy error denies"; it never said the run must end, and the run-fatal reading contradicted this requirement's own anti-no-op clause. |
| R21 | **Credential custody.** Provider keys and host credentials never enter model-visible tool descriptions, inherited subprocess environments, or raw event logs. Minimum secret, only to the component that needs it. |

### Loop, events, accounting, persistence

| # | Requirement |
|---|---|
| R22 | **The loop is an explicit state machine**: Request → Stream → CompleteMessage → validate tool calls → authorise → approve (optional) → execute → transform → append → Request … → Finished. Never dispatch from a partial JSON argument delta; wait for the complete call; handle duplicate IDs, unknown tools, malformed args and multiple calls per message deliberately. |
| R23 | **Concurrency is declared, not assumed.** Parallel only for independent read-only operations; writes to overlapping resources serialised; declared idempotency before any retry of a side effect; bounded outstanding calls and loop iterations; run-level and per-tool deadlines. One cancellation token propagated through provider stream, tool handler, process supervisor and socket client. |
| R24 | **Provider-neutral event stream** for CLI and embedders: `TextDelta`, `ToolCallStarted`/`ToolCallReady`, `ApprovalRequired`/`ApprovalResolved`, `ToolStarted`/`ToolFinished`, `UsageUpdated`, `RunFinished`/`RunFailed`/`RunCancelled`. Raw provider streaming structures stay out of the stable API (escape hatch allowed). |
| R25 | **Usage is provider-reported; cost is estimated separately.** `Option` counters, never zeros for missing data; `reasoning_tokens` distinct from "thinking" *content*; opaque provider-tagged details preserved for continuation. Budgets are operational, not just monetary: model turns, tool calls, wall time, tool runtime, bytes in/out, subprocess CPU/memory where available. |
| R26 | **Sessions persist an append-only event log, not a flattened prompt**: input/assistant blocks, provider+model+settings, tool IDs/names/schema versions, **policy decision + snapshot**, transformed (not raw) results, timestamps, outcome, usage. Storage is an optional trait; memory-only is a valid default. Deterministic replay for regression and incident reproduction — scrubbed, and honest that it does not reproduce real timing or races. |

### Verification

| # | Requirement |
|---|---|
| R27 | **Unit tests wrapped by JigsawFlow.** Isolated registry per test, mock contracts, no mocking crate; degradation, hot-swap and null-object paths covered; unit tests in the owning module, module integration tests in a sibling `tests.rs`. |
| R28 | **TypeScript integration suite — D3.** Private pnpm package, committed `pnpm-lock.yaml`, Vitest, `pool: "forks"`, binary path injected via env var, a recipe that builds once then runs against the **built** binary (never `cargo run` per test). Per-test temp roots and unique socket paths; readiness by handshake, not `sleep`; assert protocol event order and terminal state, not timings. |
| R29 | **Rust-side suite stays contractual**: `assert_cmd`/`trycmd`/`insta` for the binary surface; `cargo-nextest` in CI. Cases: help/version/exit codes, bad config and provider errors, daemon start / already-running / reconnect / stale socket, protocol version mismatch, streaming and stdout/stderr separation, cancellation and timeout, capability-missing and policy-denied, redaction guarantees, clean shutdown and **child-process reaping (grandchild must die)**. |
| R30 | **Security tests are a fixture family, not an afterthought.** Symlink escape, TOCTOU, private-IP redirect, DNS rebinding, IPv6 local range, output-path leak, oversized frame, partial tool-call delta, duplicate call ID, non-idempotent retry, transform refusal. A small opt-in provider smoke test may exist but never gates a PR. |

### Secondary model queries

| # | Requirement |
|---|---|
| R31 | **A secondary model query is a reasoning-only tool, single-level by construction (D10).** An "expert" is a narrow `Tool` (`R12`) whose execution is exactly **one `ModelRequest` with an empty `ToolCatalog`** against the same `Provider` contract. It has no filesystem, process, git or network authority of its own beyond the provider call, and it cannot invoke another expert — depth is 1 because the capability does not exist in its request, not because a counter forbids it. The parent authorises the call like any other (`R14`, `R20`) and supplies all material in the arguments; the result is a canonical, capped text answer. The expert's transcript, intermediate turns and hidden reasoning never enter the parent's context (`reasoning_tokens` recorded per `R25`; reasoning content is not portable text). An expert's result may be a **work order** for the parent — what to do next, or whom to consult next — but it is data, never an action: the expert gets no follow-up turn of its own, cannot address another expert, and every call it motivates is authorised from scratch (`R14`, `R20`). Longer work therefore advances as a **linear sequence of parent-bounded hand-offs** (state carried by the parent, each expert call stateless, the chain bounded by the run's existing turn/tool/time budgets), not as a delegation tree. An expert tool declares the `read_only` class with `external_network`, `credential_bearing` and `idempotent: false` (`R11` — a model call is neither free nor retry-safe), is budget-gated (`R25`), and publishes its charter as its description, including **when not to use it** — retrieval is a file/process tool, never an expert (`R12`). Parallel experts are just independent calls in the parent's batch (`R23`). |

### Module containment and degradation

| # | Requirement |
|---|---|
| R32 | **A singleton that fails is logged, swapped for its null object, and the app keeps serving (D17).** Strictness where it is enforceable: a singleton (`boot.rs`-registered module), the code calling one, and business logic have **no panic points** — `unwrap`/`expect`/`panic!`/`todo!`/`unimplemented!` are denied in non-test code by a crate-level lint gate, and panic is never control flow. **The registry never answers "absent"**: `boot.rs` registers a null object for every contract type first and replaces it with the real module on success, so `get` always returns something that fills the contract, no caller branches on presence, and a failed or retired module *is* its null object (`capability_missing`, module named; boot logs and continues). **A panic is contained at the boundary and the singleton is retired:** each module is wrapped once at construction; a call into it runs under `catch_unwind`; on panic the guard logs an error through the injected diagnostics contract, drops the instance, swaps its slot to the null object, and returns `internal { module }` — later calls fail closed as `capability_missing`. **Nothing is retried or rebuilt:** no health state machine, no recovery loop, no re-registration of a retired module, no nested containment; a retired singleton is retired until restart. The swap mechanism requires unwinding — `panic = "abort"` remains permitted as a deliberate trade that forfeits containment while the lint gate and null-object default stand. Residual panics (allocation failure, stack exhaustion, panic-while-panicking, panic in `Drop` during unwinding) are documented rather than promised away. |

## Composition shape (first commit)

```
src/
  main.rs              thin: parse args → commands::dispatch
  lib.rs               pub mod … (the crate is the real API)
  domain/              message, step, tool call, catalogue snapshot, policy, budget, usage
  contracts/           Provider, Tool, Policy, Transform, Transport, Session, Clock, Fs (traits only)
  facades/             provider http, unix socket, fs, process supervisor, clock
  components/          run loop (state machine), tool executor, policy engine, transform pipeline, audit
  commands/            CLI surface, one module per subcommand, thin handlers
  registry.rs          define_registry! + registrations
  boot.rs              the only place that constructs and registers
tests/                 Rust binary/e2e; TS integration package under tests/integration/
docs/                  proposal.md + index.md + decisions.md
roadmap/               ROADMAP.md + handoffs/
```

## Naming — decided 2026-12-01

**`innervate`** — the artefact is the *innervation*: the pathways through which an intelligence acts
on an environment. Not an agent, not a colleague, not a body. Crate publishes as **`innervate-rs`**.

Registry state, checked live on 2026-12-01:

| Slot | State |
|---|---|
| crates.io `innervate` | free |
| crates.io `innervate-rs` | free |
| npm `innervate` / `innervate-rs` | free |
| GitHub repos named `innervate` | 37, none dominant, no product in this category |

Still owed before publication: domain and social handles, and a trademark search (UKIPO, EUIPO,
USPTO) in software/developer-tooling classes. A free package name is not a free brand.

**Rejected, recorded so they are not re-litigated:** the working name ("an agent" — the exact claim
this product does not make); the people-words (`coworker`, `copartner`, `cooperator`, `autoworker`,
`pair-partner` — they promise a colleague with judgement); `operator` (Kubernetes operator pattern,
`+`/`-`, still a person); the research shortlist (`Palisade`, `Vestibule` — defensive-architecture
connotation; `Aperture` — a live GTK crate; `Transom` — an AI-product collision); `harness`
(`harness-rs` is already a Rust agent framework); and the taken/overloaded set (`carapace`, `soma`,
`chassis`, `hull`, `cortex`, `glove`, `avatar`, `dyad`, `aegis`).

## Constraints and boundaries

- **Public artifact:** no private paths, no client or sibling-project names, no private guideline
  text in the repo (siblings, if ever referenced, by stem only). Licence precedent: BSD-3-Clause.
- **Engineering invariants:** determinism in the core, no telemetry, no mandatory cloud, strong
  typing at every boundary, no global installs, offline-first for the core value path.
- **Platform honesty:** strong, documented Linux support first (Landlock or equivalent); other
  platforms get an explicitly reduced-security mode. No equivalent-confinement claims until tested.
- **OS-free core (D42):** the core carries no OS API, no executor and no `std` OS surface; every
  OS-specific guarantee is an optional facade (absent → null object, reduced → honest report).
  Platform tiers are Linux/Unix host, Windows/macOS host, ESP32-class embedded and browser/WASM —
  the last two are the stress targets (host-registered capabilities, provider via a gateway by
  default, no device or browser concept in the engine).

## Open questions

1. **Daemon default vs library-first.** The research would ship in-process first and promote the
   socket daemon later; the product model has the split from day one. Current reading: keep the
   split (D1–D2 stand), but implement it as one protocol with two entry paths so the library path
   is not a second implementation (R2).
2. **Where the granular-tool catalogue stops.** Every tool is context cost; which tools ship in v1
   is a product decision, not an engineering one.

## References

- Provider-layer facts verified 2026-12-01: `rig-core` 0.47.1 / `rig-agent` 0.47.1 (the loop),
  `genai` 0.7.6 (provider clients only, incl. local models).
- External ground referenced above: `llm-tool`, `opendev-tools-core`, `rmcp`, `sluicify`, OpenCode,
  Codex, Gatehouse, Bulkhead, Octos, `agent-framework`, `langchainrust`.
