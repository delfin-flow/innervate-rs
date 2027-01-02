# Review — cross-platform portability and an embedded-scalable core

**Date:** 2027-01-02
**Scope:** what blocks building/running `innervate` on Windows and macOS, which of that is a real
portability cost and which is a feature/registration decision, and the two stress tests of the
core in non-OS environments: an ESP32-class device driving peripherals, and the browser as a
WebAssembly module (agentic operations inside a page).
**Method:** code and doc reading (`Cargo.toml`, `src/`, `tests/`, `justfile`, `.github/workflows/`,
`docs/`, `README.md`, `reviews/`) plus dependency-tree counts (`cargo tree --no-default-features`).
No cross-target builds, no Windows/macOS CI run, no device experiments, no wasm build.
**Relation to existing material:** D35 clause 3 (`docs/decisions.md`) declares Linux/Unix-only v1
and names the transport, supervisor and confinement as the blockers. `docs/proposal.md`
§"Constraints and boundaries" already states the *platform honesty* rule (strong Linux support
first, other platforms get explicitly reduced security). This review takes D35's framing one step
further: the portability boundary is not "Linux vs the rest" but **core vs host surface**, and the
host surface is optional per target. The direction is recorded as **D42**; the implementation is
queued as the portability lane (`roadmap/ROADMAP.md`).

---

## Verdict

The idea is not OS-bound; the *build* is. The engine is a capability-driven loop over contracts
with replaceable facades, and the OS-specific guarantees already sit in dedicated facades
(`socket`, `confinement`, `process`, `fs`, `random`, `config`, storage). What is wrong today is that
those facades are **unconditional** (`pub mod facades;` in `lib.rs`), their Linux/Unix imports are
ungated, and the `cli` feature bundles the portable surface (one-shot `-p`, `config`, `replay`,
`mcp serve`) with the Unix-only surface (daemon, control socket, client subcommands).

Consensus reached in the discussion:

1. **The core is OS-free and executor-agnostic.** Contracts, domain, the R22 run loop, policy,
   validation and registry reasoning contain no machine concept and carry no platform guarantee.
2. **Every OS-specific guarantee/feature is a facade module, optional at build and registration
   time.** Not registered → the registry answers with its null object (the existing D17/boot rule:
   a null object is registered for every contract type first, so absence is a known, reported
   state, not a failure). Registered with a reduced backend → the module reports the reduction
   honestly (`confinement` already has `confined`/`partial`/`unavailable`/`off`).
3. **The daemon is reachable over a port, not a Unix socket, as the portable shape.** The
   `Transport` contract is the seam; the Unix socket is one implementation, loopback TCP (or a
   named pipe on Windows) is another. The daemon/host surface is a *target* feature, not a core
   assumption.
4. **Hardware awareness enters the loop only through registered capability descriptions and
   schemas.** The engine never needs a "device" concept: the model sees the capability, triggers
   it, the host executes it. The device's firmware is the host.
5. **The embedded stress test is not a menu of options.** An ESP32-class target requires all of
   (a)–(e) in §6; the only staging choice is *which device tier first* and *which provider backend*
   (the latter is decided by RAM, not preference).
6. **The browser is the second stress target, and it is a different shape of the same test.**
   The browser removes OS services by sandbox rather than by absence (no threads, no filesystem,
   no process, no sockets — the capability set *is* the JS/Wasm host imports the page registers),
   so it stresses the same core properties from the other side: executor-agnostic loop, facade
   storage, provider as a gateway (a page cannot hold a provider key), static capability catalogue,
   byte-budgeted context window. What it gives back: the browser sandbox is the confinement, a
   DOM surface is a natural approval UI, and the host contract is exactly the JigsawFlow shape.
   See §6b.

What this buys on desktop: every OS assumption that survives in the core is exactly what breaks a
macOS/Windows build, so the embedded stress test and the cross-platform port are the same refactor
from two directions.

---

## 1. Obstacles measured in the current tree

| # | Obstacle | Evidence | Nature |
|---|---|---|---|
| O1 | Unconditional Unix/Linux dependencies | `nix`, `libc`, `landlock` are unconditional deps; the engine-only `cargo tree --no-default-features` still lists 286 tree entries, 36 of them heavy (`reqwest`, `rustls`/`ring`, `tokio`, `landlock`, `nix`, `cap-std`, `toml`, `serde_json`) | target-gate deps + source |
| O2 | No `cfg(target_os)` split anywhere in `src/` | `tokio::net::unix` (`facades/socket.rs`), `std::os::unix::fs::*` (`socket`, `conversation_file`, `session_file`), `Command::pre_exec`, `tokio::signal::unix` (`components/runtime.rs`), `libc::geteuid`/`flock`/`kill`, `/proc/<pid>/stat`, `/dev/urandom`, `/dev/null`, `/dev/zero` | source gating |
| O3 | Facades are unconditional even in a plain engine build | `lib.rs` gates only `commands` (`cli`) and `testsupport`; `pub mod facades;` always compiles `socket.rs`, `confinement.rs`, `process.rs`, … | build-shape split |
| O4 | `cli` bundles two incompatible surfaces | `cli` implies `provider-genai` (D32) and pulls `commands/start.rs`, `client.rs`, daemon/socket, together with portable `-p` one-shot, `config`, `replay`, `mcp serve` | feature split |
| O5 | Transport is a Unix socket + `flock` + uid/0600/0700 checks | `facades/socket.rs`: `UnixListener`, `flock(LOCK_EX\|LOCK_NB)`, `uid()` checks, `sun_path` length check; runtime dir is `$XDG_RUNTIME_DIR/innervate/v1` or `temp_dir()/innervate-<uid>/v1` | facade, per-target implementation |
| O6 | Supervisor is Unix-shaped | process groups, SIGTERM→SIGKILL, `setrlimit` in `pre_exec`, `/proc` liveness, `ExitStatusExt::signal()` (`facades/process.rs`) | facade, optional module |
| O7 | Confinement is Linux Landlock | `landlock` crate + Linux-only path rules (`/etc/ld.so.cache`, `/dev/urandom`, `/dev/null`) in `facades/confinement.rs` / `domain/confinement.rs` | facade, reduced elsewhere |
| O8 | Filesystem authority uses Unix ownership/mode bits | `MetadataExt::uid()`, `PermissionsExt`, `OpenOptionsExt` in file stores; `uid()` verified on every read/write | facade, per-target + honest reduction |
| O9 | Paths are XDG/`HOME` only | `XDG_RUNTIME_DIR`, `XDG_STATE_HOME`, `XDG_CONFIG_HOME`, `HOME`; on Windows they are unset → clean error, not usable | resolver seam |
| O10 | RNG is `/dev/urandom` with a time+pid fallback | `facades/random.rs` — fallback is not acceptable for approval tokens once the device read fails | small OS seam (`getrandom` or per-OS) |
| O11 | Shell-refusal list is Unix-only | `domain/tool_validation.rs`, `components/tools/process.rs` (`sh`, `bash`, `dash`, `/bin/sh`); Windows adds `cmd.exe`, `powershell`, `pwsh` | policy table (moot if process tools are absent) |
| O12 | Tests and dev-dependencies are Unix-bound | `tests/{confinement,process_tools,security,containment}.rs` use `std::os::unix`, `UnixStream`, `/proc`, `sh -c`, `mkfifo`, `kill`; `rustix` dev-dep; CI is Ubuntu-only; release matrix is two Linux targets | gate tests per target, add CI jobs |

Premise check recorded so it does not harden into folklore: **"Windows has no IPC" is inaccurate.**
Windows 10 1803+ carries AF_UNIX in the OS; what is absent is Rust/tokio's `UnixStream`
(`cfg(unix)`). "No daemon on Windows" is therefore a *scope choice* (option A), while a port is a
real but bounded facade implementation (option B). The discussion settled on the transport being a
module and the daemon reachable over a port as the portable shape.

---

## 2. Consensus — the layering

One repo, four layers, expressed as Cargo features plus target gating:

| Layer | Contents | Portability rule |
|---|---|---|
| **core** | `contracts/`, `domain/`, run loop, policy/validation, registry | OS-free; `no_std + alloc` capable; executor-agnostic (no tokio in the loop) |
| **backends** | clock, random, storage, fs, process, network, transport, confinement, provider adapters | selected per target by feature; a missing backend = null object; a reduced backend = honest report |
| **surfaces** | daemon + CLI (desktop), firmware loop (embedded), library embedding | host apps choose which; `cli` portable vs `daemon`/`ipc` Unix-or-port |
| **os** | Landlock, Unix supervisor, Unix socket / TCP transport, uid/ACL checks | `cfg(target_os)` / `cfg(unix)` gated, optional |

Two mechanisms, not interchangeable:

- **Cargo features** express *choice* — which surface/backend a build carries (`cli`, `daemon`/`ipc`,
  `demo`, `mcp`, `provider-genai`, `test-support`, `confinement-landlock`, `supervisor-unix`, …).
- **Target gating** expresses *OS facts* — `landlock` under
  `[target.'cfg(target_os = "linux")'.dependencies]`, `nix`/`libc` under
  `[target.'cfg(unix)'.dependencies]`, and `cfg(target_os)` on the call sites. A feature gate alone
  still drags the crate into the dependency graph; a target gate alone cannot stop a feature from
  pulling in an unavailable surface.

Existing precedent: `[[bin]] required-features = ["cli"]`, `[[test]] required-features`, D25
("the published crate is the engine, host surface opt-in"), D26 demo tools, D32 `full`. The step
being taken is to make that boundary *per backend/surface* rather than one coarse `cli`.

Consequences for the CLI surface: daemon-bound subcommands must be `cfg`-gated out on a build
without the daemon feature, not left advertising dead commands in `--help` (a refused or absent
capability is stated, not implied).

---

## 3. Daemon, transport and the security delta of a port

Moving the control plane from a Unix socket to a loopback TCP port is a facade swap, and the
`Transport` contract exists for it. The guarantees that must be **replaced, not assumed**:

| Unix-socket guarantee | Loopback-port replacement |
|---|---|
| `0600` socket file + `0700` dir + uid ownership check = only the owning user connects | bind `127.0.0.1` only + a per-start bearer token written to a per-user file with restrictive permissions (or an OS-level peer check where available); any local process can reach the port, so the token is the gate |
| `flock(LOCK_EX \| LOCK_NB)` = single instance | lock file: `flock` on Unix, `LockFileEx` on Windows; or PID + liveness check |
| fixed socket path | fixed port or OS-assigned port advertised in a runtime file; collision handling |
| stale-socket recovery (connect first, verify type/ownership, no blind unlink) | connect first, verify token/handshake, no blind unlink; stale-port must not be trusted without handshake |

Normative effect on **R3** (socket permissions, single-instance lock, instance-ID handshake): on a
target without the daemon surface, R3 is *not applicable*, not silently weakened; on a target with
a port daemon, R3's spirit is preserved by the token + lock + handshake, with the mechanism named
per platform. That distinction has to be written where R3 lives, not left implicit.

---

## 4. Platform reductions — what each target can honestly claim

| Capability / guarantee | Linux | macOS | Windows | Embedded (ESP32-class) | Browser (WASM) |
|---|---|---|---|---|---|
| Core loop, contracts, policy, capabilities | yes | yes | yes | yes (pruned core) | yes (pruned core) |
| Daemon / control transport | Unix socket | Unix socket | loopback TCP (or named pipe); daemon optional | none (firmware is the host) | none — in-process library call |
| Confinement | Landlock | reduced / none (honest report) | reduced / none (honest report) | none | host sandbox (browser) — deny by absence of imports |
| Process supervisor | Unix groups + rlimits | Unix groups + rlimits (`RLIMIT_AS` weak) | Job Objects (new backend) or module absent | not registered | not registered |
| Filesystem authority (`fs.*`) | dirfd + uid/mode checks | same | `cap-std` handle-relative; ACL-based or reduced checks | not registered | not registered — host storage capability (IndexedDB/OPFS) |
| Paths / config | XDG | XDG fallback / `$HOME` | `%APPDATA%`/`%LOCALAPPDATA%` resolver needed | compile-time / `Config` contract | `Config` supplied by the host (no files) |
| Random | `/dev/urandom` | `/dev/urandom` | OS RNG via `getrandom`/per-OS seam | hardware RNG | host RNG import (`crypto.getRandomValues`) |
| Shell-refusal list | Unix shells | Unix shells | add `cmd.exe`, `powershell`, `pwsh` | n/a | n/a |
| Interactive approval | over daemon socket | over daemon socket | policy-decided in one-shot, or over port | policy-decided | host UI (DOM), API request/response (D41) |

`docs/proposal.md` §"Platform honesty" already resolves the confinement row: reduced security is
explicitly permitted and must be reported, never claimed equal.

---

## 5. Coupling audit — what the embedded stress test found in the core

`cargo tree --no-default-features -e normal`: 286 entries. The core's coupling to `tokio`/`std` is
shallow and specific:

| Coupling | Location | Portable replacement |
|---|---|---|
| `tokio_util::sync::CancellationToken` | 5 contracts (`tool`, `run_service`, `process`, `network`, `provider`), 10 occurrences | small own cancellation type (atomic + waker), executor-agnostic |
| `tokio::sync::{mpsc, Semaphore}` | `components/run_loop.rs` | `futures`-style channels + own semaphore, or an executor seam; `no_std + alloc` compatible |
| `std::panic::catch_unwind` | `boot/containment.rs` (D17 clause 3) | no replacement under `panic=abort`/`no_std`: clause 3 (retire a panicking singleton in-process) is lost; clauses 1/2/4 stand and are documented as such |
| `std::{pin, future, path, sync, time, collections}` | contracts and domain (light use: 10/9/6/4/3/2/1 occurrences) | `core::` equivalents; `std::path` in the fs contract becomes a path/handle abstraction or is feature-gated |
| `singleton-registry` | core DI substrate | `no_std` mode of the same crate (static/fixed-capacity storage, `RefCell`/critical-section instead of `RwLock`, no `HashMap`) |

Everything else heavy sits in facades where the layering already allows it to be omitted.

---

## 6. Embedded stress test — ESP32-class device

**Architectural fit — the part that holds.** A device's firmware is the host: it registers the
peripherals it owns (`gpio.write`, `i2c.read`, `sensor.read`, `delay`) as typed capabilities with
descriptions and schemas, and drives the loop in-process. The model's entire knowledge of the
hardware is those descriptions — the capability catalogue *is* the device's spec surface, so
schema quality (names, units, ranges, side effects) is the hardware interface design pressure, not
an engine concern. No engine concept needs to change for an agent that controls peripherals.

**Requirements — all mandatory, only staging is a choice:**

- **(a) Executor-agnostic core.** Tokio does not run on an ESP32 (no `mio`/OS threads); the loop
  needs a single-threaded executor, timers via the `Clock` contract, and no `tokio::sync` in core.
- **(b) `no_std + alloc` core, static registry, no `std::path`/`std::env`.** Needed for the
  bare-metal tier; alternatively the first device tier keeps `std`.
- **(c) Provider as a facade.** The only genuine choice, decided by RAM: a *gateway provider*
  (device speaks plain HTTP/UART/ESP-NOW to a host process that holds TLS, keys and redaction) vs
  in-device mTLS. TLS in 520 KB SRAM alongside a WiFi stack is not a realistic default; the
  gateway is recommended and also removes the API key from flash on a physically accessible
  device.
- **(d) Static capability catalogue + byte-budgeted conversation window.** Per-tool JSON schema
  strings as `&'static str`/const tables; the context-window guard reused as a byte-budget
  truncation policy (no tokenizer).
- **(e) Accept the loss of in-process panic retirement.** `catch_unwind` is unavailable under
  `panic=abort`/`no_std`; D17 clause 3 is dropped, clauses 1/2/4 remain.

**Hardware facts used (public knowledge, not measured here):** original ESP32 ≈ 520 KB SRAM
(Xtensa LX6), ESP32-S3 ≈ 512 KB SRAM with optional PSRAM (Xtensa), ESP32-C3/C6 RISC-V, WiFi/BLE
on-chip. With `esp-idf` a `std` Rust application is possible (newlib + threads), leaving a few
hundred KB of heap after IDF and WiFi; bare-metal `esp-hal` requires `no_std + alloc`.

**Recommended staging:** first device target = **ESP32-S3 + esp-idf + `std`** (keeps `std`, drops
tokio I/O and the whole desktop surface, uses a gateway provider); second card = bare-metal
`no_std + alloc` core on a smaller tier.

**Two caveats to carry into any device story:**

1. **Hardware capabilities are supervisory, not real-time.** An LLM round-trip (tens of ms to
   seconds) cannot close a control loop on a pin or motor. The firmware owns the tight loop and
   the interlocks/range checks; the agent's capability is a request/observe interface against a
   device-owned state machine. Policy/validation in the engine is a gate in front, not the safety
   mechanism.
2. **The device must fail closed on physically unsafe values itself.** The engine denies by
   contract (R20), but a value that passes validation can still be dangerous on real hardware; the
   firmware enforces limits, not only the policy profile.

## 6b. Browser stress test — WebAssembly in a page

**Architectural fit — the part that holds.** The page *is* the host: it registers its own
capabilities (DOM mutation, app state, IndexedDB/OPFS storage, `fetch`, user-gesture-gated
WebSerial/WebUSB/WebBluetooth) as typed `Tool`s with schemas, and drives the loop in-process as a
Wasm module. Nothing in the engine needs a "browser" concept; a browser capability is a capability
like any other, and the sandbox is not a guarantee the engine provides — the browser's import
boundary is the confinement, honestly reported as `host_sandbox`, never as Landlock-equivalent.
What is stressed harder than on a desktop:

- **No OS services, by construction.** No threads (without COOP/COEP + SharedArrayBuffer), no
  filesystem, no process, no sockets, no `std::time::Instant::now` on `wasm32-unknown-unknown`.
  The `Paths`, `Fs`, `Process`, `Network`, `Transport`, `Clock`, `Random` facades are either
  absent (null object, D17) or served by a host-import backend.
- **Provider key cannot live in the page.** A browser bundle and its storage are readable by the
  user and the page's own scripts; a provider key in Wasm is a disclosed key, and direct browser
  `fetch` to a provider is CORS-bound and leaks the key. The realistic shape is the same as the
  ESP32 gateway: the page speaks to a host/edge gateway holding the key, TLS, redaction and spend
  caps; the gateway implements the `Provider` contract, so the engine is unchanged.
- **Static capability catalogue + byte-budgeted window.** Wasm binary size wants the engine
  pruned; the capability list is a compile-time table and the context window is the same
  byte-budget policy as §6(d) (no tokenizer in the bundle).
- **Storage is host storage.** `ConversationStore`/`SessionStore` are contracts; a page backs
  them with IndexedDB/OPFS (or memory), never a filesystem path. Durable replay survives a
  reload if the host implements the store; the engine does not assume one.
- **Approvals have a native surface.** The DOM is the approval UI: an API request/response
  (D41) with a card rendered from the executable action is the natural implementation;
  default-deny and expiry stand unchanged.

**Requirements — all mandatory, staging is a choice:**

- **(a) Executor-agnostic core** — the same C6 work as §6: no `tokio` in contracts/loop; a
  single-threaded executor (the page's microtask queue) and `Clock` via host import.
- **(b) `std`-tolerant core but no `std` OS use** — `wasm32-unknown-unknown` has `std` + `alloc`;
  `no_std` is not required for the browser tier (it is for bare-metal ESP32), but no `std::fs`,
  `std::net`, `std::process`, `std::env`, `std::time::Instant::now` may be reachable from the core.
  The host-import seam (`wasm-bindgen`/`js-sys` or raw imports) lives in the surface crate, never
  in the core.
- **(c) Provider as a facade with a gateway default** — the same rule as §6(c); the browser is
  the strongest case for it (a key in the page is exposed by definition).
- **(d) Static capability catalogue + byte-budgeted window** — as §6(d).
- **(e) No in-process panic retirement** — on a Wasm module built `panic = "abort"` (the default,
  and the size-optimal choice), D17 clause 3 is forfeited exactly as on bare metal; clauses 1/2/4
  stand. A page can catch a trap and re-instantiate the module, which is the host-level equivalent
  and is a host decision, not an engine guarantee.

**Recommended staging:** first browser target = `wasm32-unknown-unknown` + a host-import surface
crate (a tiny page registering two domain capabilities and a mock/gateway provider), on the same
C6 executor-agnostic core as the ESP32-S3 `std` tier. Second = `wasm32-wasip1` if a server-side
Wasm use appears (it comes with filesystem/clock and exercises the same facades).

**Caveat carried into any browser story:** the sandbox protects the machine from the page, not the
page from itself. A capability the host registers is a capability the model can trigger; the
host's own validation (not the engine policy alone) enforces what a DOM/storage capability may do,
and a page-side approval card renders from the executable action, not from model text.

---

## 7. Direction implication for the decision log (recorded as D42)

Taking this direction implies one decision that **amends D35 clause 3's platform framing**:

> The engine core is OS-free and executor-agnostic. Every OS-specific guarantee or feature is a
> facade module that may be absent (not registered → the registry's null object) or reduced
> (honest report in diagnostics); no platform may claim equivalent confinement or supervision
> without a tested backend. The daemon's transport is a facade; a portable target reaches the
> daemon over a loopback port with token auth, not a Unix socket. The platform tiers are Linux/Unix host (full), Windows/macOS
host (portable surface, honest reductions), ESP32-class embedded and browser/WASM (core plus
host-registered capabilities, provider via a gateway by default).

**Recorded as D42** (`docs/decisions.md`), amending D35 clause 3; the implementation is the
portability lane in `roadmap/ROADMAP.md`. `docs/reference.md` §Platform, `docs/proposal.md`
§Constraints and boundaries and `README.md` carry the same direction with honest current-state
wording.

---

## 8. Open items the story must decide

| # | Question | Options / notes |
|---|---|---|
| Q1 | Desktop transport default: Unix socket where available, loopback TCP everywhere, or TCP always? | TCP always unifies the code path; keeping the socket on Unix keeps the stronger filesystem gate |
| Q2 | Daemon on Windows: absent (option A) or over a port (option B)? | If B, the work is the `Transport` + lock backend; if A, the daemon subcommands are `cfg`-gated out |
| Q3 | Feature names and the split of `cli` | e.g. `cli` (parser + one-shot + config + replay) and `daemon`/`ipc` (start/client/transport); `full` updated; `[[bin]]` `required-features` |
| Q4 | How reduction is expressed per module | confinement = backend reports `reduced`/`off`; process/filesystem = module not registered → null object; pick one rule per module and state it |
| Q5 | Path resolution | add a `Paths` seam (`XDG`/`HOME` on Unix; `%APPDATA%`/`%LOCALAPPDATA%` on Windows; compile-time on embedded) and move the existing env reads behind it |
| Q6 | RNG | `getrandom` (or per-OS seam) replacing `/dev/urandom` + time/pid fallback |
| Q7 | Approvals without a daemon | confirm policy-decided is the documented behaviour for one-shot/embedded, not a silent downgrade |
| Q8 | Embedded provider default | gateway provider recommended; mTLS only for large-RAM parts |
| Q9 | `no_std` timeline | separate card after the `std`-tier device target |
| Q10 | Cross-platform CI | add macOS + Windows jobs; gate the Unix-only test suites; dev-dep `rustix` target-gated |
| Q11 | Browser provider shape | gateway default (page → gateway holds key/TLS/redaction/spend caps); a direct-key mode only with explicit disclosure and CORS-compatible endpoints |
| Q12 | Browser host surface | crate + example page (host-import capability registration, gateway provider, approval card, IndexedDB/OPFS session store); `wasm-bindgen` only in the surface, never the core |
| Q13 | Wasm tiers | `wasm32-unknown-unknown` first (browser); `wasm32-wasip1` only if a server-side Wasm use appears |

---

## 9. Suggested story cards (not committed)

| Card | Content | Depends on |
|---|---|---|
| C1 | feature/target split: target-gated deps (`landlock`, `nix`, `libc`), split `cli` from `daemon`/`ipc`, gate daemon subcommands out of `--help`, make `facades` conditionally compiled | — |
| C2 | `Transport`/lock facade: portable loopback TCP with token auth + per-platform lock (`flock`/`LockFileEx`); keep Unix socket implementation | C1 |
| C3 | confinement backend per target: Landlock on Linux, honest `reduced`/`off` elsewhere; `ConfinementMode` platform-aware | C1 |
| C4 | `Paths` resolver + OS RNG seam; Windows/macOS state/config/runtime dirs | C1 |
| C5 | test gating + macOS/Windows CI and release targets (per curated target list) | C1–C4 |
| C6 | executor-agnostic core: replace `tokio_util::CancellationToken` and `tokio::sync` in contracts/loop | — |
| C7 | `no_std + alloc` core: `core::` types, `no_std` registry mode, documented loss of D17 clause 3 | C6 |
| C8 | device crate/example: ESP32-S3 host, gateway provider, peripheral capability schemas, byte-budget window | C6, C7 (or std-tier only: C6) |
| C9 | browser crate/example: `wasm32-unknown-unknown` host-import surface, registered page capabilities (DOM/storage), gateway provider, approval card, IndexedDB/OPFS session store, byte-budget window | C6 (C7 not required for the `std`-tolerant wasm tier) |
| C10 | per-tier facade inventory: every contract the core names has a null-object or host-import backend, and `runtime.status`/diagnostics reports the tier and its reductions | C1, C3, C4 |

---

## Disposition table

| # | Finding | Disposition | Where it goes |
|---|---|---|---|
| O1 | Unix/Linux crates are unconditional deps | target-gate | C1 |
| O2 | No `cfg(target_os)` split in `src/` | source gating at the OS seams | C1–C4 |
| O3 | Facades unconditional even in an engine build | make OS-bound facades optional modules | C1 |
| O4 | `cli` bundles portable and daemon surfaces | split features | C1 |
| O5 | Transport is Unix socket + `flock` + uid/0600/0700 | facade; TCP-port implementation + token/lock replacement | C2 |
| O6 | Supervisor is Unix-only | optional module; Job Objects backend later | C1 (absent) / later card |
| O7 | Confinement is Landlock | per-target backend, honest reduced mode | C3 |
| O8 | File authority uses uid/mode | per-target checks + documented reduction | C4 |
| O9 | Paths XDG/HOME only | `Paths` seam | C4 |
| O10 | RNG `/dev/urandom` + weak fallback | OS RNG seam | C4 |
| O11 | Unix-only shell-refusal list | policy table when process tools exist | later card |
| O12 | Unix-only tests/dev-deps/CI | gate + add platform CI jobs | C5 |
| Q1–Q7 | desktop/daemon/approval choices | settle in the story, then record the decision | decision + roadmap |
| Q8–Q9 | embedded provider/no_std | device card | C8 |
| Q11–Q13 | browser provider/host surface/wasm tiers | settle in the browser card, then record the decision | C9 |
| Core couplings | cancellation, channels, `catch_unwind`, `singleton-registry` | core portability work | C6, C7 |
| Browser tier | no threads/fs/process/sockets, provider key cannot live in the page, host-import capability set, DOM approvals, host storage | surface crate + example (§6b) | C9, C10 |

---

## Verified vs inferred

**Verified by reading:** `Cargo.toml` (features, deps, `[[bin]]`/`[[test]]` `required-features`,
`[profile.release] panic = "unwind"`), `Cargo.lock`/`cargo tree --no-default-features` counts
(286 tree entries; 36 heavy-name entries), `src/lib.rs` (`pub mod facades;` unconditional),
`src/contracts/*.rs` (`CancellationToken` in `tool`, `run_service`, `process`, `network`,
`provider`; `std::` usage profile), `src/components/run_loop.rs` (`tokio::sync::{mpsc, Semaphore}`),
`src/boot/containment.rs` (`catch_unwind`), `src/boot/mod.rs` (null-object-first rule, per-module
containment and `BootReport`), `src/facades/{socket,process,confinement,config,conversation_file,session_file,random,demo}.rs`,
`src/domain/{confinement,tool_validation}.rs`, `src/components/runtime.rs` (`tokio::signal::unix`),
`src/commands/{oneshot,client,start,dispatch,mcp,config}.rs` (one-shot and MCP are socket-free;
`start`/client are not), `tests/{confinement,containment,security,process_tools}.rs` and
`tests/integration/`, `.github/workflows/ci.yml` (Ubuntu-only gate; Linux-only release matrix),
`docs/decisions.md` D35, `docs/reference.md` §Platform, `docs/proposal.md` §Constraints and
boundaries, `README.md` status lines, `reviews/README.md`.

**Inferred / not verified this session:** Windows and macOS compile/run behaviour (no
cross-target build or CI run performed); the ESP32/ESP32-S3/ESP32-C3/C6 SRAM and peripheral figures
(public hardware facts, not measured); the statement that tokio cannot run on ESP32 (from tokio's
platform support, not an attempted build); the order-of-magnitude TLS/RAM estimate for `rustls` +
WiFi on a 520 KB-SRAM part (reasoned, not benchmarked on a device); `LockFileEx`/Job-Object/ACL
specifics on Windows (named from platform knowledge, no prototype). Nothing in §6 was run on
hardware. For §6b: no wasm build was attempted; the `wasm32-unknown-unknown` platform facts (no
threads without COOP/COEP, no `std::fs`/`net`/`process`, `Instant::now` unsupported, `getrandom`
needing the `js` feature) are from Rust platform documentation, not measured here; the browser
CORS/key-exposure argument is reasoned from the web platform model, not tested against a provider.
