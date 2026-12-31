# Review — containerised agent environment: isolation, serving, GUI/TUI, multimodal operations

**Date:** 2026-12-31
**Scope:** the direction of running the agent in its own container environment, serving it to a
GUI/TUI surface, and giving the model a bound set of system operations (and media) so the
environment can test, present, and perform non-LLM work inside the sandbox — ChatGPT-like
operational capability.
**Method:** code and doc reading (`src/`, `docs/reference.md`, `docs/use-cases.md`,
`docs/decisions.md`, `docs/proposal.md`). No runtime or container experiments.
**Relation to existing material:** `docs/use-cases.md` §3 already sketches the
container-as-capability-environment shape; this review measures the current engine against that
sketch and against the wider GUI/TUI + multimodal goal.

---

## Verdict

The isolation and control-plane foundation is solid and coherent with the container direction:
one foreground daemon per runtime dir, a host-owned policy snapshot per run, argv-only process
supervision with group kill and rlimits, dirfd-relative filesystem access, connect-time egress
for `http.get`, Landlock as an optional kernel boundary, an append-only audit log with replay,
a reconnectable event stream (`runs.attach`) and a fail-closed approval protocol. That is the
right engine for a disposable container with a GUI/TUI client in front of it.

Three things are structurally missing for the stated goal, in order of weight:

1. **Multimodal content does not exist in the model layer.** `MessageContent` is Text / ToolCalls
   / ToolResult only; tool results are stringified JSON into the provider message. No image,
   audio or file parts; no media store; no provider mapping.
2. **No operational (screen/input/browser/audio) tool family**, and no display server in any
   deployment recipe.
3. **The engine's egress policy is not a network sandbox.** Landlock does not confine TCP, `http.get`
   is only one path to the network, and any allow-listed subprocess or MCP server can open
   sockets. In-container this must be stated as a *deployment contract* (container network
   boundary), not an engine guarantee.

Two design-fit issues matter for a job-per-container service: Landlock is applied **once at daemon
start** with the boot policy's roots (so one daemon = one kernel domain, not one per run), and
there is **no container image / deployment artifact** in the repo.

---

## What exists and aligns

### Engine shape for a sandboxed environment

- **One process, one job model.** D25's `start` is a foreground daemon; D1's single-instance rule
  fits one container = one runtime dir = one instance. Clean SIGINT/SIGTERM exit unlinks the
  socket (`components/runtime.rs:137–160`).
- **Policy is host-owned, immutable for the run**, snapshotted and recorded per run
  (`domain/policy.rs`; `SessionEntryKind::PolicyRecorded`). Everything the model may do is a
  registered tool gated by that snapshot — no ambient capability.
- **Kernel boundary (optional).** `confinement = "landlock"` applies a ruleset before the async
  runtime is built; `require_confinement = true` refuses to start without it (`docs/reference.md`
  → Kernel confinement; `facades/confinement.rs`). Honest reporting (`confined` / `partial` /
  `unavailable` / `off`) is exactly what a container healthcheck should read.
- **Process supervision.** `process.run`: argv only (never a shell), a new process group, group
  SIGTERM→SIGKILL and reap, capped stdout/stderr, cleared+scrubbed env, deadline, optional
  `RLIMIT_CPU`/`RLIMIT_AS` applied pre-exec (`facades/process.rs:98–115`).
- **Filesystem at the object, not the string.** `fs.*` through `cap-std` dirfd-relative access,
  symlink policy, byte/entry caps, roots from the run's snapshot (`facades/fs.rs`).
- **Egress at connect time** for `http.get`: pinned `SocketAddr`, redirects refused, private /
  loopback / link-local / metadata ranges refused, body streamed to a cap (`facades/network.rs`).
- **MCP edge** (import external tools, export catalogue over stdio) lets a container plug in
  domain tool servers without touching the loop (`components/mcp.rs`).
- **Audit + replay + deterministic demo** (`--features demo`, scripted provider, NDJSON
  `run --json`) is a good testing and presentation harness with zero keys.
- **Transport seam** (`contracts/transport.rs`) is the intended place for HTTP/WebSocket later;
  `runs.attach { run_id, from_seq }` already supports resume/mid-run attach, and the event
  registry is in-memory broadcast per run (`components/runtime.rs`).

### Documentation baseline

`docs/use-cases.md` §3 names the target already: disposable container supplies the capability
environment, innervate is the engine, a thin host service accepts a job, unpacks into
`/work/<job>`, runs with `allowed_roots` = that workspace, and returns the produced artifact;
capabilities come from the image and the policy; `python3` inside a disposable container is the
intended sandbox for R17; the web UI is a consumer that streams `RunEvent`s.

---

## Gaps, by severity

### 1. Multimodal content is structurally absent — HIGH (blocks the "ChatGPT-like" operational goal)

- `domain/message.rs`: `MessageContent` has exactly `Text { text }`, `ToolCalls { calls }`,
  `ToolResult(ToolResult)`. There is no image, audio, file/document or mixed content part.
- Provider mapping stringifies tool results: `GenaiToolResponse::new(call_id,
  result.output.to_string())` (`facades/provider_genai.rs:316–320`). A screenshot tool could
  return base64 in JSON, but the model would receive a giant JSON string, not an image part, and
  it would be priced/truncated as text bytes.
- `fs.read` is UTF-8 lossy (`docs/reference.md` → `fs.*`; `facades/fs.rs:292`–`read_capped`) —
  binary reads are not representable as model input.
- No media/artifact store: nothing content-addressed, no MIME, no lifecycle tied to the job or
  session, no provenance for generated files.
- No provider/media capability declaration (which models accept images, per-provider part shape)
  and no accounting for media tokens.

**Recommendation:** introduce content blocks (`MessageContent::Image { source, media_type,
detail? }` / `File { artifact_ref }`) plus an immutable **artifact store** contract (content
hash, MIME, bytes, origin: upload / tool output / generated), and an adapter mapping per
provider. Tool results gain an optional media part list. Budgets/pricing extend to media; the
transform pipeline caps dimensions/bytes and records provenance. This is the single largest
enabler — a GUI/screenshot capability is useless to the model without it.

### 2. No operational tool family (screen, input, browser, audio) — HIGH for the stated goal

Current shell is `fs.*`, `process.run`, `git.read`, `http.get`, `expert.<name>`, MCP. Nothing
for: display capture (`screen.capture`), input injection (`input.click/type/key`), window
management, browser drive (CDP/Playwright wrapper), clipboard, audio. There is no display server
in any deployment recipe (the engine is a headless CLI/daemon).

**Recommendation:** treat these as a new **operational tool family** (narrow verbs over one
resource domain, R12) backed by the container's headless display stack (Xvfb/Wayland headless +
a browser), returning image blocks through gap 1. Decide the confinement interaction explicitly:
X11/Wayland sockets, `/dev/shm`, GPU devices, `/tmp` — inside a container the container boundary
carries this; inside the daemon Landlock would need grants the current ruleset does not make.
Keep the tool family a host capability (registered tools through the crate or via MCP), not
engine code.

### 3. Network confinement is a deployment contract, not an engine fact — HIGH (must be stated)

- Landlock ruleset in `facades/confinement.rs` covers filesystem and exec only; the reference
  explicitly says network egress is **not** covered (ABI v4+ could restrict TCP, not requested).
- `http.get`'s connect-time decision gates only that tool. `process.run` can execute any
  allow-listed binary (curl, python3, git, a browser, an MCP server) that opens sockets freely.
- Therefore the container must be the network boundary: `--network none` or an egress proxy/sidecar
  with an explicit allow-list; the image defines which binaries exist. This needs to be written
  down as the sandbox contract (and ideally verified by a test: an allow-listed executable must
  fail to reach a loopback/private address in the reference deployment).

### 4. Landlock granularity vs a multi-job container — MEDIUM

The ruleset is applied once at daemon start with the boot policy's `allowed_roots` (D12), before
the async runtime exists. Consequences:

- One daemon = one kernel domain. A second job with a different workspace/root cannot widen or
  narrow it; Landlock cannot be relaxed after `restrict_self`.
- The daemon's own runtime dir + temp root and the allowed executable/library dirs are baked into
  the domain.
- A per-run policy snapshot still gates tools in-process, so the *policy* can be per run for
  embedders, but *kernel* confinement cannot.

**Recommendation:** for the container service choose one of: (a) **one container per job** (the
fits-D1 shape; simplest, matches use-cases §3), or (b) embed the library and fork/exec a confined
child per job, or (c) rely on the container boundary and keep Landlock as daemon-wide defence in
depth with `require_confinement` optional. Do not promise per-run kernel domains until a design
supports it.

### 5. No container image / deployment artifact — MEDIUM

No Dockerfile, compose, pinned base image, seccomp/AppArmor profile, read-only-rootfs +
tmpfs-writable-path recipe, or healthcheck. Practical requirements the image must satisfy:

- A writable `$XDG_RUNTIME_DIR` for the socket (`$XDG_RUNTIME_DIR/innervate/v1/control.sock`,
  `0700` dir / `0600` socket) and a writable state dir if `session_store = "file"` or durable
  conversations are wanted (`$XDG_STATE_HOME/innervate/...`).
- The run-scoped temp root is `$TMPDIR/innervate-run-<pid>` (`facades/fs.rs:47`) — per process,
  **shared across runs** in one daemon; a multi-job container needs a per-job temp strategy or
  accepted shared scratch.
- `INNERVATE_PROVIDER_KEY` injected from the host at run time (never baked into the image);
  config file copied read-only.
- Resource caps for the daemon itself (cgroup memory/CPU/pids, disk quota) — the engine's limits
  cover subprocess rlimits and per-run budgets, not the daemon process or disk growth.
- A healthcheck that reads `status` (`confinement.state`, module roster) rather than a sleep.

### 6. Serving a GUI/TUI: transport and client surface — MEDIUM

- There is no HTTP/WebSocket transport and no auth; the only transport is the Unix socket, local
  to one uid, with length-prefixed framing (`contracts/transport.rs`, `facades/socket.rs`). D25
  deliberately keeps a TUI/UI out of the engine crate as a separate consumer.
- A GUI/TUI consumer has two viable shapes today: (a) in-container client reading the socket
  (or mounting the socket volume into a sidecar), or (b) an embedder HTTP service around the
  library (`RunService`) that streams `RunEvent`s (use-cases §3). `runs.attach` + `--json` NDJSON
  give reconnection and ordered events; approvals are already an explicit protocol
  (`approval.respond { run_id, call_id, token, outcome }`) so a GUI can render the approval card
  from canonical resource + effect class + reason.
- Missing for presentation/ops: no server push of tool-output media to a UI, no artifact
  download endpoint, no conversation listing/management (D30 explicitly not in scope), no
  per-run cancellation from a UI beyond `runs.cancel`, and no auth (must stay outside the engine
  — the sidecar/service owns it).

**Recommendation:** keep the engine transport-free; build the GUI/TUI as a consumer over either
the socket or an embedding HTTP service. If the GUI must live outside the container, define the
socket-mount or a small WebSocket bridge over `RunEvent` as the host piece — do not grow a second
protocol into the engine.

### 7. `python.run` / compute in the sandbox — LOW (policy decision, not code)

R17 deferred `python.run` because an interpreter is shell-with-different-syntax outside a real
isolation boundary. The container is that boundary; use-cases §3 already says the general
interpreter is acceptable inside a disposable, workspace-scoped, network-limited container. For
planning: either keep `process.run` allowing an interpreter from the image (simplest), or
re-introduce a supervised container/WASM capability with explicit host functions and resource
limits. Record the choice as a decision rather than leaving R17 ambiguous in the container era.

### 8. Artifacts / outputs for "present and test" — LOW/MEDIUM

There is no first-class artifact object: outputs are files under `allowed_roots`, a per-process
temp dir, or JSON tool results. A presentation surface needs named, inspectable, immutable
outputs (screenshots, generated files, reports) tied to a run/session, retrievable by a UI.
This partly overlaps gap 1 (media/artifact store) — one store contract should serve both.

---

## Scorecard

| Requirement | State |
|---|---|
| Disposable environment boundary | container is the right outer boundary; no image artifact yet (gap 5) |
| Filesystem confinement | strong: policy roots + `cap-std` + optional Landlock; daemon-wide, not per-run (gap 4) |
| Process confinement | strong: argv-only, allow-list, group kill, caps, rlimits, scrubbed env |
| Network confinement | `http.get` gate only; not a sandbox — container must own it (gap 3) |
| Audit/replay/determinism | strong (session log, replay, demo provider, scripted server) |
| Serving to a GUI/TUI | socket + `runs.attach` + approvals + NDJSON events; no HTTP/WS, no auth (gap 6) |
| Multimodal model I/O | **absent** (gap 1) |
| Screen/input/browser/audio operations | **absent** (gap 2) |
| Artifact/output model | absent as a first-class object (gap 8) |
| Subprocess/interpreter sandboxing | via `process.run` allow-list + container; R17 still deferred (gap 7) |
| Daemon resource caps | subprocess rlimits + run budgets; daemon/disk left to container (gap 5) |

---

## Suggested planning order

1. **Artifact + multimodal content blocks** (gap 1 + 8): content blocks in `MessageContent`,
   immutable artifact store, provider adapter mapping, media caps. Everything visual depends on it.
2. **Container deployment contract** (gaps 3, 4, 5): reference image recipe (headless display,
   browser, tools), network boundary stated and tested, one-container-per-job shape,
   healthcheck, secret injection, writable-path layout.
3. **Operational tool family** (gap 2): `screen.*`, `input.*`, `browser.*` as host tools (or MCP
   servers) returning image/artifact blocks; confinement/display-socket notes.
4. **GUI/TUI consumer** (gap 6): socket-attached or embedding HTTP service; approval cards,
   event stream, artifact retrieval; no auth inside the engine.
5. **Record the R17 / interpreter decision** (gap 7) for the container era.
