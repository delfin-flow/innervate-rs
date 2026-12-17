# S4e — the `genai` adapter, the completion boundary, per-request model selection

## Delivered

- **`facades/provider_genai.rs` (feature-gated, D6).** `GenaiProvider` implements the existing
  `Provider` contract over `genai` 0.7.6 (pinned; the version whose fragment shape the spike
  proved). The credential is moved into a custom `AuthResolver` at construction — `Client::new()`
  would read a provider-specific environment variable, which R21 forbids — so `INNERVATE_PROVIDER_KEY`
  is the only source and the key never enters `AppConfig`, an event, a tool description or a log
  line. The adapter builds `ChatRequest` from `ModelRequest` (system text becomes genai's `system`
  field; assistant tool calls and tool results keep their neutral shapes), publishes the task-scoped
  catalogue via `ToolCatalog::to_model_value`, and omits the `tools` field entirely when the
  catalogue is empty. `capture_tool_calls` is deliberately **not** enabled (the spike's trap: it is
  still fragment-based); only `capture_usage` is, for the terminal counters.
- **The completion boundary is the provider's end signal (R22).** `Accumulator` gained a
  `finished` marker set only by `finish_turn(&stop_reason)`: `complete()` refuses with an internal
  error until then, so a buffer that happens to parse is still not dispatchable. A duplicate id
  with a *different* non-empty name marks the buffer conflicting and `complete()` fails closed with
  `tool_invalid_input` / `reason: duplicate_call_id`; repeated ids with empty names still merge (the
  streamed fragments of one call). Malformed JSON at the boundary is the same typed refusal.
  `ToolCallStarted` is emitted when the first non-empty name arrives, always without arguments;
  `ToolCallReady` only ever comes out of `finish_turn`.
- **Event mapping.** `TextDelta` for text chunks; `ReasoningChunk` and `ThoughtSignatureChunk` are
  dropped from the transcript (R25 — hidden reasoning is not portable text; its cost is the
  counter); `ToolCallChunk` fragments are concatenated per `call_id`, with the last non-empty id
  retained for providers that send the id only on the first fragment; `End` emits
  `UsageUpdated` → `ToolCallReady`s → `RunEnded`. Usage counters are `Option` (a missing counter is
  `None`, never `0`), `reasoning_tokens` distinct, and the provider's own usage object is preserved
  opaquely in `Usage::details`. `provider_details` on `RunEnded` keeps `provider` + `response_id`,
  not a flattened shape.
- **Cancellation is a neutral outcome.** The pump `select!`s the cancellation token against the next
  event; a cancelled turn ends `RunEnded { stop_reason: Cancelled }`, and a run cancelled before the
  turn starts never opens a connection. `StopReason::Cancelled` is a new neutral variant; the run
  loop maps it to `RunCancelled` rather than a finished answer. A mid-stream provider failure is
  terminal in-band (the contract allows `Err` only before the first event) as
  `RunEnded { Other("provider_error"), details { code, detail } }`; the loop turns that marker into
  `RunFailed`, so a failure never looks like a short answer (R20). A stream that ends without its
  terminal event fails the same way.
- **Per-request model selection and the no-tools seam (D10/R31).** `ModelRequest::selection:
  Option<ModelSelection>` — a typed `{ provider, model }`, `None` = the boot default. The adapter
  resolves the model per request (`model_for`) and sends no tool definitions for an empty catalogue;
  an expert-shaped request (empty catalogue, cheap model) streams text and terminates with zero
  `ToolCall*` events. `components/provider_map.rs` is the boot-wired routing behind the one injected
  `Provider` contract: no selection → the boot default, a selection → the provider registered under
  that name; an unregistered provider fails closed (`capability_missing`) instead of silently
  running on the parent's model. No global model, no second locator (R8).
- **Audit (R6/R26).** `SessionEntryKind::ProviderSelected(ModelSelection)` is appended at the start
  of every run from the provider's own identity, so the provider/model axis is recorded, never
  inferred. `RunRequest` keeps its shape: a run's default lives in config, only an expert-shaped
  `ModelRequest` overrides it.
- **Wiring and selection.** `boot.rs` gained `bootstrap_with_config_path` (used by `main` for a
  daemon start, so `--config`/the XDG file can select the real adapter; every other command and
  `bootstrap()` stay configuration-free) and `build_provider`: the `genai` adapter when the feature
  is compiled **and** the config selects it (`provider = "genai"` + `provider_model_id` + the key),
  otherwise the demo provider — unchanged default. A selected real adapter that fails to construct
  is an error, never a silent fall back to the demo provider (R20). `ProviderSelection` gained `Demo` (the new
  default) beside `Genai`. Boot config errors are mapped to the CLI's config class (exit 3) in
  `main`. `runtime.status`/`tools.list` keep their shape.
- **`Cargo.toml`.** `genai = { version = "0.7.6", optional, default-features = false, features =
  ["rustls-tls"] }` behind `provider-genai = ["dep:genai"]`: no system proxy (R18's posture), and a
  plain `cargo build --locked` keeps the current provider-free dependency set.

## Decisions & deviations

- **`serde_json`'s `preserve_order` is a graph-wide feature.** `genai` enables it unconditionally,
  so `--all-features` changes `serde_json::Value`'s layout and grew `ClientError`'s
  `Protocol(ProtocolError)` variant past clippy's `result_large_err` threshold — a pre-existing
  type, not a new one. It is now boxed (`Protocol(Box<ProtocolError>)`), which keeps
  `cargo clippy --all-targets --all-features -- -D warnings` green without suppressing the lint.
- **Boot reads the config once more.** The provider selection must be known before `RunLoop` is
  constructed, but `start::prepare` already owns the config load. `main` therefore passes the same
  `--config` path to `bootstrap_with_config_path`; both reads happen on the startup thread before
  confinement is applied, so neither is a post-`restrict_self` read.
- **One adapter serves a provider's every model.** The map is keyed by provider name, not by model
  identity: `exec_chat_stream` takes the model per call, so a per-request selection needs no second
  adapter. This is the shape the hand-off asked for without inventing a model registry.
- **A provider failure is not an `Err` after the first event.** The contract keeps `Err` for
  connection setup; everything later is in-band terminal. The explicit
  `PROVIDER_ERROR_STOP_REASON` marker plus the loop's `RunFailed` mapping keeps R20 without adding a
  sixth `ProviderEvent`.

## Verification

- `just check` green: fmt, clippy `-D warnings` (`--all-targets --all-features`), hygiene and
  **161** Rust tests on the default (demo) feature set.
- `cargo test --all-features` green: 130 lib tests (+1 `#[ignore]`d real-provider smoke), including the adapter's scripted-stream cases —
  fragments → exactly one `ToolCallReady` at the end signal and zero ready events from partials,
  duplicate id with a conflicting name fails closed, call id only on the first fragment, missing
  usage stays `None`, all counters plus opaque details, text/reasoning mapping, empty-catalogue
  expert request (no `tools` field, zero tool events), catalogue publication, per-request model,
  credential never serialised into a request/event/session entry, cancel before the turn and
  mid-stream → `Cancelled`, stream ending without its terminal event fails closed, and a
  `#[ignore]`d real-provider smoke test (R30).
- `cargo build --locked` and `cargo build --locked --features provider-genai` both clean;
  `just integration` green (TypeScript, 7 files / 34 tests).

## Hand-off to next story

S4f (approval CLI) is independent. S5 (reasoning-only experts, D10/R31) consumes exactly this seam:
`ModelRequest { tools: ToolCatalog::new(), selection: Some(ModelSelection::new("genai", "<cheap>")),
.. }` against the injected `Provider`; no adapter change is needed.
