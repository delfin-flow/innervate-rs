//! The R5 error taxonomy — the single machine-code definition (note 03 serialises it, it
//! must not invent a second one).

use serde::ser::SerializeStruct;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::fmt;

use super::exit::Exit;

/// The stable machine codes of the R5 error envelope.
///
/// These map the five states that must stay distinguishable (R5): not registered
/// (`CapabilityMissing`) · registered but not allowed (`PolicyDenied`) · allowed but
/// approval required (`ApprovalRequired`) · execution failed (`ToolFailed`) · succeeded
/// but output transform refused (`ToolFailed` with detail kind `transform_refused`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    UnsupportedVersion,
    CapabilityMissing,
    PolicyDenied,
    ApprovalRequired,
    ToolInvalidInput,
    ToolFailed,
    BudgetExceeded,
    BudgetUnenforceable,
    Cancelled,
    ProviderLimited,
    ContextWindowExceeded,
    Internal,
}

impl ErrorCode {
    /// The stable machine code as it appears on the wire.
    pub fn code(self) -> &'static str {
        match self {
            ErrorCode::UnsupportedVersion => "unsupported_version",
            ErrorCode::CapabilityMissing => "capability_missing",
            ErrorCode::PolicyDenied => "policy_denied",
            ErrorCode::ApprovalRequired => "approval_required",
            ErrorCode::ToolInvalidInput => "tool_invalid_input",
            ErrorCode::ToolFailed => "tool_failed",
            ErrorCode::BudgetExceeded => "budget_exceeded",
            ErrorCode::BudgetUnenforceable => "budget_unenforceable",
            ErrorCode::Cancelled => "cancelled",
            ErrorCode::ProviderLimited => "provider_limited",
            ErrorCode::ContextWindowExceeded => "context_window_exceeded",
            ErrorCode::Internal => "internal",
        }
    }

    /// The code parsed back from its wire form (used by the client to map a protocol
    /// error's machine code to an exit code).
    pub fn from_code_str(code: &str) -> Option<Self> {
        Some(match code {
            "unsupported_version" => ErrorCode::UnsupportedVersion,
            "capability_missing" => ErrorCode::CapabilityMissing,
            "policy_denied" => ErrorCode::PolicyDenied,
            "approval_required" => ErrorCode::ApprovalRequired,
            "tool_invalid_input" => ErrorCode::ToolInvalidInput,
            "tool_failed" => ErrorCode::ToolFailed,
            "budget_exceeded" => ErrorCode::BudgetExceeded,
            "budget_unenforceable" => ErrorCode::BudgetUnenforceable,
            "cancelled" => ErrorCode::Cancelled,
            "provider_limited" => ErrorCode::ProviderLimited,
            "context_window_exceeded" => ErrorCode::ContextWindowExceeded,
            "internal" => ErrorCode::Internal,
            _ => return None,
        })
    }

    /// The human message paired with each code (centralised, per the Rust guideline).
    pub fn message(self) -> &'static str {
        match self {
            ErrorCode::UnsupportedVersion => "the peer speaks an unsupported protocol version",
            ErrorCode::CapabilityMissing => "a capability the model requested is not registered",
            ErrorCode::PolicyDenied => "the host policy denies this operation",
            ErrorCode::ApprovalRequired => "this operation requires approval that was not granted",
            ErrorCode::ToolInvalidInput => "the tool call is malformed or duplicates a call id",
            ErrorCode::ToolFailed => "the tool failed to execute or its output was refused",
            ErrorCode::BudgetExceeded => "an operational budget was exceeded",
            ErrorCode::BudgetUnenforceable => "a configured budget could not be enforced",
            ErrorCode::Cancelled => "the run was cancelled",
            ErrorCode::ProviderLimited => {
                "the provider refused the request with a limit or quota state"
            }
            ErrorCode::ContextWindowExceeded => {
                "the request exceeds the model's declared context window"
            }
            ErrorCode::Internal => "an internal error occurred",
        }
    }

    /// Whether retrying the same operation could plausibly succeed (R5 retryable flag).
    pub fn retryable(self) -> bool {
        matches!(
            self,
            ErrorCode::ApprovalRequired | ErrorCode::ToolInvalidInput | ErrorCode::ToolFailed
        )
    }

    /// The process exit code this error maps to (the R1 exit-code table).
    pub fn exit(self) -> Exit {
        match self {
            ErrorCode::UnsupportedVersion => Exit::Usage,
            ErrorCode::CapabilityMissing => Exit::ToolFailure,
            ErrorCode::PolicyDenied => Exit::PolicyDenied,
            ErrorCode::ApprovalRequired => Exit::ApprovalRequired,
            ErrorCode::ToolInvalidInput => Exit::ToolFailure,
            ErrorCode::ToolFailed => Exit::ToolFailure,
            ErrorCode::BudgetExceeded => Exit::Budget,
            ErrorCode::BudgetUnenforceable => Exit::Budget,
            ErrorCode::Cancelled => Exit::Cancelled,
            ErrorCode::ProviderLimited => Exit::ProviderLimited,
            ErrorCode::ContextWindowExceeded => Exit::ContextWindow,
            ErrorCode::Internal => Exit::Internal,
        }
    }
}

/// A concrete error in the R5 envelope: a code plus optional structured detail.
///
/// The human message and retryable flag are derived from the code (single source of
/// truth), so deserialisation only needs `code` + `detail`.
#[derive(Debug, Clone, PartialEq)]
pub struct Error {
    code: ErrorCode,
    detail: Option<serde_json::Value>,
}

impl Error {
    /// A bare error carrying only its code.
    pub fn new(code: ErrorCode) -> Self {
        Self { code, detail: None }
    }

    /// An error with structured detail (kept out of the human message).
    pub fn with_detail(code: ErrorCode, detail: serde_json::Value) -> Self {
        Self {
            code,
            detail: Some(detail),
        }
    }

    /// An internal error carrying a developer-facing message as detail.
    pub fn internal(message: impl Into<String>) -> Self {
        Self::with_detail(
            ErrorCode::Internal,
            serde_json::json!({ "message": message.into() }),
        )
    }

    pub fn code(&self) -> ErrorCode {
        self.code
    }

    pub fn code_str(&self) -> &'static str {
        self.code.code()
    }

    pub fn message(&self) -> &'static str {
        self.code.message()
    }

    pub fn retryable(&self) -> bool {
        self.code.retryable()
    }

    pub fn exit(&self) -> Exit {
        self.code.exit()
    }

    pub fn detail(&self) -> Option<&serde_json::Value> {
        self.detail.as_ref()
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code_str(), self.message())?;
        if let Some(detail) = &self.detail {
            write!(f, " ({detail})")?;
        }
        Ok(())
    }
}

impl std::error::Error for Error {}

impl Serialize for Error {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut state = serializer.serialize_struct("Error", 4)?;
        state.serialize_field("code", self.code_str())?;
        state.serialize_field("message", self.message())?;
        state.serialize_field("retryable", &self.retryable())?;
        state.serialize_field("detail", &self.detail)?;
        state.end()
    }
}

impl<'de> Deserialize<'de> for Error {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct Repr {
            code: ErrorCode,
            #[serde(default)]
            detail: Option<serde_json::Value>,
        }
        let repr = Repr::deserialize(deserializer)?;
        Ok(Error {
            code: repr.code,
            detail: repr.detail,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL_CODES: [ErrorCode; 12] = [
        ErrorCode::UnsupportedVersion,
        ErrorCode::CapabilityMissing,
        ErrorCode::PolicyDenied,
        ErrorCode::ApprovalRequired,
        ErrorCode::ToolInvalidInput,
        ErrorCode::ToolFailed,
        ErrorCode::BudgetExceeded,
        ErrorCode::BudgetUnenforceable,
        ErrorCode::Cancelled,
        ErrorCode::ProviderLimited,
        ErrorCode::ContextWindowExceeded,
        ErrorCode::Internal,
    ];

    #[test]
    fn every_code_is_constructible_and_has_a_machine_code_and_message() {
        for code in ALL_CODES {
            let err = Error::new(code);
            assert!(!err.code_str().is_empty());
            assert!(!err.message().is_empty());
        }
    }

    #[test]
    fn every_code_maps_to_its_exit_code() {
        let table = [
            (ErrorCode::UnsupportedVersion, Exit::Usage),
            (ErrorCode::CapabilityMissing, Exit::ToolFailure),
            (ErrorCode::PolicyDenied, Exit::PolicyDenied),
            (ErrorCode::ApprovalRequired, Exit::ApprovalRequired),
            (ErrorCode::ToolInvalidInput, Exit::ToolFailure),
            (ErrorCode::ToolFailed, Exit::ToolFailure),
            (ErrorCode::BudgetExceeded, Exit::Budget),
            (ErrorCode::BudgetUnenforceable, Exit::Budget),
            (ErrorCode::Cancelled, Exit::Cancelled),
            (ErrorCode::ProviderLimited, Exit::ProviderLimited),
            (ErrorCode::ContextWindowExceeded, Exit::ContextWindow),
            (ErrorCode::Internal, Exit::Internal),
        ];
        for (code, exit) in table {
            assert_eq!(code.exit(), exit, "mapping for {code:?}");
        }
    }

    #[test]
    fn retryable_flags_are_stable() {
        assert!(ErrorCode::ApprovalRequired.retryable());
        assert!(ErrorCode::ToolInvalidInput.retryable());
        assert!(ErrorCode::ToolFailed.retryable());
        assert!(!ErrorCode::PolicyDenied.retryable());
        assert!(!ErrorCode::BudgetUnenforceable.retryable());
        assert!(!ErrorCode::Cancelled.retryable());
        assert!(!ErrorCode::ProviderLimited.retryable());
        assert!(!ErrorCode::Internal.retryable());
    }

    #[test]
    fn envelope_round_trips_with_computed_fields() {
        let err = Error::with_detail(
            ErrorCode::PolicyDenied,
            serde_json::json!({ "tool": "fs.read" }),
        );
        let json = serde_json::to_value(&err).expect("serialise");
        assert_eq!(json["code"], "policy_denied");
        assert_eq!(json["message"], "the host policy denies this operation");
        assert_eq!(json["retryable"], false);
        assert_eq!(json["detail"]["tool"], "fs.read");

        let back: Error = serde_json::from_value(json).expect("deserialise");
        assert_eq!(back.code(), ErrorCode::PolicyDenied);
        assert_eq!(
            back.detail().and_then(|d| d["tool"].as_str()),
            Some("fs.read")
        );
    }
}
