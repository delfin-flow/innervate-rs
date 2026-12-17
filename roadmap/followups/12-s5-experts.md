# S5 — Reasoning-only experts (D10/R31)

## Delivered

Implementation commit: `5f834fc` (`feat(experts): reasoning-only expert tools with $meta usage
roll-up (S5, D10/R31/D16)`).

- **Domain profile.** `domain/expert.rs` defines `ExpertProfile { name, charter, not_for,
  system_prompt, selection, max_material_bytes, max_output_bytes, timeout_ms }` with
  `tool_name() -> "expert.<name>"` and `description() -> "<charter>\n\nNot for: <not_for>"`. The
  published description is built from the two required clauses, so R31's "when not to use" is part
  of the config shape (a profile without `not_for` does not start), not a documentation convention.
  `validate()` is pure and returns a typed `internal` error (`kind: "config"`, the expert, the
  field, the reason and a human `message`) — it runs once, in the config loader, never at call time.
- **Config.** `[[expert]]` array tables in `config.toml` are parsed by the existing TOML layer (no
  new dependency) into `AppConfig.experts: Vec<ExpertProfile>`; the file layer is the only one that
  sets them (`ConfigOverrides::experts` is `Option`, and no flag or environment variable exists).
  Documented defaults: `max_material_bytes = 32768`, `max_output_bytes = 4096`,
  `timeout_ms = 60000`. Charter, `not_for`, `system_prompt`, `provider` and `model` are required; a
  malformed profile fails startup with an error naming the expert, and a duplicated name is refused.
- **The tool.** `components/tools/expert.rs` implements `ExpertTool { profile: Arc<ExpertProfile>,
  provider: Arc<dyn Provider> }` — the provider is the contract, never a sibling component's
  concrete type (R7). `execute` issues **exactly one** `ModelRequest`:
  `messages: [system(profile.system_prompt), user(task [+ material])]`, `tools:
  ToolCatalog::new()`, `budget: Budget::default()`, `provider_details: Value::Null`,
  `selection: Some(profile.selection)` — streamed with the call's `cancel` token. The schema is
  strict (`task` required, `material` optional, no unknown fields); `material` over
  `max_material_bytes` is **refused** (`tool_invalid_input`, `kind: "material_too_large"`), never
  truncated.
- **The answer.** Text deltas accumulate up to `max_output_bytes` and are cut on a UTF-8 character
  boundary with `truncated: true`. `UsageUpdated` events fold into one `Usage`. `RunEnded` maps as
  specified: `Completed` → the answer, `Cancelled` (or a cancelled token mid-stream) →
  `ErrorCode::Cancelled` (the loop then ends the run `run_cancelled`, exit 8, not `tool_failed`),
  anything else → `tool_failed` (`kind: "expert_stop_reason"`); a stream that ends without
  `RunEnded` is `tool_failed` too. The whole call is wrapped in
  `tokio::time::timeout(profile.timeout_ms, …)` → `tool_failed` (`kind: "expert_timeout"`). An
  adapter that invents a tool-call event is a failure (`kind: "expert_issued_a_tool_call"`) — the
  no-recursion guarantee stays honest even against a broken adapter.
- **Effect and resource.** `resource_field()` returns `None` (no resource domain, nothing to
  canonicalise), and `effect()` is `{ ReadOnly, external_network: true, credential_bearing: true,
  idempotent: false }` (a model call is neither free nor retry-safe).
- **Usage roll-up (D16).** The tool returns `{ answer, model, truncated, "$meta": { usage } }`. The
  loop lifts `$meta` into `ToolResult.meta`, strips it from the output that enters the transcript,
  and accumulates its `usage` into the run's totals at commit — so the parent's `RunFinished.usage`
  includes delegated spend (R25) and the model never sees accounting. The convention is documented
  on `Tool::execute` and recorded as decision **D16** (a convention, not a contract change); `meta`
  is logged beside the result, so the audit record is complete.
- **Wiring.** `boot.rs` registers one `ExpertTool` per configured profile in the published
  catalogue, each over the same provider map the run loop streams from (the map routes by the
  request's typed selection — no second locator, R8). The default demo provider is now also
  registered under its own identity name, so an expert that selects `provider = "demo"` resolves
  instead of failing closed as unregistered; an unknown provider name still fails closed
  (`capability_missing`, R20).
- **Tests (28 new, 233 total).**
  - Tool level: one call ⇒ one request with `tools.is_empty()` and the profile's `selection`; two
    consecutive calls ⇒ two independent 2-message requests (no continuation); `material` over the
    cap ⇒ `tool_invalid_input` *and nothing sent*; answer over the cap ⇒ `truncated`; cancelled
    stop reason and cancelled token ⇒ `Cancelled`; a hanging provider ⇒ `expert_timeout`; a
    non-`Completed` stop reason ⇒ `tool_failed`; strict args; effect/`resource_field`; description
    carries the charter and "Not for:".
  - Run level: the real `SnapshotPolicy` with `allowed_tools` excluding `expert.review` ⇒
    `policy_denied` with no result recorded; expert usage appears in `RunFinished.usage`, the
    `$meta` is stripped from the output and present in `ToolResult.meta` and in the session log; an
    expert cancelled mid-answer ends the run `RunCancelled`, never `ToolFinished`.
  - Config: `[[expert]]` parsed with the documented defaults; a malformed profile names the
    offender; a duplicate name is refused; `tools.list`'s published catalogue carries
    `expert.review` with the charter, the "Not for:" clause and the declared effect.
  - `lift_meta` unit tests (lift + strip, plain output untouched, non-object envelope stripped and
    ignored, non-object output untouched).
- **Docs:** `docs/reference.md` gains the `[[expert]]` config table (every key and default), the
  file-only rule and an `expert.<name>` tool section; `docs/decisions.md` D10 gets its S5
  implementation status and **D16** records the `$meta`/usage convention; `docs/index.md` maps D16
  and the new sections; the README describes the expert capability and its decisions range.

## Decisions & deviations

- **The provider is injected as `Arc<dyn Provider>`, not `Arc<ProviderMap>`.** The note named the
  concrete map; R7 forbids a component importing another component's concrete type, and the
  contract is all the tool needs (the map is still the sole provider seam, constructed in boot).
- **`idempotent: false` means an expert is a `Solo` wave** under D15's planner, so two expert calls
  in one message run **serially**, not concurrently. D10's declared effect wins over S4h's
  hand-off line that hoped for parallel experts; parallel expert calls would need the effect
  declaration revisited, not a planner change.
- **The demo provider is registered under `"demo"`.** An explicit selection of the default
  provider previously failed closed as "unregistered" even though it was the run's own provider;
  an unknown name still fails closed. This is a boot-only registration change.
- **A `null` (or non-object) `$meta` is stripped and ignored**, rather than left in the output: the
  reserved key must never reach the model even through a malformed envelope.
- **Malformed provider `usage` is ignored**, not defaulted: accounting is not a gate, and a wrong
  number is worse than a missing one.
- **`Message::system` was added** (a small domain constructor) — the request needs a system message
  and the type only had `user`/`assistant`.
- **The published expert description is precomputed in `ExpertTool`** (the `Tool::description`
  contract returns `&str`), from the profile's required clauses; it cannot drift from the config.

## Verification

- `just check` green: fmt, clippy `-D warnings`, hygiene, **233 Rust tests** (was 205): the 4
  domain-profile cases, the 4 config-layer cases, the 4 `lift_meta` cases, the 12 tool cases, the 3
  run-level cases and the boot catalogue case, beside every pre-existing suite unchanged.
- `just integration` green: TypeScript, 8 files / **50 tests** (unchanged — the expert is driven by
  the Rust suite through the provider/tool contracts, and the TS suite needs no credential).
- `cargo clippy --all-targets --all-features` clean, and the expert tests also pass with
  `--features provider-genai` (the adapter's own "expert-shaped request" case still green).

## Known issues

- An expert configured with a provider that boot did not register (e.g. `genai` while the feature
  is off) fails at call time with `capability_missing`, not at startup. Failing at startup would
  mean proving registration for a provider the config might not use; the current behaviour is
  fail-closed and typed, but it is a call-time refusal.
- Expert profiles are file-only (no env/flag override). That is deliberate for now; a deployment
  that wants per-environment experts edits the file.
- `ToolResult.meta` is recorded in the session log but not rendered by the CLI's human output; a
  client that wants the delegated usage reads the event/session JSON.

## Hand-off to next story

S5 closes the v1 capability list in the roadmap (R31). Any further work starts from the open
questions in `docs/proposal.md`: parallel experts would be a declared-effect decision, not a new
mechanism.
