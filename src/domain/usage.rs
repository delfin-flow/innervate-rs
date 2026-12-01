//! Usage counters (R25): provider-reported, `Option`, never zeroed.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Token usage for a run or turn, as reported by the provider.
///
/// Every counter is `Option`: a missing value means "not reported", never zero (R25).
/// `reasoning_tokens` is distinct from any "thinking" *content* — hidden reasoning is
/// not portable transcript text. `details` carries opaque provider-tagged data for
/// continuation.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Usage {
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub reasoning_tokens: Option<u64>,
    pub cache_read_tokens: Option<u64>,
    pub cache_write_tokens: Option<u64>,
    pub details: Value,
}

impl Usage {
    /// Merge another usage report into this one, summing the token counters and
    /// replacing the opaque details with the later report's.
    pub fn accumulate(&mut self, other: &Usage) {
        self.input_tokens = sum(self.input_tokens, other.input_tokens);
        self.output_tokens = sum(self.output_tokens, other.output_tokens);
        self.reasoning_tokens = sum(self.reasoning_tokens, other.reasoning_tokens);
        self.cache_read_tokens = sum(self.cache_read_tokens, other.cache_read_tokens);
        self.cache_write_tokens = sum(self.cache_write_tokens, other.cache_write_tokens);
        self.details = other.details.clone();
    }
}

fn sum(a: Option<u64>, b: Option<u64>) -> Option<u64> {
    match (a, b) {
        (Some(x), Some(y)) => Some(x + y),
        (Some(x), None) => Some(x),
        (None, Some(y)) => Some(y),
        (None, None) => None,
    }
}
