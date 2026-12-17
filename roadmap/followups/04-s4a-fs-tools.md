# S4a — `fs.*` tools, the `Fs` facade, and policy roots/limits

## Delivered

- **Policy data model (R13).** `PolicySnapshot` gains `allowed_roots` (absolute roots a resource may
  live in; `None` = no resource rule), `max_read_bytes`, `max_write_bytes`, `max_list_entries` and
  `follow_symlinks` (default `false`). Every field is `#[serde(default)]`, so an existing policy
  profile keeps its meaning. `ResourceLimits` is the narrow, per-run view handed to a tool at
  execution.
- **The resource rule is a pure domain function** (`domain/policy.rs`): `normalise`, `root_contains`
  (component-wise, so `/srv/rooted` is not inside `/srv/root`) and
  `PolicyDecision::authorize_call(snapshot, call, effect, resource)` — allowed tools, then
  read-only mode, then the roots rule, then approval. `PolicyDecision::from_snapshot` stays as the
  tool-only seam. Denials are decided before approval.
- **Canonicalise, then authorise (R14/R15).** The loop's pipeline is now
  `validate → canonicalise → authorise → (approve) → execute → transform → append`. A call with a
  `path` argument is resolved by `Fs::canonicalize` (join against the run's base directory, lexical
  normalisation, refuse a relative path that climbs above the base, refuse symlink components unless
  the host opted in) and the **canonical** resource is what the policy sees. A canonicalisation
  failure is a typed refusal (`policy_denied` with `path_escape` / `symlink_refused`) emitted as
  `RunFailed` — it never falls through to execution (R20). The tool is then handed the canonical
  path; it never re-resolves the model's spelling (the TOCTOU window R15 warns about).
- **`contracts/fs.rs`** carries the caps and the resolution: `canonicalize`, and `read` / `write` /
  `list` take the snapshot's `Option<u64>` limit. `contracts/tool.rs` passes `&ResourceLimits` into
  `execute`, so a tool's limits come from the host-owned snapshot rather than the tool's own guess.
- **`facades/fs.rs` (R15).** `RealFs` opens the parent directory with `cap_std::fs::Dir` and opens
  the last component *relative to that dirfd*; `cap-std` refuses `..`, absolute and escaping symlink
  resolution relative to the opened directory. Reads use `Read::take(cap + 1)` (never the whole file
  first) and fail with `read_cap_exceeded`; writes fail with `write_cap_exceeded` before touching
  the file; listings fail with `list_cap_exceeded`. `fs.write_tmp` writes into a run-scoped temp
  directory the facade owns.
- **`components/tools/fs.rs` (R12).** `fs.list`, `fs.stat`, `fs.read`, `fs.write`, `fs.write_tmp` —
  one verb + one resource domain each, "when to use / when not to use" descriptions, strict schemas
  (`additionalProperties: false`; a missing or unknown field is `tool_invalid_input`).
- **Wiring (`boot.rs`).** One `RealFs` behind `Arc<dyn Fs>`, registered; the published catalogue is
  the demo tools **plus** the `fs.*` family, so the note-03 black-box assertions still hold.
- **Verification.** `just check` (fmt, clippy `-D warnings`, hygiene, 86 Rust tests) and
  `just integration` (7 files / 34 tests) green. `tests/security.rs` is the R30 fixture family:
  read outside the roots, `..` traversal, symlink escape (refused by default, then caught by the
  roots rule when following), write outside the roots, read-only mode, read cap, list cap, and the
  snapshot's immutability for the run. `tests/integration/src/fs.test.ts` re-runs the daemon path
  with a per-test fixture root and a TOML policy profile, so the profile → snapshot → loop wiring is
  proven end to end, not only in-process. Unit tests live with their owners (R27): the policy rule, the
  facade's canonicalisation/caps, and the tool schemas.

## Decisions & deviations

- **The `Policy` contract now takes the effect and the canonical resource** (`authorize(call,
  effect, resource, snapshot)`), and `Tool::execute` takes `&ResourceLimits`. Both changes are how
  the host-owned snapshot reaches the decision and the cap without a tool inventing its own
  authority; the alternative (per-boot facade limits) would have been a second, silently diverging
  authority.
- **The run's base directory is `RunRequest::cwd`** (`Option<String>`; `None` lets the facade use the
  process working directory). A relative resource path may not climb above it; an **absolute** path
  is decided by `allowed_roots` alone, so `allowed_roots = None` keeps the documented permissive
  default.
- **`max_list_entries` defaults to 1000** (`domain::policy::DEFAULT_LIST_CAP`): an unbounded
  directory listing is never published to the model.
- **`read_only` is now enforced** in the decision (`Deny` for a write/destructive effect). It was
  loaded but unused before; with the first mutating tools shipped it had to mean something.
- **The `..` rule is scoped to relative paths.** Absolute paths are the host's stated domain and are
  left to `allowed_roots`; refusing them lexically would make a root outside the working directory
  unreachable.

## Known issues

- File-system calls are synchronous inside the async loop; a very slow disk blocks the runtime
  thread. Acceptable for the current narrow surface; a blocking-pool wrapper is a later refinement.
- The facade is not a sandbox: it closes the string-check and TOCTOU hazards at the object boundary,
  but OS-level confinement (Landlock) is S4d and in-process policy still does not replace it (R15).
- No `process.run`, `git.read`, `http.get` or network facade yet; the demo provider is still the
  only provider.

## Hand-off to next story

S4b builds on this: the same canonicalise-then-authorise stage, the same snapshot-carried limits and
the same directory-relative discipline apply to `process.run` and `git.read`, with the process
supervisor adding argv-only execution and process-group termination on cancel (R16).
