//! Provider operational limits (D23/S8): pure classification of a provider-signalled limit.
//!
//! The adapter turns an HTTP refusal into a typed [`ErrorCode::ProviderLimited`] detail; the
//! loop reads that detail to decide whether to wait and retry or terminate. Everything here is
//! deterministic and provider-neutral: the provider's raw payload is kept opaque, never read
//! into new typed fields.

use serde_json::{json, Value};

use super::error::{Error, ErrorCode};

/// The reason carried for an HTTP 429.
pub const RATE_LIMITED_REASON: &str = "rate_limited";

/// The wait used when the provider supplied no usable retry guidance (D23).
pub const DEFAULT_RETRY_WAIT_MS: u64 = 1000;

/// A provider limit, normalised enough for the loop's policy decision. The provider's raw
/// response stays opaque in `provider`.
#[derive(Debug, Clone, PartialEq)]
pub struct ProviderLimit {
    pub reason: String,
    pub recoverable: bool,
    pub required_wait_ms: u64,
    pub provider: Value,
}

impl ProviderLimit {
    /// Classify an HTTP refusal. `429` is always a recoverable rate limit; `402` is classified
    /// from the provider body (a pacing/budget reason is recoverable, any other quota refusal is
    /// not); every other status is not a provider limit.
    pub fn classify(status: u16, body: &str, required_wait_ms: u64) -> Option<Self> {
        match status {
            429 => Some(Self {
                reason: RATE_LIMITED_REASON.to_string(),
                recoverable: true,
                required_wait_ms,
                provider: raw_provider(status, body),
            }),
            402 => {
                let parsed = serde_json::from_str::<Value>(body).ok();
                let reason =
                    extract_reason(parsed.as_ref()).unwrap_or_else(|| "quota_refused".to_string());
                let recoverable = is_recoverable_402_reason(&reason);
                Some(Self {
                    reason,
                    recoverable,
                    required_wait_ms,
                    provider: raw_provider(status, body),
                })
            }
            _ => None,
        }
    }

    /// Read the limit detail back out of a typed provider-limit error.
    pub fn from_error(error: &Error) -> Option<Self> {
        if error.code() != ErrorCode::ProviderLimited {
            return None;
        }
        let detail = error.detail();
        let reason = detail
            .and_then(|detail| detail.get("reason"))
            .and_then(Value::as_str)
            .unwrap_or("provider_limit")
            .to_string();
        let recoverable = detail
            .and_then(|detail| detail.get("recoverable"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let required_wait_ms = detail
            .and_then(|detail| detail.get("required_wait_ms"))
            .and_then(Value::as_u64)
            .unwrap_or(DEFAULT_RETRY_WAIT_MS);
        let provider = detail
            .and_then(|detail| detail.get("provider"))
            .cloned()
            .unwrap_or(Value::Null);
        Some(Self {
            reason,
            recoverable,
            required_wait_ms,
            provider,
        })
    }

    /// The typed error the adapter returns for this limit.
    pub fn to_error(&self) -> Error {
        Error::with_detail(ErrorCode::ProviderLimited, self.to_detail())
    }

    /// The base detail shape shared by the adapter error and the loop's terminal error.
    pub fn to_detail(&self) -> Value {
        json!({
            "reason": self.reason,
            "recoverable": self.recoverable,
            "required_wait_ms": self.required_wait_ms,
            "provider": self.provider,
        })
    }

    /// The terminal detail: the base shape plus what the run waited and the configured budget.
    pub fn terminal_detail(&self, waited_ms: u64, retry_budget_ms: u64) -> Value {
        let mut detail = self.to_detail();
        if let Value::Object(map) = &mut detail {
            map.insert("waited_ms".to_string(), json!(waited_ms));
            map.insert("retry_budget_ms".to_string(), json!(retry_budget_ms));
        }
        detail
    }
}

/// Parse `Retry-After` delta-seconds into milliseconds.
pub fn parse_retry_after_seconds(value: &str) -> Option<u64> {
    value
        .trim()
        .parse::<u64>()
        .ok()
        .and_then(|seconds| seconds.checked_mul(1000))
}

/// Parse `retry-after-ms` into milliseconds.
pub fn parse_retry_after_ms(value: &str) -> Option<u64> {
    value.trim().parse::<u64>().ok()
}

fn raw_provider(status: u16, body: &str) -> Value {
    let body =
        serde_json::from_str::<Value>(body).unwrap_or_else(|_| Value::String(body.to_string()));
    json!({ "status": status, "body": body })
}

fn extract_reason(body: Option<&Value>) -> Option<String> {
    let body = body?;
    [
        body.pointer("/metadata/reason"),
        body.pointer("/error/code"),
        body.pointer("/error/type"),
        body.pointer("/reason"),
    ]
    .into_iter()
    .flatten()
    .filter_map(Value::as_str)
    .map(str::trim)
    .find(|reason| !reason.is_empty())
    .map(str::to_string)
}

fn is_recoverable_402_reason(reason: &str) -> bool {
    matches!(
        reason,
        "in_flight_budget_exhausted" | "rate_limited" | "rate_limit_exceeded"
    ) || reason.contains("in_flight")
        || reason.contains("rate_limit")
        || reason.contains("concurrent")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_429_is_a_recoverable_rate_limit() {
        let limit = ProviderLimit::classify(429, "{}", 2000).expect("a limit");
        assert_eq!(limit.reason, "rate_limited");
        assert!(limit.recoverable);
        assert_eq!(limit.required_wait_ms, 2000);
    }

    #[test]
    fn a_402_with_a_budget_reason_is_recoverable_and_carries_the_reason() {
        let body = serde_json::json!({
            "metadata": { "reason": "in_flight_budget_exhausted" },
        })
        .to_string();
        let limit = ProviderLimit::classify(402, &body, 1000).expect("a limit");
        assert_eq!(limit.reason, "in_flight_budget_exhausted");
        assert!(limit.recoverable);
        assert_eq!(
            limit.provider["body"]["metadata"]["reason"],
            "in_flight_budget_exhausted"
        );
    }

    #[test]
    fn a_402_for_insufficient_credits_is_unrecoverable() {
        let body = serde_json::json!({
            "error": { "type": "insufficient_quota", "code": "insufficient_credits" },
        })
        .to_string();
        let limit = ProviderLimit::classify(402, &body, 1000).expect("a limit");
        assert_eq!(limit.reason, "insufficient_credits");
        assert!(!limit.recoverable);
    }

    #[test]
    fn other_statuses_are_not_provider_limits() {
        assert!(ProviderLimit::classify(500, "{}", 1000).is_none());
        assert!(ProviderLimit::classify(400, "{}", 1000).is_none());
    }

    #[test]
    fn an_error_detail_round_trips_through_from_error() {
        let limit = ProviderLimit {
            reason: "rate_limited".into(),
            recoverable: true,
            required_wait_ms: 1500,
            provider: json!({ "status": 429, "body": {} }),
        };
        let back = ProviderLimit::from_error(&limit.to_error()).expect("reads back");
        assert_eq!(back, limit);
    }

    #[test]
    fn terminal_detail_adds_the_wait_and_the_budget() {
        let limit = ProviderLimit::classify(429, "{}", 5000).expect("a limit");
        let detail = limit.terminal_detail(1000, 1500);
        assert_eq!(detail["reason"], "rate_limited");
        assert_eq!(detail["required_wait_ms"], 5000);
        assert_eq!(detail["waited_ms"], 1000);
        assert_eq!(detail["retry_budget_ms"], 1500);
    }

    #[test]
    fn retry_headers_parse_and_reject_garbage() {
        assert_eq!(parse_retry_after_seconds(" 1 "), Some(1000));
        assert_eq!(parse_retry_after_seconds("abc"), None);
        assert_eq!(parse_retry_after_ms("250"), Some(250));
        assert_eq!(parse_retry_after_ms("-1"), None);
    }
}
