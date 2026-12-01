//! Effect taxonomy (R11): tool metadata that feeds policy, audit and scheduling.
//!
//! These labels are metadata, **not authority** — the host policy stays decisive.

use serde::{Deserialize, Serialize};

/// The mutability/danger class of a tool operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EffectClass {
    ReadOnly,
    Write,
    Destructive,
}

impl EffectClass {
    /// The stable snake_case name used in the CLI, the policy and the wire.
    pub fn as_str(self) -> &'static str {
        match self {
            EffectClass::ReadOnly => "read_only",
            EffectClass::Write => "write",
            EffectClass::Destructive => "destructive",
        }
    }
}

/// The full effect declaration a tool makes (R11).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Effect {
    pub class: EffectClass,
    /// Whether the tool reaches the external network.
    pub external_network: bool,
    /// Whether the tool carries or uses credentials.
    pub credential_bearing: bool,
    /// Whether the operation is safe to retry after a failure (R23).
    pub idempotent: bool,
}

impl Effect {
    pub fn read_only() -> Self {
        Self {
            class: EffectClass::ReadOnly,
            external_network: false,
            credential_bearing: false,
            idempotent: true,
        }
    }

    pub fn write() -> Self {
        Self {
            class: EffectClass::Write,
            external_network: false,
            credential_bearing: false,
            idempotent: false,
        }
    }

    pub fn destructive() -> Self {
        Self {
            class: EffectClass::Destructive,
            external_network: false,
            credential_bearing: false,
            idempotent: false,
        }
    }
}
