# Roadmap

## Current state

The repo exists in the JigsawFlow shape (first commit): domain types, contracts, boot, and the
run-loop state machine tested against a scripted fake provider. No CLI surface, no socket, no
TypeScript suite yet. Next: the CLI surface + single binary + socket protocol + TS suite.

## Story cards

| Status | Story | Deliverables | Acceptance |
|---|---|---|---|
| ✅ | Provider spike | ADOPT/OWN verdict for the provider path | report stem `2026-12-01-01-…`; D6 updated |
| ✅ | Initialize the repo | JigsawFlow shape, contracts, boot, run loop + fake provider, hygiene guard | `just check` green; first commit is the whole shape (R7) |
| ⬜ | CLI surface + socket + TS suite | `--start`/client split, versioned socket protocol, single-instance guard, `tests/integration` pnpm package | `just check` + `just integration` green |
| ⬜ | Tools, facades, confinement | `fs.*`/`process.run`/`git.read`/`http.get`, process/network facades, Landlock, `genai` adapter, approval CLI, file sessions | R12–R18, R19, R26 |

## Hand-offs

Project continuity logs live in `roadmap/handoffs/` (one per completed story). Model hand-off notes
are a separate, private artifact referenced by stem only.
