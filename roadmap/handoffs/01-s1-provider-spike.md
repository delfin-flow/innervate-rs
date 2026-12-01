# S1 — provider spike

Reconstructed 2026-12-02 from `docs/decisions.md` (D6) and the spike report; not written at delivery
time.

## Delivered

- A verdict on the provider path: **ADOPT `genai`** (0.7.6 at spike time), shipped later as the
  feature-gated `provider-genai` adapter. `rig-core` is a fallback only if a provider gap forces it;
  `rig-agent` is rejected.
- The finding that shaped the crate's own code: `genai` exposes raw per-delta argument fragments
  with **no per-call completion signal** — the R22 hazard. The `Provider` contract therefore owns
  the accumulator: key by `call_id`, first non-empty name wins, concatenate argument fragments
  verbatim, parse JSON only at the completion boundary.
- D6 recorded in `docs/decisions.md`, including what the verdict forecloses.

## Decisions & deviations

- **The loop stays ours, the protocol does not.** Wrapping `rig-agent` would have made the public
  API a competitor's shape and left the authorise → approve → execute → transform → audit gap
  unfilled — the exact gap this crate exists to fill.
- **`genai`'s `capture_tool_calls` is a trap** and is not relied on: still fragment-based, still
  tied to its captured-content shape.
- The spike ran on `v4-pro`; report stem `2026-12-01-01-…` (private artifact, referenced by stem
  only).

## Known issues

- The `genai` adapter itself is not written — this story pinned the contract and the accumulator
  only; the adapter lands with the tools milestone.

## Hand-off to next story

S2 built the whole JigsawFlow shape including the accumulator contract, so the adapter has a seam
to plug into and nothing else in the loop needs to change for it.
