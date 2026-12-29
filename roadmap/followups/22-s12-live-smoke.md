# S12 — Live provider smoke (OpenRouter free tier)

## Delivered

- **Opt-in `just live`** (never part of `just check`, `just integration` or CI — R30): skips with
  `live smoke skipped: INNERVATE_PROVIDER_KEY not set` and exit 0 when the key is unset; otherwise
  builds the genai binary and runs `vitest.live.config.ts`.
- **Live suite** `tests/integration/src/live/provider-smoke.test.ts`: three sandboxed one-shot
  (`--json -p`) cases against a real OpenRouter `:free` model (`INNERVATE_LIVE_MODEL` overrides the
  default) — happy path with provider-reported usage, `max_total_tokens = 1` on a real tool turn,
  and `max_cost_micros = 1` checked against the recomputed D24 ceiling formula. A prompt-forced
  tool call is required; a missing tool call fails naming the model instead of passing silently.
  `vitest.config.ts` excludes `src/live/**`; `just integration` stays hermetic.
- **Finding:** genai 0.7.6's actual namespace is `open_router::` (`openrouter::` is accepted as an
  alias); the handoff's config and docs use the real namespace.
- **Validation:** `just live` without a key skipped (exit 0); no `INNERVATE_PROVIDER_KEY` was
  available on the host, so the live endpoint run was skipped, not executed.

## Decisions & deviations

- None; the S12 handoff as written.

## Known issues

- The live endpoint run has not yet been executed on a host with a key — run `just live` with the
  OpenRouter key to complete the live evidence.

## Follow-up for next story

None queued; optional later: a DeepSeek live variant.
