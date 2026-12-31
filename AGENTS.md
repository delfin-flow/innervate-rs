# AGENTS.md

Purpose: `innervate-rs` is a Rust library + single binary that attaches an LLM to a host's own
capability registry with a provider-neutral run loop. Success = the JigsawFlow shape, the R22 state
machine, and the fail-closed guarantees stay intact.

## Navigation

| Need | Read |
|---|---|
| Understand the design | `docs/proposal.md` (authoritative) |
| Understand a decision | `docs/decisions.md` |
| Read an architecture review / analysis record | `reviews/` (index: `reviews/README.md`) |
| Find a topic | `docs/index.md` |
| Market position, needs, go-to-market | `docs/market/INDEX.md` |
| Current status / next work | `roadmap/ROADMAP.md` |
| Run the checks | `just --list` |

## Rules (project invariants)

- **R7** — the JigsawFlow shape is load-bearing: contracts stay pure, every external dependency is
  behind a facade, `boot.rs` is the only constructor/registrar, no component imports another
  component's concrete type.
- **R22** — the run loop is the explicit state machine; it never dispatches from a partial call.
  `ToolCallReady` is the only dispatch point.
- **R27** — unit tests in the owning module; the conformance suite drives the loop through contracts.
- **Fail closed (R20)** — a denial/refusal/timeout never falls back to raw output or an implicit yes.
- **D17/R32 — containment at the module boundary.** Orchestration has no panic points (gated);
  presence is never checked (a null object is registered for every contract type first, so `get`
  never answers "absent"); a failing singleton is logged and retired to its null object, never
  retried or rebuilt in the same process.
- **Hygiene guard** — `tests/hygiene.rs` fails on any private path, private guideline file name, or
  client/sibling-project name in a tracked file. Keep the repo clean of those.

## Workflow

Read the current story card → the proposal section it cites → smallest coherent change → `just check`.

## Validation

`just check` (fmt + clippy `-D warnings` + hygiene + tests); `just lint`, `just test`, `just hygiene`
individually. `cargo build --locked` must stay clean.

## Context

The project follows the JigsawFlow guideline and the Rust development guideline (workspace topics).
Design decisions live in `docs/`; status in `roadmap/`. Do not duplicate the workspace conventions
here.
