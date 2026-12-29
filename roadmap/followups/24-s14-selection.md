# S14 — Per-run model, provider and effort selection (D29)

## Delivered

- **`Effort` domain enum** (`off|minimal|low|medium|high|xhigh|max`), serde snake_case, `Display`,
  case-insensitive `FromStr`; mapped in the `genai` adapter to `ReasoningEffort` (`off` → `Zero`).
- **Config** `provider_effort` (top-level, strict schema; an invalid word is a config error exit 3).
- **Crate contract:** `ModelSelection.effort` (optional, skipped when absent; `with_effort`);
  `RunRequest` gains `model`/`provider`/`effort`. The loop resolves the effective selection once per
  run, records it in `ProviderSelected`, and uses it for pricing/usage validation (replacing the
  boot-model-only assumption); `ModelRequest.selection` is `Some` only when an override is present.
  `ProviderMap::resolve` returns the default when the selection names its own identity.
- **CLI/daemon:** global `--config` (honoured by `start` and `-p`); `--model`/`--provider`/`--effort`
  on `-p` (and the bare-prompt form) and on `run`; `--provider` requires `--model` (exit 2); unknown
  effort → exit 2 naming the words; unknown provider → `capability_missing`; daemon `runs.start`
  optional `model`/`provider`/`effort` params with the boot-default effort; replay shows the
  effort when set.
- **Tests (red-first `796fa6b` → `6fecb49`).** `selection.test.ts` (9 cases), `provider/selection.test.ts`
  (override pricing uses the effective model), owning-module unit tests.
- **Validation.** `just check`, `cargo build --locked`, `cargo test --no-default-features`,
  `just integration` green.

## Decisions & deviations

- D29 implemented as recorded; no new decision.

## Known issues

- None.

## Follow-up for next story

S15 — long conversations (session transcript, D30).
