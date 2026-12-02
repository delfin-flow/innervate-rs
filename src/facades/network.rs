//! The network facade (R18): the only place the crate opens an outbound connection.
//!
//! **Egress is decided at connect time, not on the URL string.** URL validation alone cannot see a
//! redirect to `127.0.0.1`, a DNS answer that rebinds to a private range, an IPv6 link-local
//! target, `169.254.169.254` or a proxy inherited from the environment. So a `GET` runs in this
//! order:
//!
//! 1. **Parse narrowly** — absolute `http(s)` URL, no userinfo, explicit host.
//! 2. **Scheme allow-list** — `https` only; `http` only when the host explicitly permits cleartext.
//! 3. **Resolve ourselves** — the run's resolver returns every `SocketAddr` for the host.
//! 4. **Filter the union** — if *any* answer is loopback, private, link-local, CGNAT, unique-local,
//!    multicast, unspecified or an IPv4-mapped form of one of those, the whole fetch is refused
//!    (a partial answer is a rebinding attempt, not a lucky one).
//! 5. **Pin one approved address** — the client is told to resolve the host to exactly the address
//!    that was checked, so the socket reaches the object the policy approved and not whatever a
//!    second DNS lookup says. That closes the rebinding window and makes redirects irrelevant
//!    because they are never followed.
//! 6. **Transport with no ambient authority** — no proxies (`no_proxy` drops both configured and
//!    environment proxies), no redirects (`Policy::none()`), a total deadline and the R23
//!    cancellation token, a streamed body cut at the byte cap, and response headers filtered to a
//!    canonical allow-list (R14/R15).
//!
//! The facade is not a sandbox: R18 asks for connect-time egress control, and the OS confinement
//! (S4d) remains the perimeter.

use std::future::Future;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use futures_util::StreamExt;
use serde_json::json;
use tokio_util::sync::CancellationToken;

use crate::contracts::network::{HttpResponse, Network, CANONICAL_RESPONSE_HEADERS};
use crate::domain::error::{Error, ErrorCode};

/// The longest header value published to the model, in characters. A peer controls its headers;
/// the canonical form must not become an unbounded channel (R14).
const MAX_HEADER_VALUE_CHARS: usize = 512;

/// How a host name becomes the addresses the facade filters (R18). The seam exists so a test can
/// answer for a name without touching the host's `/etc/hosts`, and so a host can substitute a
/// resolver of its own; the shipped implementation is the system resolver.
pub trait Resolver: Send + Sync {
    fn resolve<'a>(
        &'a self,
        host: &'a str,
        port: u16,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<SocketAddr>, Error>> + Send + 'a>>;
}

/// The system resolver (`getaddrinfo` through tokio): the shipped default.
pub struct SystemResolver;

impl Resolver for SystemResolver {
    fn resolve<'a>(
        &'a self,
        host: &'a str,
        port: u16,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<SocketAddr>, Error>> + Send + 'a>> {
        Box::pin(async move {
            let addresses: Vec<SocketAddr> = tokio::net::lookup_host((host, port))
                .await
                .map_err(|e| {
                    Error::with_detail(
                        ErrorCode::ToolFailed,
                        json!({ "kind": "dns", "op": "resolve", "host": host, "error": e.to_string() }),
                    )
                })?
                .collect();
            Ok(addresses)
        })
    }
}

/// The real network facade. `https` only by default; cleartext and local peers are both explicit,
/// host-owned opt-ins (R18/R20).
pub struct RealNetwork {
    allow_plaintext: bool,
    admit_local_peers: bool,
    resolver: Arc<dyn Resolver>,
}

impl RealNetwork {
    /// The shipped default: https only, public addresses only, the system resolver.
    pub fn new() -> Self {
        Self {
            allow_plaintext: false,
            admit_local_peers: false,
            resolver: Arc::new(SystemResolver),
        }
    }

    /// Permit cleartext `http://` as well. A host that wants this must also set
    /// `allow_plaintext_http` in the run's snapshot, which is the gate the tool checks (R13/R18):
    /// two independent opt-ins, never one.
    pub fn permit_plaintext(mut self) -> Self {
        self.allow_plaintext = true;
        self
    }

    /// Admit loopback/private peers as well as public ones. **Test seam only** (the R30 fixtures
    /// drive a local listener through the real connect-time path); `boot` never calls it, so the
    /// shipped default stays "public addresses only".
    #[doc(hidden)]
    pub fn admit_local_peers_for_tests(mut self) -> Self {
        self.admit_local_peers = true;
        self
    }

    /// Build with an explicit resolver (and cleartext setting) — the host-level seam.
    pub fn with_resolver(allow_plaintext: bool, resolver: Arc<dyn Resolver>) -> Self {
        Self {
            allow_plaintext,
            admit_local_peers: false,
            resolver,
        }
    }
}

impl Default for RealNetwork {
    fn default() -> Self {
        Self::new()
    }
}

/// One validated request: the URL, its host, and the single address egress approved.
struct Target {
    url: reqwest::Url,
    host: String,
    pinned: SocketAddr,
}

impl Network for RealNetwork {
    fn get<'a>(
        &'a self,
        url: &'a str,
        timeout: Duration,
        max_bytes: u64,
        cancel: CancellationToken,
    ) -> Pin<Box<dyn Future<Output = Result<HttpResponse, Error>> + Send + 'a>> {
        Box::pin(async move {
            // The whole fetch — resolve, filter, connect, stream — is bounded by one deadline and
            // interruptible by one token (R23). A cancellation is `cancelled`, never a tool failure.
            let transfer = async {
                let target = self.prepare(url).await?;
                self.fetch(&target, max_bytes).await
            };
            tokio::select! {
                biased;
                _ = cancel.cancelled() => Err(Error::new(ErrorCode::Cancelled)),
                outcome = tokio::time::timeout(timeout, transfer) => match outcome {
                    Ok(result) => result,
                    Err(_elapsed) => Err(Error::with_detail(
                        ErrorCode::ToolFailed,
                        json!({
                            "kind": "network_timeout",
                            "timeout_ms": timeout.as_millis() as u64,
                        }),
                    )),
                },
            }
        })
    }
}

impl RealNetwork {
    /// Steps 1–5 of the module docs: parse, check the scheme, resolve, filter the union, pin.
    async fn prepare(&self, url: &str) -> Result<Target, Error> {
        let parsed = reqwest::Url::parse(url).map_err(|_| invalid_url("url_unparseable"))?;
        if !parsed.username().is_empty() || parsed.password().is_some() {
            // Credentials in a URL are how a model smuggles a credential into a request log (R21).
            return Err(invalid_url("url_userinfo_not_allowed"));
        }
        match parsed.scheme() {
            "https" => {}
            "http" if self.allow_plaintext => {}
            other => {
                return Err(Error::with_detail(
                    ErrorCode::PolicyDenied,
                    json!({ "kind": "scheme_not_allowed", "scheme": other }),
                ))
            }
        }

        let host = parsed
            .host_str()
            .ok_or_else(|| invalid_url("url_has_no_host"))?
            .trim_start_matches('[')
            .trim_end_matches(']')
            .to_ascii_lowercase();
        let port = parsed
            .port_or_known_default()
            .ok_or_else(|| invalid_url("url_has_no_port"))?;

        let addresses = match host.parse::<IpAddr>() {
            Ok(literal) => vec![SocketAddr::new(literal, port)],
            Err(_) => self.resolver.resolve(&host, port).await?,
        };
        // An empty resolution is an expected non-nice path (no answer for the name), never an
        // assumption that index 0 exists.
        let pinned = addresses.first().copied().ok_or_else(|| {
            Error::with_detail(
                ErrorCode::ToolFailed,
                json!({ "kind": "dns_no_addresses", "host": host }),
            )
        })?;

        // The union decides: one bad answer refuses the whole name (rebinding is not a lottery).
        for address in &addresses {
            if !address_is_public(address.ip()) && !self.admit_local_peers {
                return Err(Error::with_detail(
                    ErrorCode::PolicyDenied,
                    json!({
                        "kind": "egress_denied",
                        "reason": "non_public_address",
                        "host": host,
                        "address": address.ip().to_string(),
                    }),
                ));
            }
        }

        Ok(Target {
            url: parsed,
            host,
            pinned,
        })
    }

    /// Step 6: the transport itself. No proxy, no redirect, capped body, canonical headers.
    async fn fetch(&self, target: &Target, max_bytes: u64) -> Result<HttpResponse, Error> {
        let client = reqwest::Client::builder()
            // R18 names proxies explicitly: ambient `HTTP_PROXY`/`ALL_PROXY` are never consulted.
            .no_proxy()
            // A redirect would move the connection to an address that was never checked.
            .redirect(reqwest::redirect::Policy::none())
            // Pin the checked address for this host: the socket reaches what the policy approved.
            .resolve(&target.host, target.pinned)
            .build()
            .map_err(|e| transport_error("client_build", e.to_string()))?;

        let response = client
            .get(target.url.clone())
            .send()
            .await
            .map_err(|e| transport_error("request", e.to_string()))?;
        let status = response.status().as_u16();
        if (300..400).contains(&status) {
            return Err(Error::with_detail(
                ErrorCode::ToolFailed,
                json!({ "kind": "redirect_refused", "status": status }),
            ));
        }

        let headers = canonical_headers(response.headers());
        let (body, truncated) = read_capped(response, max_bytes).await?;
        Ok(HttpResponse {
            status,
            headers,
            body: String::from_utf8_lossy(&body).into_owned(),
            truncated,
        })
    }
}

/// The R18 address classifier: whether a resolved address is a **public unicast** one. Everything
/// special is refused — loopback, private, link-local (including the cloud metadata address),
/// CGNAT, unique-local, deprecated site-local, multicast, unspecified, broadcast and the IPv4
/// mappings/compat forms of those. Pure, so every range is unit-testable without a network.
pub fn address_is_public(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(v4) => ipv4_is_public(v4),
        IpAddr::V6(v6) => match v6.to_ipv4() {
            // `::ffff:a.b.c.d` and `::a.b.c.d` carry an IPv4 address; classify the address that
            // will actually be dialled, not the wrapper.
            Some(v4) => ipv4_is_public(v4),
            None => ipv6_is_public(v6),
        },
    }
}

fn ipv4_is_public(address: Ipv4Addr) -> bool {
    !matches!(
        address.octets(),
        // unspecified / "this network"
        [0, ..]
            // private
            | [10, ..]
            // CGNAT
            | [100, 64..=127, ..]
            // loopback
            | [127, ..]
            // link-local, including 169.254.169.254
            | [169, 254, ..]
            // private
            | [172, 16..=31, ..]
            // private
            | [192, 168, ..]
            // multicast
            | [224..=239, ..]
            // limited broadcast
            | [255, 255, 255, 255]
    )
}

fn ipv6_is_public(address: Ipv6Addr) -> bool {
    let segments = address.segments();
    !(address.is_unspecified()
        || address.is_loopback()
        // unique-local fc00::/7
        || segments[0] & 0xfe00 == 0xfc00
        // link-local fe80::/10
        || segments[0] & 0xffc0 == 0xfe80
        // deprecated site-local fec0::/10
        || segments[0] & 0xffc0 == 0xfec0
        // multicast ff00::/8
        || segments[0] & 0xff00 == 0xff00)
}

/// Filter the peer's headers to the canonical allow-list (first value per name, bounded length,
/// fixed order) so the model sees a stable form and never a cookie or an echoed credential.
fn canonical_headers(headers: &reqwest::header::HeaderMap) -> Vec<(String, String)> {
    CANONICAL_RESPONSE_HEADERS
        .iter()
        .filter_map(|name| {
            let value = headers.get(*name)?;
            let value = value
                .to_str()
                .unwrap_or_default()
                .chars()
                .take(MAX_HEADER_VALUE_CHARS)
                .collect::<String>();
            Some(((*name).to_string(), value))
        })
        .collect()
}

/// Stream the body and stop at `max_bytes`, reporting whether anything was cut. The body is never
/// buffered unbounded: the cap is applied while reading, like the `fs.*` read cap (R18/R23).
async fn read_capped(
    response: reqwest::Response,
    max_bytes: u64,
) -> Result<(Vec<u8>, bool), Error> {
    let mut body = Vec::new();
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| transport_error("body", e.to_string()))?;
        let remaining = max_bytes.saturating_sub(body.len() as u64);
        if chunk.len() as u64 > remaining {
            body.extend_from_slice(&chunk[..remaining as usize]);
            return Ok((body, true));
        }
        body.extend_from_slice(&chunk);
    }
    Ok((body, false))
}

fn invalid_url(reason: &str) -> Error {
    Error::with_detail(
        ErrorCode::ToolInvalidInput,
        json!({ "reason": reason, "field": "url" }),
    )
}

fn transport_error(op: &str, error: String) -> Error {
    Error::with_detail(
        ErrorCode::ToolFailed,
        json!({ "kind": "network", "op": op, "error": error }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn addresses(list: &[&str]) -> Vec<SocketAddr> {
        list.iter()
            .map(|addr| {
                let ip: IpAddr = addr.parse().expect("test address");
                SocketAddr::new(ip, 443)
            })
            .collect()
    }

    struct StaticResolver {
        answers: Vec<SocketAddr>,
    }

    impl Resolver for StaticResolver {
        fn resolve<'a>(
            &'a self,
            _host: &'a str,
            _port: u16,
        ) -> Pin<Box<dyn Future<Output = Result<Vec<SocketAddr>, Error>> + Send + 'a>> {
            let answers = self.answers.clone();
            Box::pin(async move { Ok(answers) })
        }
    }

    fn network(answers: &[&str], allow_plaintext: bool, admit_local: bool) -> RealNetwork {
        RealNetwork {
            allow_plaintext,
            admit_local_peers: admit_local,
            resolver: Arc::new(StaticResolver {
                answers: addresses(answers),
            }),
        }
    }

    fn blocking<F: Future>(future: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime")
            .block_on(future)
    }

    #[test]
    fn the_classifier_denies_every_special_range() {
        for denied in [
            "0.0.0.0",
            "0.1.2.3",
            "10.1.2.3",
            "100.64.0.1",
            "100.127.255.255",
            "127.0.0.1",
            "127.9.9.9",
            "169.254.1.1",
            "169.254.169.254",
            "172.16.0.1",
            "172.31.255.255",
            "192.168.1.1",
            "224.0.0.1",
            "239.255.255.255",
            "255.255.255.255",
            "::",
            "::1",
            "fc00::1",
            "fd12:3456::1",
            "fe80::1",
            "fec0::1",
            "ff02::1",
            "::ffff:127.0.0.1",
            "::ffff:169.254.169.254",
        ] {
            let ip: IpAddr = denied.parse().expect("address");
            assert!(!address_is_public(ip), "{denied} must be refused");
        }
        for allowed in [
            "1.1.1.1",
            "8.8.8.8",
            "93.184.216.34",
            "100.63.255.255",
            "100.128.0.1",
            "172.15.255.255",
            "172.32.0.0",
            "2606:4700:4700::1111",
            "::ffff:8.8.8.8",
        ] {
            let ip: IpAddr = allowed.parse().expect("address");
            assert!(address_is_public(ip), "{allowed} must be allowed");
        }
    }

    #[test]
    fn a_host_resolving_to_loopback_is_refused_at_connect_time() {
        // The URL looks public; only the resolved address reveals the target (R18).
        let network = network(&["127.0.0.1"], false, false);
        let err = blocking(network.get(
            "https://public-looking.example/x",
            Duration::from_secs(5),
            1024,
            CancellationToken::new(),
        ))
        .unwrap_err();
        assert_eq!(err.code(), ErrorCode::PolicyDenied);
        assert_eq!(err.detail().unwrap()["kind"], "egress_denied");
        assert_eq!(err.detail().unwrap()["address"], "127.0.0.1");
    }

    #[test]
    fn one_bad_answer_refuses_the_whole_name() {
        let network = network(&["93.184.216.34", "10.0.0.7"], false, false);
        let err = blocking(network.get(
            "https://rebind.example/x",
            Duration::from_secs(5),
            1024,
            CancellationToken::new(),
        ))
        .unwrap_err();
        assert_eq!(err.code(), ErrorCode::PolicyDenied);
        assert_eq!(err.detail().unwrap()["address"], "10.0.0.7");
    }

    #[test]
    fn cleartext_and_userinfo_and_foreign_schemes_are_refused() {
        let https = network(&["93.184.216.34"], false, false);
        let cancel = || CancellationToken::new();

        let cleartext = blocking(https.get(
            "http://example.com/x",
            Duration::from_secs(5),
            1024,
            cancel(),
        ))
        .unwrap_err();
        assert_eq!(cleartext.code(), ErrorCode::PolicyDenied);
        assert_eq!(cleartext.detail().unwrap()["kind"], "scheme_not_allowed");

        for url in [
            "ftp://example.com/x",
            "file:///etc/passwd",
            "https://user:pw@example.com/x",
            "not a url",
        ] {
            let err = blocking(https.get(url, Duration::from_secs(5), 1024, cancel())).unwrap_err();
            assert!(
                matches!(
                    err.code(),
                    ErrorCode::PolicyDenied | ErrorCode::ToolInvalidInput
                ),
                "{url} -> {err:?}"
            );
        }

        // A literal loopback URL never reaches the resolver at all.
        let literal = blocking(https.get(
            "https://127.0.0.1:8443/x",
            Duration::from_secs(5),
            1024,
            cancel(),
        ))
        .unwrap_err();
        assert_eq!(literal.code(), ErrorCode::PolicyDenied);
        assert_eq!(literal.detail().unwrap()["address"], "127.0.0.1");
    }

    #[test]
    fn a_cancelled_transfer_is_cancelled_not_a_tool_failure() {
        let network = network(&["127.0.0.1"], false, false);
        let cancel = CancellationToken::new();
        cancel.cancel();
        let err = blocking(network.get(
            "https://example.com/x",
            Duration::from_secs(5),
            1024,
            cancel,
        ))
        .unwrap_err();
        assert_eq!(err.code(), ErrorCode::Cancelled);
    }
}
