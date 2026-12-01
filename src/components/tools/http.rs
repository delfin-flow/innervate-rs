//! `http.get` (R12/R18): one `GET` over one URL, through the [`Network`] contract.
//!
//! The tool is the *policy* layer of egress: it refuses a run whose snapshot does not allow the
//! network at all, a host outside the run's host allow-list, cleartext `http://` unless the
//! snapshot permits it, and a URL it cannot read unambiguously — each with the typed error the
//! five-state model needs (`policy_denied` for a policy refusal, `tool_invalid_input` for a
//! malformed call, never `capability_missing`, R5/R20). The *transport* layer of egress lives in
//! the facade, which decides again on the resolved address at connect time (R18).

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use serde_json::{json, Map, Value};
use tokio_util::sync::CancellationToken;

use crate::contracts::network::Network;
use crate::contracts::tool::Tool;
use crate::domain::effect::{Effect, EffectClass};
use crate::domain::error::{Error, ErrorCode};
use crate::domain::policy::{url_has_userinfo, url_host, ResourceLimits};
use crate::domain::tool::{ToolArguments, ToolCatalog, ToolId};

/// Build the `http.get` tool over one network facade.
pub fn http_tools(network: Arc<dyn Network>) -> Vec<Arc<dyn Tool>> {
    vec![Arc::new(HttpGetTool { network })]
}

/// Build a catalogue from the network family alone (tests and embedders without the demo set).
pub fn http_catalog(network: Arc<dyn Network>) -> ToolCatalog {
    http_tools(network)
        .into_iter()
        .fold(ToolCatalog::new(), |catalog, tool| catalog.with(tool))
}

fn invalid_input(reason: &str, field: Option<&str>) -> Error {
    Error::with_detail(
        ErrorCode::ToolInvalidInput,
        json!({ "reason": reason, "field": field }),
    )
}

fn policy_denied(kind: &str, detail: Value) -> Error {
    let mut object = Map::new();
    object.insert("kind".to_string(), json!(kind));
    if let Value::Object(extra) = detail {
        for (key, value) in extra {
            object.insert(key, value);
        }
    }
    Error::with_detail(ErrorCode::PolicyDenied, Value::Object(object))
}

/// Accept an object with exactly the declared fields: every required field present, no unknown
/// field allowed (R12: a narrow, statically-checkable surface).
fn strict_object<'a>(
    args: &'a ToolArguments,
    required: &[&str],
) -> Result<&'a Map<String, Value>, Error> {
    let value = args.as_value();
    let Some(object) = value.as_object() else {
        return Err(invalid_input("arguments_must_be_an_object", None));
    };
    for key in required {
        if !object.contains_key(*key) {
            return Err(invalid_input("missing_field", Some(key)));
        }
    }
    for key in object.keys() {
        if !required.contains(&key.as_str()) {
            return Err(invalid_input("unknown_field", Some(key)));
        }
    }
    Ok(object)
}

fn string_field(object: &Map<String, Value>, key: &str) -> Result<String, Error> {
    object
        .get(key)
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .ok_or_else(|| invalid_input("field_must_be_a_string", Some(key)))
}

/// `http.get`: fetch one URL and return a canonical, capped view of the response.
pub struct HttpGetTool {
    network: Arc<dyn Network>,
}

impl Tool for HttpGetTool {
    fn id(&self) -> &ToolId {
        static ID: std::sync::OnceLock<ToolId> = std::sync::OnceLock::new();
        ID.get_or_init(|| ToolId::new("http.get"))
    }
    fn name(&self) -> &str {
        "http.get"
    }
    fn description(&self) -> &str {
        "Fetch one https URL and return its status, a small set of canonical headers and a capped \
         text body (with a `truncated` flag when the cap was hit). Use it to read public \
         documentation or an API you were given a URL for; do not use it to reach loopback, \
         private, link-local or cloud-metadata addresses, to follow redirects (an answer is \
         returned as-is and a 3xx is refused — ask for the final URL instead), for hosts outside \
         this run's allow-list, or for cleartext `http://` unless the host permitted it. Proxies \
         are never used."
    }
    fn effect(&self) -> Effect {
        Effect {
            class: EffectClass::ReadOnly,
            external_network: true,
            // A URL never carries credentials from the model (userinfo is refused), but the peer
            // is outside our control, so a retry is not assumed safe (R18/R23).
            credential_bearing: false,
            idempotent: false,
        }
    }
    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "url": {
                    "type": "string",
                    "description": "the absolute https URL to fetch",
                },
            },
            "required": ["url"],
            "additionalProperties": false,
        })
    }
    /// A URL is not a filesystem resource: nothing is canonicalised on disk before the call
    /// (R12/R14). The egress decision is the facade's, made at connect time.
    fn resource_field(&self) -> Option<&'static str> {
        None
    }
    fn execute<'a>(
        &'a self,
        args: &'a ToolArguments,
        limits: &'a ResourceLimits,
        cancel: CancellationToken,
    ) -> Pin<Box<dyn Future<Output = Result<Value, Error>> + Send + 'a>> {
        Box::pin(async move {
            if !limits.network_allowed {
                return Err(policy_denied("network_denied", json!({})));
            }
            let object = strict_object(args, &["url"])?;
            let url = string_field(object, "url")?;

            // Pre-flight (not the decision): the host allow-list and the cleartext rule are
            // host-owned policy the facade cannot see, so they are checked here (R13/R18).
            let host = url_host(&url).ok_or_else(|| invalid_input("invalid_url", Some("url")))?;
            if url_has_userinfo(&url) {
                return Err(invalid_input("url_userinfo_not_allowed", Some("url")));
            }
            if !limits.allows_host(&host) {
                return Err(policy_denied("host_not_allowed", json!({ "host": host })));
            }
            if url.starts_with("http://") && !limits.allow_plaintext_http {
                return Err(policy_denied(
                    "scheme_not_allowed",
                    json!({ "scheme": "http" }),
                ));
            }

            let response = self
                .network
                .get(
                    &url,
                    limits.network_timeout(),
                    limits.response_cap(),
                    cancel,
                )
                .await?;

            Ok(json!({
                "url": url,
                "status": response.status,
                "headers": response
                    .headers
                    .iter()
                    .map(|(name, value)| json!({ "name": name, "value": value }))
                    .collect::<Vec<_>>(),
                "body": response.body,
                "truncated": response.truncated,
            }))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contracts::network::HttpResponse;
    use std::sync::Mutex;
    use std::time::Duration;

    /// A stub network that records the URL and returns a fixed canonical response.
    struct StubNetwork {
        response: HttpResponse,
        seen: Mutex<Vec<String>>,
    }

    impl StubNetwork {
        fn new(response: HttpResponse) -> Arc<Self> {
            Arc::new(Self {
                response,
                seen: Mutex::new(Vec::new()),
            })
        }
    }

    impl Network for StubNetwork {
        fn get<'a>(
            &'a self,
            url: &'a str,
            _timeout: Duration,
            _max_bytes: u64,
            _cancel: CancellationToken,
        ) -> Pin<Box<dyn Future<Output = Result<HttpResponse, Error>> + Send + 'a>> {
            Box::pin(async move {
                self.seen.lock().unwrap().push(url.to_string());
                Ok(self.response.clone())
            })
        }
    }

    fn blocking<F: Future>(future: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime")
            .block_on(future)
    }

    fn run(tool: &dyn Tool, args: Value, limits: &ResourceLimits) -> Result<Value, Error> {
        let arguments = ToolArguments::from_json(args);
        blocking(async move {
            tool.execute(&arguments, limits, CancellationToken::new())
                .await
        })
    }

    fn response() -> HttpResponse {
        HttpResponse {
            status: 200,
            headers: vec![("content-type".to_string(), "text/plain".to_string())],
            body: "hello".to_string(),
            truncated: false,
        }
    }

    fn allowed_limits() -> ResourceLimits {
        ResourceLimits {
            network_allowed: true,
            ..ResourceLimits::default()
        }
    }

    #[test]
    fn a_allowed_fetch_returns_the_canonical_form() {
        let network = StubNetwork::new(response());
        let tool = HttpGetTool {
            network: network.clone(),
        };
        let output = run(
            &tool,
            json!({ "url": "https://example.com/a" }),
            &allowed_limits(),
        )
        .unwrap();
        assert_eq!(output["status"], 200);
        assert_eq!(output["body"], "hello");
        assert_eq!(output["truncated"], false);
        assert_eq!(output["headers"][0]["name"], "content-type");
        assert_eq!(output["headers"][0]["value"], "text/plain");
        assert_eq!(
            network.seen.lock().unwrap().as_slice(),
            ["https://example.com/a"]
        );
    }

    #[test]
    fn the_tool_refuses_before_the_network_when_the_snapshot_says_no() {
        let network = StubNetwork::new(response());
        let tool = HttpGetTool {
            network: network.clone(),
        };
        let args = json!({ "url": "https://example.com/a" });

        // network_allowed = false (the ResourceLimits default) is a policy denial, not a failure.
        let err = run(&tool, args.clone(), &ResourceLimits::default()).unwrap_err();
        assert_eq!(err.code(), ErrorCode::PolicyDenied);
        assert_eq!(err.detail().unwrap()["kind"], "network_denied");

        // A host outside the allow-list.
        let mut limited = allowed_limits();
        limited.allowed_hosts = Some(vec!["docs.example".to_string()]);
        let err = run(&tool, args.clone(), &limited).unwrap_err();
        assert_eq!(err.code(), ErrorCode::PolicyDenied);
        assert_eq!(err.detail().unwrap()["kind"], "host_not_allowed");
        assert_eq!(err.detail().unwrap()["host"], "example.com");

        // Cleartext is closed unless the snapshot opens it.
        let err = run(
            &tool,
            json!({ "url": "http://example.com/a" }),
            &allowed_limits(),
        )
        .unwrap_err();
        assert_eq!(err.code(), ErrorCode::PolicyDenied);
        assert_eq!(err.detail().unwrap()["kind"], "scheme_not_allowed");

        assert!(
            network.seen.lock().unwrap().is_empty(),
            "a refused call never reaches the transport (R20)"
        );
    }

    #[test]
    fn a_malformed_call_is_invalid_input_not_a_policy_denial() {
        let tool = HttpGetTool {
            network: StubNetwork::new(response()),
        };
        for bad in [
            json!({}),
            json!({ "url": 4 }),
            json!({ "url": "https://example.com", "method": "POST" }),
            json!({ "url": "example.com/no-scheme" }),
            json!({ "url": "https://user:pw@example.com/x" }),
        ] {
            let err = run(&tool, bad.clone(), &allowed_limits()).unwrap_err();
            assert_eq!(
                err.code(),
                ErrorCode::ToolInvalidInput,
                "expected invalid input for {bad}"
            );
        }
    }

    #[test]
    fn the_tool_declares_its_egress_effect_and_is_not_a_resource_tool() {
        let tool = HttpGetTool {
            network: StubNetwork::new(response()),
        };
        let effect = tool.effect();
        assert!(effect.external_network);
        assert!(!effect.idempotent);
        assert_eq!(effect.class, EffectClass::ReadOnly);
        assert_eq!(tool.resource_field(), None);
    }
}
