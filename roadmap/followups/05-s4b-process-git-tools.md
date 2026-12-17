# S4b — `process.run` + `git.read` behind the process supervisor

## Delivered

- **`contracts/process.rs` (R16/R23).** A `Process` contract with one method: run a
  `ProcessRequest` (owned `argv`, canonical `cwd`, a scrubbed `env` map, optional `stdin`, a
  deadline and a per-stream cap) and return `ProcessOutput` (`exit_code`, `stdout`/`stderr`, the two
  truncation flags, `timed_out`). The contract is transport-neutral: `cancel` is a
  `CancellationToken` threaded from the loop, so R23's "one token through the supervisor" is a
  contract fact rather than a convention.
- **`facades/process.rs` (R16/R23) — the supervisor.** `RealProcess` spawns `argv` directly with
  `process_group(0)`, `env_clear()` + the caller's map, null stdin unless bytes were supplied, piped
  stdout/stderr read by capped incremental readers (the excess is drained, so a chatty child never
  blocks on a full pipe), and a `tokio::select!` over exit / cancel / deadline. On cancel or
  deadline it SIGTERMs the **group**, SIGKILLs it after a short grace and reaps it; a `GroupGuard`
  does the same when the supervising future is dropped (the loop's own `tool_deadline_ms` path), so
  no path leaves an orphan group. A cancel is `cancelled`; a deadline is `timed_out: true`, which
  the tools map to `tool_failed { kind: "process_timeout" }` (R20 — never an empty success).
  `killpg` comes from `nix` (safe wrapper): `libc::killpg` is an `unsafe` call and the crate denies
  `unsafe_code`.
- **Policy data (R13/R16/R23).** `PolicySnapshot` gains `allowed_executables` (`None` = **none**, the
  fail-closed default for an escape hatch), `max_output_bytes` (default 64 KiB per stream) and
  `process_timeout_ms` (default 30 s). They travel to the tool in `ResourceLimits`, which also gains
  `allows_executable`, `output_cap` and `process_timeout` — the same per-run view `fs.*` already
  uses, so a facade-level allow-list never becomes a second authority.
- **A tool declares its resource (R12/R14).** `Tool::resource_field` (default `Some("path")`) tells
  the loop which argument names the resource domain; `process.run` declares `cwd`, `git.read` keeps
  `path`. The loop canonicalises and authorises that argument before execution and hands the tool
  the canonical value — no tool re-resolves the model's spelling.
- **`components/tools/process.rs` (R12).** `process.run`: strict `{ argv: string[], cwd: string }`
  schema; refuses an empty argv, a shell as `argv[0]` (`sh`/`bash`/`zsh`/`dash`, plus `ksh`, `ash`,
  `csh`, `tcsh`, `fish`) even when allow-listed, an executable outside the run's allow-list
  (`policy_denied`), a relative `cwd` (`tool_invalid_input`), and any NUL in argv. `argv` is passed
  literally — no shell, no expansion. Effect: destructive (an allow-listed executable can do
  whatever the host allowed it to do). A non-zero exit is a completed run (`exit_code`, `success`).
- **`components/tools/git.rs` (R12).** `git.read`: closed verb set `status` / `log` (bounded
  `-n`, default 20, max 100) / `show <rev>:<file>`; the argv is built by the tool
  (`git --no-pager -C <canonical root> <verb>`) and runs through the same supervisor with a scrubbed
  env plus `GIT_PAGER=cat`, `GIT_TERMINAL_PROMPT=0`, `GIT_OPTIONAL_LOCKS=0`. Foreign fields for a
  verb, an unknown verb, a revision containing `:` or a leading `-`, and a non-relative file are all
  refused. `git` must be in the run's allow-list. Effect: read-only.
- **Wiring (`boot.rs`).** One `RealProcess` behind `Arc<dyn Process>`, registered; the published
  catalogue is the demo tools **plus** `fs.*` **plus** `process.run`/`git.read` (additive, so the
  note-03 black-box assertions still hold).
- **Verification.** `just check` green (fmt, clippy `-D warnings`, hygiene, 120 Rust tests) and
  `just integration` green (TypeScript, 7 files / 34 tests). New coverage: facade unit tests
  (literal argv, scrubbed env, caps + draining, non-zero exit, stdin, spawn failure, deadline,
  **grandchild reaped on cancel**, **group killed when the call is dropped**), tool unit tests
  (allow-list, shell refusal, invalid arguments, timeout, cancel, cap, git verbs/refusals), and
  `tests/process_tools.rs` — the loop-level R16 fixture family, including a run cancelled while a
  fixture script's grandchild is alive, asserting `run_cancelled` and that the grandchild pid is
  gone.

## Decisions & deviations

- **`process.run` requires `cwd`.** The hand-off sketched it optional; a process with no authorised
  working directory would inherit the daemon's, which is exactly the uncontrolled `cwd` R16 forbids.
  Making it required also lets the loop canonicalise and authorise it like any other resource.
- **`timed_out` on the output, `tool_failed` at the tool boundary.** The supervisor reports a
  deadline as `timed_out: true` (the fact) and both tools map it, through one shared
  `reject_timeout`, to `tool_failed { kind: "process_timeout" }` (the fail-closed outcome). A cancel
  never reaches a `ProcessOutput` at all: it is a typed `cancelled` error.
- **Group termination, not `Child::kill`.** `kill_on_drop` only reaches the direct child, so the
  guard and the cancel path signal the group (`killpg`) — a dropped child does not kill descendants
  (R16). `nix` is the new dependency for exactly that syscall (D9).
- **Shells are refused by basename even when absolute** (`/bin/sh`), so allow-listing a path cannot
  smuggle a shell in. The ban applies to `argv[0]` only: the host's allow-list decides what an
  allow-listed wrapper may do with its own arguments.
- **The executable allow-list defaults to none.** Every other snapshot field defaults permissive;
  this one does not, because process execution is the escape hatch (R16/R20). An absent list in an
  existing policy profile therefore denies `process.run`/`git.read` rather than silently allowing
  them.

## Known issues

- Output is decoded as UTF-8 (lossy) when published; a binary stream is capped but not preserved.
- The supervisor does not meter child CPU/memory (R25's optional counters); only wall time, exit
  status and bytes are observed.
- A lingering descendant that inherited a pipe is torn down at the drain bound (250 ms) rather than
  reported; its already-read output is kept and marked truncated.
- `git.read` inherits `git`'s own parsing of `status`/`log`/`show`; the tool validates the shape of
  its arguments, and the verb set keeps it read-only, but it is not a general git sandbox.
- No `http.get` and no Landlock confinement yet; in-process policy still does not replace OS
  isolation (R15).

## Hand-off to next story

S4c (`http.get` + network facade) follows the same seams: a contract with neutral data types
(`contracts/net.rs`), an OS facade that owns the socket, snapshot-carried caps/egress rules, and a
contribution to the declared-resource pipeline. R18's connect-time egress rule is the next
"authorise the object, not the string" case.
