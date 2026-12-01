# S2 — initialize the repo

Reconstructed 2026-12-02 from the first commit `079f5b8` and `docs/decisions.md` (D7); not written
at delivery time.

## Delivered

- The JigsawFlow construction shape in one commit (R7 — `boot.rs` is the only constructor and
  registrar, `registry.rs` holds the typed singleton registry, contracts stay pure): `domain/`
  types, `contracts/` traits, `facades/`, `components/run_loop.rs` state machine, `commands/` seam.
- The run loop as an explicit state machine (R22) driven through the `Provider` contract against a
  scripted fake provider — the loop never dispatches from a partial call.
- The fragment accumulator contract (D6's outcome of S1) with unit tests in the owning modules.
- `tests/hygiene.rs` — the mechanical surface guard (no private paths, guideline file names or
  client/sibling-project names in a tracked file).
- The document set: `docs/proposal.md` (authoritative), `docs/decisions.md` (D1–D7),
  `docs/index.md`, `roadmap/ROADMAP.md`, `README.md`, `AGENTS.md`, `justfile`, `rust-toolchain.toml`.

## Decisions & deviations

- **The shape landed whole, deliberately oversized for a first commit.** D7 states the scope
  boundary: the shape is hard to change later, and the loop's correctness depends on the domain
  types, not on loop code — so the types were pinned first.
- **D2 — no Cargo workspace:** one crate, one binary; the library is the real API.
- **D1 — single instance:** the daemon contract is pinned now even though the socket arrives later.

## Known issues

- Everything D7 defers was absent by design: the CLI surface, the socket, the TypeScript suite, the
  config loader, the approval CLI, the `genai` adapter, concrete tools and their facades, Landlock
  confinement, file-backed sessions and the MCP adapter.

## Hand-off to next story

S3 delivered the process model: the deferred CLI surface, the socket and the config loader — while
keeping the loop untouched, which is what the shape made possible.
