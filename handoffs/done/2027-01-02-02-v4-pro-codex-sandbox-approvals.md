# Codex CLI lessons 2/2 — sandbox policy, approval policy, execution security

Status: done
Date: 2027-01-02
Model: v4-pro
Project: /development/innervate
Source session: flash (innervate, 2027-01-02)

## Task

Deep, read-only analysis of the Codex CLI clone at `/development3/codex` (Apache-2.0, cloned
2027-01-02), **second of two**: the sandbox, the approval policy system and the execution
security model. Do not modify the clone; do not copy code into this repo. Core/app-server is
handoff `01` — do not duplicate it; cross-reference.

Write one review file: `reviews/2027-01-02-codex-sandbox-approvals-review.md`, same shape as the
other reviews (Verdict · what aligns · lessons/gaps by severity with file/line evidence ·
disposition table · what was read / not read). Then commit it
(`docs(reviews): add Codex sandbox + approvals lessons review`).

Read the boundaries, not the whole tree. Start from:

- `codex-rs/sandboxing/src/`, `codex-rs/linux-sandbox/src/` (`bwrap.rs`, `seccomp.rs`,
  `mounts.rs`, `tcp_namespace.rs`, `managed_tcp*.rs`, `proxy_*`, `linux_run_main.rs`),
  `codex-rs/bwrap/`, `codex-rs/process-hardening/`, `codex-rs/execpolicy/src/` (`parser.rs`,
  `rules`/`execpolicy-rules`, `amend.rs`, `sandbox_migration.rs`, `execpolicycheck.rs`),
  `codex-rs/windows-sandbox-rs` / `windows-sandbox-service` (skim only — D35 is Linux/Unix),
  `codex-rs/policy` if present.
- Approval/sandbox policy types and flow: in `codex-rs/protocol/src/`, `codex-rs/app-server-protocol/src/`
  and `codex-rs/core/src/` where sandbox and approval policy are resolved and enforced around tool
  execution; `codex-rs/config.md` (sandbox/approval sections); `SECURITY.md`; `codex-rs/docs/`.
- Server-initiated approval requests (how the app-server asks, suspends, and resumes) — only the
  boundary; the protocol itself is handoff 01.

Answer these, each with file/line evidence and a disposition:

1. **Two-layer split.** Sandbox policy (what a process can technically access: filesystem, network,
   device) vs approval policy (when permission is required). What are the actual modes/policies
   and their names? How is the effective policy resolved (config → profile → policy → enforcement)?
   How does this compare with innervate's single per-run `PolicySnapshot` (D8) + `Policy::authorize`
   + `ApprovalSource`? Is innervate conflating two things that Codex separates, or is the split
   already present in innervate's `PolicySnapshot` (allowed roots / effect / approval)?
2. **Linux sandbox mechanics.** bwrap argv/mount construction, seccomp filter, network
   disablement (tcp namespace / managed TCP / proxy destination controls), writable-path
   allowances, process hardening, env scrubbing, fd handling. Compare with innervate's Landlock
   ruleset (D12: applied once at daemon start, filesystem+exec only, network explicitly not
   covered — the container owns egress), the `cap-std` Fs facade, the `Process` supervisor
   (argv-only, allow-list, rlimits, group kill), and `http.get` connect-time egress. What is a real
   lesson vs a different-but-valid choice (Codex uses bwrap+seccomp; innervate uses Landlock +
   container as the boundary)?
3. **Approval policy / attended vs unattended.** The full approval mode set (verify names: e.g.
   `untrusted`, `on-failure`/`on-request`, `never`, `auto-edit`?) and what each does; the
   unattended/headless answer; how a decision is cached or turned into a rule; the rule language
   in `execpolicy` (prefix/parsed argv rules, amendments, `amend.rs`). How does this map to
   innervate's D13 (interactive CLI approvals, standing answers, non-TTY fail closed), D41 (durable
   host-request/answer envelope, default-deny, expiry, reason) and S24 (elicitation kind)? Does
   Codex suggest a policy vocabulary or approval-mode tiers innervate should add now (to S18b's
   envelope) or on a later card?
4. **Execution flow.** How a tool/command is classified, gated, approved, executed and recorded:
   canonicalisation, rule lookup, approval request, sandbox wrapping, output handling, failure
   semantics. Where does it differ from innervate's sequence
   (`validate → authorise → approve → execute → transform → audit`)?
5. **Network controls.** What Codex does for egress in the sandbox (disabled by default, proxy,
   destination allow-lists, managed TCP) and how that compares with innervate's D37 position
   (the container owns the network boundary; `http.get` is connect-time pinned) — is anything in
   Codex worth adopting inside `http.get`'s facade or the container recipe?
6. **Security posture and threat-model language.** `SECURITY.md`, documented threat model,
   what is considered in/out of scope, known limitations. Feed a short set of statements innervate
   could use later in its threat-model page (docs gate) — record them, do not write the page.
7. **Disposition table** for every lesson/item: `S18b`, `S19`–`S24` (name which, and whether the
   card wording changes), `new later card`, `no change`, `out of scope`. Reference innervate files
   (`docs/reference.md`, `docs/decisions.md`, `roadmap/ROADMAP.md`, D42 portability lane) when
   claiming a gap — verify against the repo.
8. **Verdict** — what innervate should actually learn for its sandbox/policy/approval model and
   cards; what was not read and why.

Constraints: analysis only — write and commit the review file; do not edit code, decisions,
roadmap or plan. No source-code dumps; name identifiers and describe behaviour in prose. State
verified vs inferred.

## Why this model

v4-pro: security-architecture comparison carrying real design weight — sandbox layers, approval
modes, rule policy, network controls — against innervate's D8/D12/D13/D37/D41 and the portability
lane. Judgment call, not mechanical extraction.

## Context gathered

- `reviews/2027-01-01-oh-my-pi-lessons-review.md` (host-request envelope H1; review method) and
  `reviews/2027-01-01-embedding-api-settled-surfaces-review.md` (§2 elicitation/approval envelope;
  S18b minimum).
- `reviews/2026-12-31-container-isolated-operational-environment-review.md` (network boundary is a
  deployment contract; Landlock daemon-wide).
- `roadmap/ROADMAP.md` — S18b, S19–S24, portability lane D42 (C3: per-target confinement backends).
- `docs/decisions.md` — D8, D11, D12, D13, D37, D41; `docs/reference.md` — policy/approval
  protocol, confinement, Fs/Process/Network facades.
- `/development3/codex` — the clone (read-only). Apache-2.0; `codex-rs/`.

## Handoff to v4-pro

Execute the task above with cwd `/development/innervate`. Read-only on `/development3/codex`. The
only file you create is `reviews/2027-01-02-codex-sandbox-approvals-review.md`. Commit the review,
then complete this note per `/development/llm_profiles/instructions/handoff/INSTRUCTION.md`
(`Status: done`, `## Result` naming the review path and commit, `git mv` to `handoffs/done/`,
commit).

## Result

Wrote `reviews/2027-01-02-codex-sandbox-approvals-review.md` (committed `0bdd9dd`
`docs(reviews): add Codex sandbox + approvals lessons review`), a read-only comparison of Codex's
sandbox/approval/execution-security model against innervate's D8/D9/D11/D12/D13/D37/D41 and the
S18b–S24 + D42 portability cards. Verdict: Codex splits three authorities (sandbox policy
`PermissionProfile`, approval policy `AskForApproval`, command rules `execpolicy`) where innervate
has two (`Policy::authorize` + `ApprovalSource`); the missing authority is the command-shaped rule.
Findings — 1 high, 5 medium, 2 low. Dispositions: one new later card (durable host-owned allow/deny
rule store, honouring D13 no-daemon-grant + D41 one-audit-path), one later-card note on the
portability lane C3 (protected metadata subpaths read-only under a writable root), a `PR_SET_NO_NEW_PRIVS`
note, and threat-model-page statements recorded. S18b/S19/S20/S22/S24 unchanged; S18b gets a
review-context note that a `durable_rule` outcome can be additive. Hygiene guard green.

Usage: 5521571 tokens total; $0.533939
