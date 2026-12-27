# S8 — Provider operational constraints (rate limits, quotas, retry-after)

## Delivered

- **D23 contract.** A provider limit is its own recoverable state, never `internal`: new
  `ErrorCode::ProviderLimited` (`provider_limited`) and exit **10** (`Exit::ProviderLimited`).
  R1/R5 updated in `docs/proposal.md` and the surface documented in `docs/reference.md`.
- **Classification in the `genai` adapter.** HTTP 429 maps to reason `rate_limited`; HTTP 402 is
  classified from the body's reason (`metadata.reason`, `error.code`, `error.type`, `reason`):
  `in_flight_budget_exhausted` and pacing terms are recoverable, `insufficient_credits` (and other
  quota refusals) are unrecoverable. Every other status stays `internal`. The required wait honours
  `retry-after-ms` then `Retry-After` (delta-seconds), falling back to 1000 ms; the provider's raw
  status/body stays opaque under `detail.provider`.
- **Lazy-HTTP fix.** `genai` opens the HTTP request on the first stream poll, so a pre-stream 429/402
  arrived as `WebStream { error: HttpError }`. `GenaiProvider::stream` now pulls the first genai
  event after opening the stream (cancellable), classifying a failure as the contract's `Err` path
  before any neutral event is emitted; `classify_provider_error` unwraps the `WebStream` nested
  error. Mid-stream closes remain `internal`.
- **Loop policy (`domain/provider_limit.rs`, `components/run_loop.rs`).**
  `[limits] provider_retry_budget_ms` (default 0, cumulative per run) is wired through
  `Limits`/`ConfigOverrides`/`RawLimits`. A recoverable limit whose required wait fits the remaining
  budget emits `RunEventKind::ProviderLimited { reason, wait_ms }`, appends
  `SessionEntryKind::ProviderLimited { reason, wait_ms }`, waits cancellably (and within the run
  deadline), then retries the **same turn** (`turns` not incremented). A non-recoverable limit or a
  wait that does not fit terminates as `run_failed` `provider_limited` with terminal detail
  (`reason`, `required_wait_ms`, `waited_ms`, `retry_budget_ms`, opaque `provider`), without
  sleeping or retrying. Cancel during the wait ends as `run_cancelled` (exit 8).
- **Client / replay.** Human rendering prints the pause reason and wait; `replay` summarises the
  `provider_limited` session entry; session-file round-trip fixtures include the new kind.
- **Tests.** `domain::provider_limit` classification/header/round-trip unit tests; S8's scripted
  server scenarios 13–19 (429 recovery, 402 in-flight recovery, unrecoverable 402, budget refused,
  shared budget exhaustion, cancel during wait, 500 stays `internal`) and the updated scenario 10a.
- **Validation.** `just check` green (fmt, clippy `-D warnings`, hygiene, 270 Rust tests) and
  `just integration` green (21 files / 101 tests).

## Decisions & deviations

- D23 was already recorded as the test contract; this implements it as written. No new decision.
- The eager first-poll in the adapter is an implementation necessity of `genai`'s lazy request, not
  a contract change: the `Provider` contract already promises pre-event failures as `Err`.
- `required_wait_ms` is also included on unrecoverable terminal detail (the fallback 1000 when no
  header was present); the test contract only requires `reason` for that case, and the field keeps
  the terminal detail shape uniform.

## Known issues

- None.

## Follow-up for next story

S9 — host-side spend limits (token and price budgets): the retry-budget path is now a separate axis
from spend; S9 adds `max_total_tokens` / `max_cost_micros` at the turn boundary and resolves the
zombie `Budget` fields.
