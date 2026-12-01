//! Policy snapshot (R13) and the decision sum type (never booleans).

use serde::{Deserialize, Serialize};

use super::tool::ToolCall;

/// The outcome of authorising one tool call. A sum type, not a boolean: the three
/// non-allow outcomes carry distinct meaning (R5's five states).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum PolicyDecision {
    Allow,
    Deny { reason: String },
    RequireApproval { reason: String },
}

/// Host-owned, immutable-for-the-run policy data (R13).
///
/// The model can never raise its own permissions: this snapshot is fixed at run start
/// and only the host changes it. `allowed_tools: None` means "all registered tools
/// allowed, subject to the other rules"; a `Some(list)` restricts to that list.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PolicySnapshot {
    #[serde(default)]
    pub read_only: bool,
    #[serde(default)]
    pub allowed_tools: Option<Vec<String>>,
    #[serde(default)]
    pub require_approval: bool,
    #[serde(default)]
    pub network_allowed: bool,
    #[serde(default)]
    pub credentials_allowed: bool,
}

impl PolicySnapshot {
    /// Whether a named tool is permitted by the `allowed_tools` allow-list.
    pub fn allows(&self, tool_name: &str) -> bool {
        self.allowed_tools
            .as_ref()
            .is_none_or(|list| list.iter().any(|t| t == tool_name))
    }
}

impl PolicyDecision {
    /// The decision a snapshot implies for a call before any tool-specific rule,
    /// useful for tests and simple hosts.
    pub fn from_snapshot(snapshot: &PolicySnapshot, call: &ToolCall) -> Self {
        if !snapshot.allows(&call.name) {
            return PolicyDecision::Deny {
                reason: format!("{} is not in the run's allowed tools", call.name),
            };
        }
        if snapshot.require_approval {
            return PolicyDecision::RequireApproval {
                reason: "the host requires approval for every tool call".to_string(),
            };
        }
        PolicyDecision::Allow
    }
}
