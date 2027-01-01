//! The exit-code table (R1): stable, asserted by the note-03 test suite.

/// Process exit codes. Fixed here; note 03's binary tests assert them (R29).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Exit {
    Ok = 0,
    Internal = 1,
    Usage = 2,
    Config = 3,
    RuntimeNotRunning = 4,
    PolicyDenied = 5,
    ApprovalRequired = 6,
    ToolFailure = 7,
    Cancelled = 8,
    Budget = 9,
    ProviderLimited = 10,
    ContextWindow = 11,
}

impl Exit {
    /// The numeric exit code.
    pub fn code(self) -> u8 {
        self as u8
    }

    /// Whether this exit represents success.
    pub fn is_success(self) -> bool {
        self == Exit::Ok
    }
}

impl From<Exit> for std::process::ExitCode {
    fn from(exit: Exit) -> Self {
        std::process::ExitCode::from(exit.code())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_match_the_r1_table() {
        assert_eq!(Exit::Ok.code(), 0);
        assert_eq!(Exit::Internal.code(), 1);
        assert_eq!(Exit::Usage.code(), 2);
        assert_eq!(Exit::Config.code(), 3);
        assert_eq!(Exit::RuntimeNotRunning.code(), 4);
        assert_eq!(Exit::PolicyDenied.code(), 5);
        assert_eq!(Exit::ApprovalRequired.code(), 6);
        assert_eq!(Exit::ToolFailure.code(), 7);
        assert_eq!(Exit::Cancelled.code(), 8);
        assert_eq!(Exit::Budget.code(), 9);
        assert_eq!(Exit::ProviderLimited.code(), 10);
        assert_eq!(Exit::ContextWindow.code(), 11);
    }

    #[test]
    fn only_ok_is_success() {
        assert!(Exit::Ok.is_success());
        assert!(!Exit::Internal.is_success());
        assert!(!Exit::ToolFailure.is_success());
    }
}
