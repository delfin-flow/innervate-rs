# Review — innervate against the JigsawFlow pattern

**Date:** 2026-12-31
**Scope:** the whole `src/` tree (wiring, contracts, facades, components, commands) against the
JigsawFlow guideline (§0–§11): mandatory application shape, component independence, the facade
rule, registry discipline (null objects, containment, hot-swap), and "everything is a capability".
**Method:** static reading of `src/` wiring and dependency edges (imports across the
`contracts / facades / components / commands / domain` boundaries) plus `boot.rs`, `lib.rs`,
`Cargo.toml`. No runtime measurement, no test runs.

Verdict rubric: a *violation* is a place where the code contradicts a rule the pattern states
**or** a rule the repo itself asserts in its own module docs (`AGENTS.md` R7, `boot.rs` header,
`components/mod.rs` header, `components/null.rs` header).

---

## Verdict

The shape is present and, in the middle layer, genuinely well built: pure contracts, a single
`boot.rs`, one guard + null object per contract, no panic points, `panic = "unwind"` recorded
against D17. That part is real.

What does not hold is the **registry as the host's capability boundary**. Three seams
(`Config`, `Tool`, `Transport`) are declared and never registered; the transport facade's concrete
type is threaded through ~15 component signatures; the CLI surface constructs facades and touches
`std::fs` directly; and a facade imports a component, inverting the dependency direction. The
pattern's central claim — *the host registers what exists; every dependency is a contract
resolved through the registry* — is only true for the 13 modules `boot.rs` wires. Everything else
is constructed by hand.

Findings: **4 high, 4 medium, 3 low.**

---

## High

### H1 — Contracts declared but never registered: `Config`, `Tool`, `Transport`

**Evidence**

- `contracts::config::Config` — implemented once (`facades/config.rs:178`), never registered, never
  resolved. Instead `main.rs:139`, `boot.rs:132`, `commands/config.rs:17`, `commands/start.rs:20`,
  `commands/oneshot.rs:28` construct or call `FileConfig` / `load_policy` / `credential_missing`
  directly.
- `contracts::tool::Tool` — the loop's tool seam. No tool is ever a registered capability: the
  catalogue is a `ToolCatalog` (`domain/tool.rs:88`) built inside `boot.rs:349–370` from concrete
  facades and handed to `Runtime` as a field (`components/runtime.rs:52`).
- `contracts::transport::Transport` — implemented by `UnixSocketTransport`
  (`facades/socket.rs:341`), never registered, and the *concrete* type is what every component
  signature takes (H2).

**Why it violates the pattern**

§1.2 "Everything is a capability" and §3.2 "Contracts — consumers depend on the contract, never
on a concrete implementation". A contract with no registration is not a seam; it is a trait that
exists to satisfy a checklist. It also makes the crate's own claim false: the README says "the
host registers what exists", but a host *cannot* register a `Tool` — `boot.rs` builds the
catalogue and there is no path from the published library into it (see H4).

**Direction:** either a contract is registered through boot like the other 13 (and the null object
exists), or it is deleted and the concrete call is made honestly. A declared-but-unwired contract
is the worst of both.

### H2 — The transport contract is bypassed by its own consumers

**Evidence**

`components/runtime.rs:46` and `components/client.rs:27` import the concrete
`facades::socket::UnixSocketTransport`. It appears in the type of every protocol function:
`runtime.rs:364, 376, 428, 462, 724, 774, 813, 824, 852, 889, 901, 940` and `client.rs:135, 150`
(constructed there). `contracts::transport::Transport` is imported at `runtime.rs:29` purely so
the trait methods resolve on the concrete type.

**Why it violates the pattern**

§2.2 "Components must not directly depend on other components … they access capabilities through
trait/interface contracts via the registry" and §2.3 (external dependencies are wrapped behind a
facade *contract*). The contract's own doc comment says "socket specifics never leak into command
handlers" — they leak into every component function instead.

**Direction:** components should hold `Arc<dyn Transport>` (or accept `&dyn Transport`), and the
socket should be constructed once in boot behind the registered contract. With that, `Transport`
becomes registrable and H1 loses one of its three dead seams.

### H3 — A facade imports a component (dependency inversion)

**Evidence**

`facades/provider_genai.rs:26` → `use crate::components::accumulator::Accumulator`, held as a
field (`:368`) and constructed (`:382`).

**Why it violates the pattern**

§6 (facades wrap external dependencies) and §8.1 (the layer graph is
`surface → components → contracts → domain`; facades are leaves). A facade that depends on a
component means the adapter cannot be reused, tested or replaced without the component layer, and
the layer diagram no longer describes the code.

`components/accumulator.rs` is a pure state machine — it has no I/O and no registry access — so
its correct home is `domain/` (fragment → complete call accumulation is a domain rule). Moving it
removes the import entirely rather than inverting it.

### H4 — The surface layer bypasses the registry and touches the OS directly

**Evidence**

| Site | What it does |
|---|---|
| `commands/start.rs:101` | `std::fs::create_dir_all(&temp_root)` |
| `commands/start.rs:166` | `let _ = std::fs::remove_file(&socket_path)` |
| `commands/start.rs:99` | `RealFs::default_temp_root()` (facade helper on the surface) |
| `commands/start.rs:20, 61, 112` | `facades::socket::{acquire_lock, bind_control_socket, runtime_dir, verify_or_create_dir}` and `facades::config::load_policy` called directly |
| `commands/config.rs:128, 135` | `std::fs::create_dir_all`, `std::fs::write` |
| `commands/config.rs:17` | `FileConfig` constructed directly |
| `commands/dispatch.rs:295` | `FileSessionStore::from_state_dir()` — a second, concrete path to storage beside the registered `SessionStore` contract |
| `commands/dispatch.rs:10`, `commands/oneshot.rs:17`, `commands/start.rs:14`, `commands/mcp.rs:12` | `components::{client::Client, runtime::Runtime}` constructed/resolved as concrete types |
| `commands/error.rs:57–61` | `impl From<components::client::ClientError>` — the surface's error type depends on a component's error type |

**Why it violates the pattern**

§0 reads "The surface (CLI/HTTP/GUI) is **thin** and resolves capabilities from the registry;
business logic never touches the outside world directly." Here two commands reach the file system
through `std::fs`, three reach facades that exist specifically so nothing else has to, and storage
has a second concrete entry point (`replay`) that bypasses the contract that guards module
retirement.

Consequence beyond tidiness: `commands/dispatch.rs:295` constructs `FileSessionStore` outside
`boot.rs`, so it is neither guarded nor null-object-covered — a failure there is not the
degraded-path machinery D17 describes, it is a fresh uncounted failure path.

**Direction:** socket binding, runtime-dir preparation and file writing belong behind the
`Fs` / `Transport` / `SessionStore` contracts (already registered and guarded); the commands
should resolve them and not name `std::fs`. `FileSessionStore` should not be constructible from
outside boot.

---

## Medium

### M1 — Null-object and containment discipline covers 13 of 17 registered/declared types

**Evidence**

- `components/null.rs` declares 13 `null_object!` entries (`:106–183`) → approval (source +
  registry), clock, confinement, conversation, fs, network, policy, process, provider,
  run_service, session, transform. No null object for `Config`, `Tool`, `Transport`,
  `Diagnostics`.
- `boot.rs:174` registers `Arc<dyn Diagnostics>` (the *real* `StderrDiagnostics`, unguarded, no
  null first) — the very first registration, before any null object exists.
- `boot.rs:176` `ModuleStatus`, `:380` `McpRuntime`, `:395` `Runtime`, `:407` `BootReport` are
  registered bare: no null, no guard, no retirement path.
- Consumers therefore branch on presence, which the module docs say never happens
  (`components/null.rs:5–7`: "no caller branches on presence"):
  `commands/start.rs:73` (`let Ok(report) = app::get::<BootReport>() else { return }`),
  `commands/start.rs:76, 112, 182` (`.ok()`, `map_err(...not registered...)`),
  `commands/oneshot.rs:53–57`, `commands/mcp.rs:29–37`, `main.rs:122–124`
  (`if let Ok(mcp) = app::get::<McpRuntime>()`).

**Why it violates the pattern**

§3.6/§3.9 and D17 clauses 1–2 as the repo states them: "a null object is registered for every
contract type before the real module" and "a panicking singleton is contained, logged and retired
to its null object". `Diagnostics` is the load-bearing reporting channel of that whole design and
is the one module that has neither.

**Direction:** register `NullDiagnostics` first and guard the real one; give the four remaining
registered values either a null object or an explicit statement that they are *boot data*, not
capabilities, and drop the presence branches accordingly.

### M2 — Registration authority leaves `boot.rs`

**Evidence**

`components/module_builder.rs:93` and `:97` call `app::register(...)` inside a component module.
`boot.rs` delegates every module registration through it (13 `build_module::<…>` calls).

**Why it violates the pattern**

§0 "Boot is the only place that constructs and registers" and `AGENTS.md` R7 (boot.rs is the only
registrar). The helper is well factored and its doc comment claims it only "holds the *shape*" of
the wiring — but the shape includes the two registration calls, so the invariant is now enforced
by convention inside a component rather than by the module boundary.

**Direction:** the registration belongs in boot (`build_module` returns the pair, boot registers
it), or `module_builder` moves under `boot/` where it cannot be imported by a component.

### M3 — Component-to-component concrete imports

**Evidence**

| Import | Kind |
|---|---|
| `components/tools/git.rs:18` → `components::tools::process::{check_executable, invalid_input, reject_timeout, result_value, scrubbed_env, strict_object, string_field}` | component → component (7 helpers) |
| `components/module_builder.rs:14–16` → `components::{containment, guarded, null}` | component → component |
| `components/guarded.rs:28–29` → `components::{containment, session::NullSession}` | component → component |
| `components/null.rs:49` → `components::session::NullSession` | component → component |

**Why it violates the pattern**

§2.2 "No direct module-to-module imports of component implementations (only contracts)".

The `tools/git` → `tools/process` edge is the clearest: the seven helpers are pure argv/JSON
validation with no I/O, so they belong in `domain/` (like `Accumulator`, H3), and the fix is a
move rather than an abstraction. The other three are wiring-family edges (`guarded`/`null` are
themselves the pattern's machinery); they are defensible as siblings, but they are currently
*components* — putting the containment/null machinery in a wiring family (or `boot/`) makes the
rule hold literally instead of by exception.

### M4 — Nothing is resolved through the registry after boot; hot-swap is unreachable

**Evidence**

Every component receives its collaborators as constructor arguments:
`RunLoop::new(provider, policy, transform, approval, clock, session_store, conversation_store, fs)`
(`boot.rs:322–331`), `Runtime::new(RuntimeWiring { … 10 fields … })`
(`components/runtime.rs:56–70`), `fs_tools(Arc::clone(&fs), …)` (`boot.rs:344`). The only
registry lookups outside boot are the `app::get` calls in `commands/` and `main.rs`. `Runtime`
itself holds 8 capability fields plus the `ToolCatalog` (`runtime.rs:49–65`) — a component
aggregating its own dependencies rather than resolving them.

**Why it violates the pattern**

§3.5: "A consumer that wants swappable behaviour … depends on the contract and `get`s the current
instance on each use — it must not cache the reference across the swap boundary." With every
reference cached at construction, the registry's swap semantics are unexercised and untestable for
these modules: re-registering a provider mid-process would reach nothing. §1.2's "hot-swappable
application components" is therefore a property the code cannot demonstrate.

This is the most debatable finding — constructor injection is idiomatic Rust and the guards make
*retirement* work — but it is the reason the registry is only a boot-time lookup table and not the
capability boundary the pattern describes. Worth an explicit decision either way (accept, with the
deviation recorded; or lookup-on-use for the genuinely swappable capabilities).

---

## Low

### L1 — `macro_rules! null_object!` where a pattern would do

`components/null.rs:69–104` declares a `macro_rules!` to emit each null struct plus its
`NullObject` impl. The Rust guideline prefers a trait + generic function over a macro; the module's
own comment argues against a *different* macro two lines above (`"the trait impls below stay
explicit"`). Cosmetic, but it is the same rule the repo already invoked to replace the `module!`
macro (`module_builder.rs` header).

### L2 — Logic and executable state in the wrong layer

- `contracts/conversation.rs:21` — `is_valid_session_id` is a domain rule living in a contracts
  module (§4: contracts are trait definitions and neutral vocabulary).
- `contracts/diagnostics.rs:25–56` — `impl Level`, `Diagnostic` constructors: behaviour, not
  vocabulary.
- `domain/tool.rs:85–90` — `ToolCatalog` holds `BTreeMap<String, Arc<dyn Tool>>`, i.e. executable
  capability objects in the pure domain layer. It is the tool *capability registry*, so it should
  not live beside the serialisable model types.

### L3 — Published library exports every internal layer

`lib.rs:28–36` exposes `boot`, `components`, `facades`, `domain`, `registry`, `testsupport` as
public modules. Two consequences: consumers can (and must, per H4/H1) depend on concrete
components and facades; and the test doubles (`testsupport.rs`, 706 lines) ship inside the
published crate's public API. The package guideline asks for a curated `exports` surface — a small
facade module (`Engine`, `RunService`, `Provider`, `Tool`, boot entry) with the rest internal
would make the contract boundary enforceable by the compiler instead of by review.

---

## What aligns (do not regress)

- **The mandatory shape is present.** `contracts/` (16 pure trait modules), `facades/`, `components/`,
  `domain/`, `commands/`, `registry.rs` (`define_registry!(app)`, 5 lines), single `boot.rs`.
- **`boot.rs` is a genuine single constructor** for the 13 registered contracts, with null-object
  first → construct → guard → register ordering, and per-module failure reported rather than fatal
  (`module_builder.rs:40–70`).
- **No panic points in production code**, enforced three ways (crate-level `deny`, `just
  panic-free`, `tests/hygiene.rs`); `panic = "unwind"` recorded beside the profile with the D17
  trade stated (`Cargo.toml:84–89`).
- **Trace callback does not touch the registry** (`boot.rs:183–206`), per §3.8.
- **Domain is genuinely pure** — no I/O, no registry, no clock (`domain/*.rs` verified: only
  `From<Exit> for ExitCode` and formatting impls).
- **No `unwrap` on `get`** anywhere; the remaining presence checks are the D17 issue in M1, not
  panics.

---

## Summary

| # | Finding | Severity |
|---|---|---|
| H1 | `Config` / `Tool` / `Transport` contracts declared but never registered | High |
| H2 | Concrete `UnixSocketTransport` in ~15 component signatures; `Transport` contract bypassed | High |
| H3 | `facades/provider_genai.rs` imports `components::accumulator` (inversion) | High |
| H4 | Commands construct facades, call `std::fs`, and reach storage outside the registry | High |
| M1 | Null-object/containment covers 13 of 17; `Diagnostics`, `Runtime`, `McpRuntime`, `ModuleStatus`, `BootReport` unguarded; presence branches | Medium |
| M2 | `app::register` called from `components/module_builder.rs` (R7) | Medium |
| M3 | Component → component concrete imports (`tools/git` → `tools/process`, guarded/null wiring) | Medium |
| M4 | Constructor-injected collaborators; no lookup-on-use; hot-swap unreachable | Medium |
| L1 | `macro_rules! null_object!` | Low |
| L2 | Logic in `contracts/`, executable `Arc<dyn Tool>` in `domain/` | Low |
| L3 | Whole internal tree exported as the published API; test doubles ship | Low |

**One-line read:** the pattern's machinery is faithfully implemented around 13 modules and
abandoned outside them — the host's capability boundary is `boot.rs`, not the registry.
