# S9 — Host-side spend limits (token and price budgets)

## Delivered

- **D24 contract.** `[limits] max_total_tokens` (input + output + reasoning per run) and
  `[limits] max_cost_micros` (integer micro-units per run), with the host-owned price table
  `[pricing."<provider>"."<model>"]` (`input`, `output`, `cache_read`, `cache_write`; omitted = 0).
- **Pure pricing arithmetic** (`domain/pricing.rs`): `PricingTable` lookup and
  `cost_micros = Σ ceil(tokens_class × rate_class / 1_000_000)` using u128 intermediates, integer
  only, with determinism/ceiling/zero-rate unit tests.
- **Config + startup validation** (`domain/config.rs`, `facades/config.rs`): new limit fields and
  `[pricing]` parsed from TOML; `AppConfig::validate_pricing` refuses a missing entry for the boot
  model or any `[[expert]]` model when `max_cost_micros` is set (exit 3, diagnostic names the
  unpriced model). Called by the config loader, boot and `prepare_with_config`.
- **Run loop enforcement** (`components/run_loop.rs`): per-turn usage is checked for required
  counters (`input_tokens`/`output_tokens`, plus cache counters when priced non-zero) and priced
  against the boot model (or an expert's `$meta` provider/model); caps are checked at the turn
  boundary before the next request, token cap first. The final-answer turn finishes normally even
  when its own usage crosses a cap. A spent cap appends `SessionEntryKind::SpendLimit` and fails
  with `budget_exceeded` detail `{ cap, limit, used, usage }`; missing/incomplete usage fails closed
  as `ErrorCode::BudgetUnenforceable` (`budget_unenforceable`, exit 9, detail
  `{ reason: "usage_unreported", cap, limit }`). A runtime missing price also fails closed as
  `pricing_missing`.
- **Error/session surface:** new error code and session entry; replay summarises `spend_limit`;
  session-file round-trip covers it. R5 and the reference docs updated.
- **Zombie `Budget` fields removed:** `max_bytes_in`, `max_bytes_out`, `max_subprocess_cpu_ms`,
  `max_subprocess_memory_bytes`.
- **Tests:** pricing unit tests; scripted-server scenarios 20–29 exercising the token cap (with
  reasoning), cumulative tokens, cost cap, inside-cap completion, cache-read pricing, missing and
  incomplete usage, priced-cache missing counter, both-caps ordering, and unpriced boot/expert
  startup refusals.
- **Validation.** `just check` green (fmt, clippy `-D warnings`, hygiene, 275 Rust tests) and
  `just integration` green (22 files / 112 tests).

## Decisions & deviations

- D24 was implemented as recorded; no new decision.
- Enforcement happens both immediately after a non-final turn's usage is accounted (before tools or
  the next request) and again at the next turn boundary, so delegated expert spend from tool
  execution is caught before the next provider request too. The final-answer turn is exempt from
  the cap check per D24 point 3 but still requires complete usage.
- Cost is accumulated per usage report (per model, so expert calls price at their own rates). For a
  single provider turn this is the D24 ceiling formula over that report's classes.

## Known issues

- None.

## Follow-up for next story

No S10 card is queued in the roadmap; the next planning step is to pick the next card from the
remaining product/operations gaps.
