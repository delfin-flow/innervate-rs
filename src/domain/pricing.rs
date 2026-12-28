//! Host-owned price arithmetic (D24/S9): integer micro-units, deterministic, no floats.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::usage::Usage;

/// Micro-units per million tokens for one model. Omitted fields are zero.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PriceRates {
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
}

/// The host-owned pricing table: provider name → model name → rates.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct PricingTable {
    rates: BTreeMap<String, BTreeMap<String, PriceRates>>,
}

impl PricingTable {
    pub fn rates(&self, provider: &str, model: &str) -> Option<PriceRates> {
        self.rates
            .get(provider)
            .and_then(|models| models.get(model))
            .copied()
    }

    pub fn insert(&mut self, provider: &str, model: &str, rates: PriceRates) -> &mut Self {
        self.rates
            .entry(provider.to_string())
            .or_default()
            .insert(model.to_string(), rates);
        self
    }

    pub fn is_empty(&self) -> bool {
        self.rates.is_empty()
    }
}

impl From<BTreeMap<String, BTreeMap<String, PriceRates>>> for PricingTable {
    fn from(rates: BTreeMap<String, BTreeMap<String, PriceRates>>) -> Self {
        Self { rates }
    }
}

/// Cost in micro-units for one usage report at one model's rates (D24):
/// `Σ ceil(tokens_class × rate_class / 1_000_000)`, u128 intermediates, integer only.
pub fn cost_micros(usage: &Usage, rates: &PriceRates) -> u64 {
    let classes = [
        (usage.input_tokens.unwrap_or(0), rates.input),
        (usage.output_tokens.unwrap_or(0), rates.output),
        (usage.cache_read_tokens.unwrap_or(0), rates.cache_read),
        (usage.cache_write_tokens.unwrap_or(0), rates.cache_write),
    ];
    let total: u128 = classes
        .into_iter()
        .map(|(tokens, rate)| {
            let product = u128::from(tokens) * u128::from(rate);
            product.div_ceil(1_000_000)
        })
        .sum();
    u64::try_from(total).unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cost_is_the_sum_of_per_class_ceiling_products() {
        let usage = Usage {
            input_tokens: Some(20),
            output_tokens: Some(4),
            cache_read_tokens: Some(10),
            ..Usage::default()
        };
        let rates = PriceRates {
            input: 1_000_000,
            output: 2_000_000,
            cache_read: 500_000,
            cache_write: 0,
        };
        // 20 + 8 + ceil(10 * 0.5 = 5) = 33
        assert_eq!(cost_micros(&usage, &rates), 33);
    }

    #[test]
    fn cost_ceil_is_never_understated_and_is_deterministic() {
        let usage = Usage {
            input_tokens: Some(1),
            ..Usage::default()
        };
        let rates = PriceRates {
            input: 1,
            ..PriceRates::default()
        };
        assert_eq!(cost_micros(&usage, &rates), 1, "1 x 1 / 1e6 rounds up");
        let rates = PriceRates {
            input: 500_000,
            ..PriceRates::default()
        };
        let usage = Usage {
            input_tokens: Some(3),
            ..Usage::default()
        };
        assert_eq!(cost_micros(&usage, &rates), 2, "ceil(1.5) = 2");
        assert_eq!(cost_micros(&usage, &rates), cost_micros(&usage, &rates));
    }

    #[test]
    fn missing_counters_contribute_zero_and_zero_rates_cost_zero() {
        let usage = Usage::default();
        assert_eq!(cost_micros(&usage, &PriceRates::default()), 0);
        let usage = Usage {
            input_tokens: Some(1_000_000),
            output_tokens: Some(1_000_000),
            ..Usage::default()
        };
        let rates = PriceRates {
            input: 1,
            ..PriceRates::default()
        };
        assert_eq!(cost_micros(&usage, &rates), 1, "only the priced class");
    }

    #[test]
    fn the_table_keys_by_provider_then_model() {
        let mut table = PricingTable::default();
        table.insert(
            "genai",
            "openai::test-model",
            PriceRates {
                input: 1_000_000,
                output: 2_000_000,
                ..PriceRates::default()
            },
        );
        assert!(table.rates("genai", "openai::test-model").is_some());
        assert!(table.rates("openai", "openai::test-model").is_none());
        assert!(table.rates("genai", "other").is_none());
    }
}
