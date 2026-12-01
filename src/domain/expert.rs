//! Expert profiles (D10/R31): host-owned configuration for one reasoning-only query.
//!
//! An *expert* is not an agent: it is a single [`crate::domain::request::ModelRequest`] with an
//! empty tool catalogue, so it has no authority of its own and cannot delegate further (depth is
//! one by construction, not by a counter). The profile is everything the host decides: the model
//! it runs on, its cap-ridden charter and the caps on what it may read and answer.
//!
//! **The published description is `"<charter>\n\nNot for: <not_for>"`.** R31 requires a tool to
//! say when *not* to use it, and D10 makes the token-economy rule concrete: asking a model for
//! bytes that `fs.read` could return is a loss. Carrying `not_for` as a required, non-empty field
//! enforces that rule in the config shape instead of by good intentions — a profile without a
//! "not for" clause does not start.
//!
//! Validation is pure and runs once at startup (R20): a malformed profile is an `internal`
//! config error naming the offending expert, never a surprise at call time.

use serde::{Deserialize, Serialize};
use serde_json::json;

use super::error::{Error, ErrorCode};
use super::request::ModelSelection;

/// One host-configured expert: identity, charter, model and caps.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExpertProfile {
    /// The short name; the tool is published as `expert.<name>`.
    pub name: String,
    /// What this expert is for (the first half of the published description).
    pub charter: String,
    /// What it must not be used for (R31: the "when not to use" clause, required).
    pub not_for: String,
    /// The system prompt the expert receives (host-owned, never model-supplied).
    pub system_prompt: String,
    /// The provider/model this expert runs on (D10/R31: R6's provider axis).
    pub selection: ModelSelection,
    /// The largest `material` argument the expert may be handed, in bytes.
    pub max_material_bytes: usize,
    /// The largest answer the expert may return, in bytes.
    pub max_output_bytes: usize,
    /// The wall-clock deadline for one expert call, in milliseconds.
    pub timeout_ms: u64,
}

impl ExpertProfile {
    /// The published tool name: `expert.<name>` (the policy gates this name like any other).
    pub fn tool_name(&self) -> String {
        format!("expert.{}", self.name)
    }

    /// The description published to the model: the charter, then the "not for" clause (R12/R31).
    pub fn description(&self) -> String {
        format!("{}\n\nNot for: {}", self.charter, self.not_for)
    }

    /// The startup check (R20): every field the capability depends on is present and sane.
    ///
    /// Runs in the config loader, so a malformed profile refuses startup with an `internal`
    /// error naming the expert. Nothing here is re-checked per call.
    pub fn validate(&self) -> Result<(), Error> {
        let fail = |field: &str, reason: &str| {
            let message = format!("invalid expert `{}`: {field} {reason}", self.name);
            Error::with_detail(
                ErrorCode::Internal,
                json!({
                    "kind": "config",
                    "expert": self.name,
                    "field": field,
                    "reason": reason,
                    "message": message,
                }),
            )
        };

        if self.name.is_empty()
            || !self
                .name
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        {
            return Err(fail("name", "must match [a-z0-9-]+"));
        }
        for (field, value) in [
            ("charter", &self.charter),
            ("not_for", &self.not_for),
            ("system_prompt", &self.system_prompt),
        ] {
            if value.trim().is_empty() {
                return Err(fail(field, "must not be empty"));
            }
        }
        if self.selection.provider.trim().is_empty() {
            return Err(fail("provider", "must not be empty"));
        }
        if self.selection.model.trim().is_empty() {
            return Err(fail("model", "must not be empty"));
        }
        if self.max_material_bytes == 0 {
            return Err(fail("max_material_bytes", "must be greater than zero"));
        }
        if self.max_output_bytes == 0 {
            return Err(fail("max_output_bytes", "must be greater than zero"));
        }
        if self.timeout_ms == 0 {
            return Err(fail("timeout_ms", "must be greater than zero"));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile() -> ExpertProfile {
        ExpertProfile {
            name: "review".to_string(),
            charter: "Review a patch for correctness".to_string(),
            not_for: "fetching files; use fs.read".to_string(),
            system_prompt: "You review code.".to_string(),
            selection: ModelSelection::new("genai", "cheap-model"),
            max_material_bytes: 1024,
            max_output_bytes: 512,
            timeout_ms: 1000,
        }
    }

    #[test]
    fn the_tool_name_is_expert_dot_name() {
        assert_eq!(profile().tool_name(), "expert.review");
    }

    #[test]
    fn the_description_carries_the_charter_and_the_not_for_clause() {
        let description = profile().description();
        assert!(description.starts_with("Review a patch for correctness"));
        assert!(
            description.contains("\n\nNot for: fetching files; use fs.read"),
            "the when-not-to-use clause is part of the published description: {description}"
        );
    }

    #[test]
    fn a_complete_profile_validates() {
        profile().validate().expect("a complete profile is valid");
    }

    #[test]
    fn a_malformed_profile_is_a_typed_internal_error_naming_the_expert() {
        let cases: Vec<(ExpertProfile, &str)> = vec![
            (
                ExpertProfile {
                    name: "Review".to_string(),
                    ..profile()
                },
                "name",
            ),
            (
                ExpertProfile {
                    charter: "  ".to_string(),
                    ..profile()
                },
                "charter",
            ),
            (
                ExpertProfile {
                    not_for: String::new(),
                    ..profile()
                },
                "not_for",
            ),
            (
                ExpertProfile {
                    system_prompt: String::new(),
                    ..profile()
                },
                "system_prompt",
            ),
            (
                ExpertProfile {
                    max_material_bytes: 0,
                    ..profile()
                },
                "max_material_bytes",
            ),
            (
                ExpertProfile {
                    max_output_bytes: 0,
                    ..profile()
                },
                "max_output_bytes",
            ),
            (
                ExpertProfile {
                    timeout_ms: 0,
                    ..profile()
                },
                "timeout_ms",
            ),
        ];
        for (candidate, field) in cases {
            let error = candidate.validate().expect_err("must be refused");
            assert_eq!(error.code(), ErrorCode::Internal);
            let detail = error.detail().expect("typed detail");
            assert_eq!(detail["kind"], "config");
            assert_eq!(detail["expert"], candidate.name);
            assert_eq!(detail["field"], field);
        }
    }
}
