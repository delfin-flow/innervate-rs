# Roadmap

## Current state

The process model is complete (S3): one binary is both runtime and client, the versioned control
socket and the daemon run with a single-instance guard, config/policy loading is live, and the gate
is green on both suites — `just check` and `just integration` (TypeScript, 6 files / 30 tests).
What ships today is the **demo** provider and a **demo** tool catalogue (`echo`, `secret`, `slow`,
`spawn`); the real provider adapter, the concrete tools, confinement and persistence are next.
No card is in progress.

## Story cards

| Status | Story | Deliverables | Acceptance |
|---|---|---|---|
| ✅ | S1 — Provider spike | ADOPT/OWN verdict for the provider path | report stem `2026-12-01-01-…`; D6 updated |
| ✅ | S2 — Initialize the repo | JigsawFlow shape, contracts, boot, run loop + fake provider, hygiene guard | `just check` green; first commit is the whole shape (R7); log `01`–`02` |
| ✅ | S3 — CLI surface + socket + TS suite | `--start`/client split, versioned socket protocol, single-instance guard, `tests/integration` pnpm package | `just check` + `just integration` green; log `03` |
| ⬜ | S4 — Tools, facades, confinement | `fs.*`/`process.run`/`git.read`/`http.get`, process/network facades, Landlock, `genai` adapter, approval CLI, file sessions | R12–R18, R19, R26 |

## Hand-offs

Project continuity logs live in `roadmap/handoffs/` (one per completed story). Model hand-off notes
are a separate, private artifact referenced by stem only.

| Log | Story |
|---|---|
| `01-s1-provider-spike.md` | S1 — provider spike verdict (ADOPT `genai`, contract owns the accumulator) |
| `02-s2-initialize-repo.md` | S2 — the JigsawFlow shape and the deferred scope boundary (D7) |
| `03-s3-cli-socket-ts-suite.md` | S3 — process model, wire protocol, approvals over the socket, TS suite |
