# S4f — Approval CLI (human-in-the-loop over the socket)

## Delivered

- **The request is the decision's subject, not the model's spelling.** `ApprovalRequest` now carries
  the **canonical** resource the loop authorised (R14/R15) and the tool's effect declaration (R11),
  both optional on the wire so an older emitter still produces a valid request. The run loop fills
  them at the approval gate; nothing else in the protocol changed (still one envelope, one token,
  one bounded wait).
- **Interactive answers** (`components/client.rs`): on `ApprovalRequired` the client renders a
  block on stderr — tool, canonical resource, effect class + flags, the policy's reason, and a
  bounded argument summary whose credential-named values are redacted (R21) — then reads **one line**
  from stdin: `y`/`yes` → `approved`, `a`/`always` → `approved_for_run`, `n`/`no` → `denied`. An
  unrecognised line re-prompts once and then denies; EOF denies; the remaining `approval_wait_ms`
  budget is printed and, when it runs out, the client sends **nothing** so the daemon's own expiry
  is the single deadline (R20).
- **Standing answers stay client-side** (D13): `a` records tool + canonical resource and later
  matching requests are answered `approved_for_run`. The daemon still asks for every gated call — it
  has no per-run grant to hand out, and a reconnecting client cannot inherit one.
- **Non-interactive is fail closed**: no TTY (`--json`, a pipe, `--non-interactive`, or stdin that
  is not a terminal) never prompts; the run is abandoned and the CLI exits **6** (`approval_required`).
  A human denial ends the run as `policy_denied` and exits **5**. `--auto-approve` is an explicit
  host opt-in (mutually exclusive with `--non-interactive`) that answers `auto_approved`.
- **Audit (R26 extension D13)**: the wire vocabulary is now `approved`, `approved_for_run`,
  `auto_approved`, `denied`; the loop appends
  `SessionEntryKind::ApprovalResolved { call_id, outcome }` after every gate, so the append-only log
  distinguishes a human decision, a standing answer, a host auto-approval and an expiry.
- **Parsing stays in its owning modules**: `ApprovalAnswer::parse` and the wire round-trip live in
  `domain/approval.rs`; the argument summariser, redaction, standing-answer matching and mode
  resolution live in `components/client.rs`. Both carry unit tests.
- **CLI surface**: `run --non-interactive` and `run --auto-approve` (clap help text), `--help` and
  `docs/reference.md` updated; `README.md` shows the opt-in. No new subcommand.

## Decisions & deviations

- **`ApprovalOutcome` gained two positive variants** (`ApprovedForRun`, `AutoApproved`) instead of a
  separate provenance field: the runtime, the bridge and the loop already carry one outcome value,
  and the audit wants exactly that value. `Expired` remains daemon-produced only — a client cannot
  send it.
- **One new session entry kind** (`ApprovalResolved`), justified in D13: R26 requires the policy
  decision to be recorded, and recording only the request would make an auto-approval
  indistinguishable from a human one.
- **Interactive gating keys on stdin being a terminal**, not stdout: the answer is read from stdin,
  and a pipe must never be drained as prompt text (the prompt itself goes to stderr).
- **`--auto-approve --non-interactive` is a usage error (exit 2)**, not a silent precedence — the
  two flags say opposite things about the same decision.

## Verification

- `just check` green: fmt, clippy `-D warnings`, hygiene, **175 Rust tests** (was 162): the new
  domain parser/outcome tests, the client's summary/redaction/mode/standing-answer tests, and two
  loop tests asserting the audit entry for `AutoApproved` and `Denied` (the latter also proves the
  gated call never executes).
- `just integration` green: TypeScript, 7 files / **43 tests** (was 34). `approval.test.ts` gained a
  `approval CLI` block: non-interactive exit 6 with no prompt, `--non-interactive` exit 6, `--json`
  exit 6 with only-valid NDJSON, `--auto-approve` exit 0 and the audited `auto_approved` line, the
  flag conflict (exit 2), a duplicate `approval.respond` (`accepted: true` then `false`, exactly one
  `tool_started`), and three interactive cases driven through a **real pty** (`util-linux script`,
  skipped with a one-line reason when `script` is absent): `y` finishes, `n` exits 5 with
  `policy_denied`, an invalid answer re-prompts once then denies.

## Known issues

- The interactive tests depend on util-linux `script`; on a host without it they skip rather than
  fake a terminal. A `node-pty` dependency was deliberately not added.
- A timed-out prompt leaves one blocking reader thread behind; the run ends immediately afterwards
  (the approval expired), so it cannot read a later prompt.
- NDJSON output through a closed pipe (`| head`) still panics in `println!` with exit 101 — a
  pre-existing client-wide property, not introduced here.

## Hand-off to next story

S4g (file sessions + replay) inherits an append-only log that now carries the full per-call policy
story (decision **and** resolution) and a wire vocabulary stable enough to replay verbatim. Nothing
in the approval path assumes the in-memory session, so persistence is a contract swap in `boot.rs`;
`replay <run_id>` should render `ApprovalResolved` entries so a replayed run still says who allowed
what.
