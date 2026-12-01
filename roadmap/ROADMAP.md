# Roadmap

## Current state

The process model is complete (S3): one binary is both runtime and client, the versioned control
socket and the daemon run with a single-instance guard, config/policy loading is live, and the gate
is green on both suites — `just check` and `just integration` (TypeScript, 6 files / 30 tests).
What ships today is the **demo** provider and a **demo** tool catalogue (`echo`, `secret`, `slow`,
`spawn`); the real provider adapter, the concrete tools, confinement and persistence are next.
No card is in progress.

S4 was too large for one focused run and is decomposed into S4a–S4g, one card per coherent
capability (each carries its own hand-off note). **S4a is next**; S4b/S4c build on the policy
extension S4a lands, and S4d builds on S4a+S4b. S4e, S4f and S4g are independent of the tools.

## Story cards

| Status | Story | Deliverables | Acceptance |
|---|---|---|---|
| ✅ | S1 — Provider spike | ADOPT/OWN verdict for the provider path | report stem `2026-12-01-01-…`; D6 updated |
| ✅ | S2 — Initialize the repo | JigsawFlow shape, contracts, boot, run loop + fake provider, hygiene guard | `just check` green; first commit is the whole shape (R7); log `01`–`02` |
| ✅ | S3 — CLI surface + socket + TS suite | `--start`/client split, versioned socket protocol, single-instance guard, `tests/integration` pnpm package | `just check` + `just integration` green; log `03` |
| ⬜ | S4a — `fs.*` tools + `Fs` facade + policy roots/limits | file tools behind dirfd access, canonicalise-then-authorise, byte/entry caps | R11–R15, R20; R30 fs fixtures |
| ⬜ | S4b — `process.run` + `git.read` + process supervisor | argv-only (no shell), executable allow-list, group kill on cancel, capped streams | R16, R23; grandchild reaping test |
| ⬜ | S4c — `http.get` + network facade | connect-time egress (pinned address, no proxies, no redirects), body cap | R18; R30 network fixtures |
| ⬜ | S4d — Landlock confinement | kernel ruleset at the resource boundary, honest ABI probe, fail closed | R15; docs + decision entry |
| ⬜ | S4e — `genai` provider adapter | `--features provider-genai`, contract-owned accumulator, usage/opaque details | D6, R10, R21, R22, R25 |
| ⬜ | S4f — Approval CLI | interactive allow/allow-for-run/deny, non-TTY fails closed, auditable auto-approve | R1, R20; TS approval cases |
| ⬜ | S4g — File sessions + replay | NDJSON append-only log, restart-visible `sessions`, `replay <run_id>` | R26; scrub + mode tests |

## Hand-offs

Project continuity logs live in `roadmap/handoffs/` (one per completed story). Model hand-off notes
are a separate, private artifact referenced by stem only.

| Log | Story |
|---|---|
| `01-s1-provider-spike.md` | S1 — provider spike verdict (ADOPT `genai`, contract owns the accumulator) |
| `02-s2-initialize-repo.md` | S2 — the JigsawFlow shape and the deferred scope boundary (D7) |
| `03-s3-cli-socket-ts-suite.md` | S3 — process model, wire protocol, approvals over the socket, TS suite |

The S4a–S4g model notes are queued in run order (stems):
`2026-12-01-01-flash-innervate-s4a-fs-tools-policy`,
`…-02-flash-innervate-s4b-process-git-tools`,
`…-03-flash-innervate-s4c-http-tool`,
`…-04-flash-innervate-s4d-landlock`,
`…-05-flash-innervate-s4e-genai-adapter`,
`…-06-flash-innervate-s4f-approval-cli`,
`…-07-flash-innervate-s4g-file-sessions`.
