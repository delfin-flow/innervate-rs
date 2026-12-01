# S4c — `http.get` with egress enforced at connect time

## Delivered

- **`contracts/network.rs` (R18).** One verb over one resource domain: `Network::get(url, timeout,
  max_bytes, cancel) -> Result<HttpResponse, Error>`, with `HttpResponse { status, headers, body,
  truncated }`. The contract is deliberately thin — no request headers, methods, bodies or redirect
  vocabulary — because the model may set none of them. `CANONICAL_RESPONSE_HEADERS`
  (`cache-control`, `content-length`, `content-type`, `etag`, `last-modified`) is the canonical form
  the model is allowed to see (R14/R15): no `set-cookie`, no auth challenge, no server banner.
- **`facades/network.rs` (R18) — the only outbound socket.** A `GET` runs
  parse → scheme allow-list → **resolve ourselves** → filter the **union** of answers → **pin one
  approved `SocketAddr`** → transport. The classifier (`address_is_public`) refuses loopback,
  private (10/8, 172.16/12, 192.168/16), link-local (169.254/16, including
  `169.254.169.254`), CGNAT (100.64/10), unique-local `fc00::/7`, link-local `fe80::/10`,
  deprecated site-local `fec0::/10`, multicast, unspecified, broadcast, `0.0.0.0/8` and the
  IPv4-mapped/compat forms of any of those. The connection is built with
  `reqwest::redirect::Policy::none()`, `.no_proxy()` (no environment proxy), the approved address
  pinned through `ClientBuilder::resolve`, a total deadline and the R23 cancellation token in one
  `tokio::select!`, the body **streamed** and cut at the cap (setting `truncated`), and headers
  filtered to the allow-list with values bounded to 512 chars. A 3xx is
  `tool_failed { kind: "redirect_refused" }` and is never followed. The resolver is a trait
  (`Resolver`) so a test can answer for a name without touching `/etc/hosts`; the shipped
  implementation is `tokio::net::lookup_host`.
- **Policy data (R13/R18).** `PolicySnapshot` gains `allowed_hosts` (`None` = no host rule;
  `Some(list)` = exact, case-insensitive, no wildcards; an empty list admits nothing),
  `allow_plaintext_http` (default **false**: https only), `max_response_bytes` (default 64 KiB) and
  `network_timeout_ms` (default 15 s). They ride `ResourceLimits` into the tool together with
  `network_allowed`, so the gates are host-owned data and never the tool's guess; `allows_host`,
  `response_cap` and `network_timeout` are the per-run view. This note appended them here because
  note 01 (S4a) already owned the general policy extension and had landed; `network_allowed` itself
  was already present.
- **`domain::policy::url_host` / `url_has_userinfo` (pure).** The pre-flight read of the URL's
  authority for the host allow-list — lowercase, no userinfo, port or IPv6 brackets — and the
  userinfo refusal that keeps a credential out of a request log (R21). Pure, so it is unit-tested
  without a network.
- **`components/tools/http.rs` (R12).** `http.get`: strict `{ url: string }` schema, refuses
  `!network_allowed` (`policy_denied { kind: "network_denied" }`), a host outside `allowed_hosts`
  (`host_not_allowed`), cleartext `http://` without `allow_plaintext_http`
  (`scheme_not_allowed`), and an unreadable/userinfo URL (`tool_invalid_input`) — a policy denial is
  never `capability_missing` (R5/R20). `resource_field()` is `None`: a URL is not a filesystem
  resource, so nothing is canonicalised on disk before the call. Effect: read-only class with
  `external_network: true`, `credential_bearing: false`, `idempotent: false` (a retry is not
  assumed safe, R18/R23). The description states what is refused so the model does not retry
  blindly.
- **Wiring (`boot.rs`).** One `RealNetwork` (`https` only, public addresses only) behind
  `Arc<dyn Network>`, registered; `http.get` is appended to the published catalogue (additive, so
  the note-03 black-box assertions still hold).
- **Verification.** `just check` green (fmt, clippy `-D warnings`, hygiene, 141 Rust tests) and
  `just integration` green (TypeScript, 7 files / 34 tests). New coverage: the classifier over every
  range (plus the boundary addresses that must stay allowed), facade tests (loopback answer refused
  though the URL looks public, mixed answer refused as a whole, cleartext/userinfo/foreign schemes,
  literal loopback, cancellation), tool tests (canonical result, the three policy denials before the
  transport, malformed input, the effect declaration), and the R30 network fixture family in
  `tests/security.rs`: **loopback denied**, **private-IP redirect refused and never dialled**
  (connection counter), **DNS rebinding** (public-looking name answered with loopback), **mixed DNS
  answer**, **IPv6 local ranges** (`::1`, `fe80::`, `fc00::`, `fd12::`), **metadata endpoint**
  (`169.254.169.254`), **oversized body cut at the cap and flagged**, and the host/cleartext policy
  denials. No real-network test exists, so none is gated or ignored.

## Decisions & deviations

- **The facade re-checks the scheme, but the snapshot is the authority.** The hand-off put the
  scheme allow-list in the facade; a facade built at boot cannot see a per-run snapshot. So the
  facade's default is https-only (`RealNetwork::permit_plaintext` is an explicit host choice) and
  the tool refuses `http://` unless the snapshot says `allow_plaintext_http` — two independent
  gates, each failing closed, instead of one gate that reads the wrong authority.
- **A test-only egress seam, clearly named.** The redirect and body-cap fixtures need a reachable
  listener, and connect-time egress makes a local listener unreachable by definition.
  `admit_local_peers_for_tests()` is `#[doc(hidden)]`, opt-in by name, used by the fixtures and by
  nothing in `boot`; the shipped default stays "public addresses only". A `Resolver` trait is the
  other seam (a fake host without `/etc/hosts`).
- **The union decides, not the best answer.** A DNS reply with one public and one private address
  is refused outright: picking the public one would be exactly the race R18 describes.
- **Body cap is truncation, not failure.** The hand-off allowed either; `truncated: true` tells the
  model the cap was hit without turning a useful partial read into an error, and it matches the
  process supervisor's `*_truncated` shape. The read is streamed, so the cap is applied while
  reading rather than after buffering.
- **`reqwest` 0.13 (no default features: `rustls`, `stream`).** The smallest cached client that can
  disable redirects, pin a resolved address and stream a body; no `system-proxy`, cookie or HTTP/2
  feature. `reqwest::redirect::Policy::none()` plus `no_proxy()` make the R18 "no redirects, no
  ambient proxy" rules structural.

## Known issues

- Only `GET`; no request headers, bodies, methods, cookies or content-type negotiation.
- No proxy support at all (by design): a host that needs one must add an explicitly configured,
  policy-owned proxy in a later decision.
- TLS trust comes from `rustls-platform-verifier` (the OS trust store); there is no per-run
  certificate pinning or custom CA.
- The response body is decoded UTF-8 lossy; a binary payload is capped but not preserved.
- `allowed_hosts` matches exactly — a host that wants a subdomain tree must list each name (or a
  later decision introduces explicit wildcards, deliberately absent here).
- No Landlock confinement yet; R18's connect-time egress control is not a sandbox (R15).

## Hand-off to next story

S4d (Landlock confinement) builds on all three tool families: the perimeters now exist as
`Fs`/`Process`/`Network` facades constructed only in `boot.rs`, so a kernel ruleset can be applied
at the same boundary and fail closed when the ABI probe is short. S4e (`genai` adapter) is
independent of it.
