//! Reasoning effort (D29): a provider pass-through setting, never a loop decision.
//!
//! The seven words are the stable external contract (config file, CLI flag, `runs.start`
//! parameter, session log). A provider that does not support an effort ignores it; the
//! neutral domain carries the explicit intent so the adapter can map it or leave it unset.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

/// The requested reasoning effort for a run or turn (D29).
///
/// `Off` is explicit "no reasoning"; an absent effort is provider default. The adapter maps
/// `Off` to `genai`'s `Zero` and the remaining words one-to-one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Effort {
    Off,
    Minimal,
    Low,
    Medium,
    High,
    #[serde(rename = "xhigh")]
    XHigh,
    Max,
}

impl Effort {
    /// The accepted words, in order, for diagnostics and CLI help.
    pub const WORDS: [&'static str; 7] =
        ["off", "minimal", "low", "medium", "high", "xhigh", "max"];

    /// The lowercase wire/config spelling.
    pub fn as_str(self) -> &'static str {
        match self {
            Effort::Off => "off",
            Effort::Minimal => "minimal",
            Effort::Low => "low",
            Effort::Medium => "medium",
            Effort::High => "high",
            Effort::XHigh => "xhigh",
            Effort::Max => "max",
        }
    }
}

impl fmt::Display for Effort {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for Effort {
    type Err = String;

    /// Case-insensitive, accepting exactly the seven words (D29).
    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value.to_ascii_lowercase().as_str() {
            "off" => Ok(Effort::Off),
            "minimal" => Ok(Effort::Minimal),
            "low" => Ok(Effort::Low),
            "medium" => Ok(Effort::Medium),
            "high" => Ok(Effort::High),
            "xhigh" => Ok(Effort::XHigh),
            "max" => Ok(Effort::Max),
            _ => Err(format!(
                "invalid effort `{value}`; expected one of {}",
                Effort::WORDS.join(", ")
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_seven_words_round_trip_through_display_and_from_str() {
        for (effort, word) in [
            (Effort::Off, "off"),
            (Effort::Minimal, "minimal"),
            (Effort::Low, "low"),
            (Effort::Medium, "medium"),
            (Effort::High, "high"),
            (Effort::XHigh, "xhigh"),
            (Effort::Max, "max"),
        ] {
            assert_eq!(effort.to_string(), word);
            assert_eq!(word.parse::<Effort>().expect("lowercase parses"), effort);
            assert_eq!(
                word.to_ascii_uppercase()
                    .parse::<Effort>()
                    .expect("case-insensitive parse"),
                effort
            );
        }
        assert_eq!(Effort::WORDS.len(), 7);
    }

    #[test]
    fn an_unknown_word_names_every_valid_choice() {
        let error = "bogus".parse::<Effort>().expect_err("refused");
        assert!(error.contains("bogus"), "{error}");
        for word in Effort::WORDS {
            assert!(error.contains(word), "error must mention {word}: {error}");
        }
    }

    #[test]
    fn serde_uses_the_lowercase_words_including_xhigh() {
        for (effort, word) in [
            (Effort::Off, "off"),
            (Effort::Minimal, "minimal"),
            (Effort::Low, "low"),
            (Effort::Medium, "medium"),
            (Effort::High, "high"),
            (Effort::XHigh, "xhigh"),
            (Effort::Max, "max"),
        ] {
            let json = serde_json::to_string(&effort).expect("serialises");
            assert_eq!(json, format!("\"{word}\""));
            let back: Effort = serde_json::from_str(&json).expect("deserialises");
            assert_eq!(back, effort);
        }
        assert!(serde_json::from_str::<Effort>("\"bogus\"").is_err());
    }
}
