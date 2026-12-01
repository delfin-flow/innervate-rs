//! The CLI error type: an exit code plus a human message. Command handlers return this;
//! the dispatcher prints the message to stderr and exits with the code (R1).

use crate::domain::error::Error;
use crate::domain::exit::Exit;

#[derive(Debug)]
pub struct CliError {
    pub exit: Exit,
    pub message: String,
}

impl CliError {
    pub fn new(exit: Exit, message: impl Into<String>) -> Self {
        Self {
            exit,
            message: message.into(),
        }
    }

    pub fn config(message: impl Into<String>) -> Self {
        Self::new(Exit::Config, message)
    }

    pub fn usage(message: impl Into<String>) -> Self {
        Self::new(Exit::Usage, message)
    }

    pub fn internal(message: impl Into<String>) -> Self {
        Self::new(Exit::Internal, message)
    }

    pub fn report(&self) -> Exit {
        eprintln!("innervate: {}", self.message);
        self.exit
    }
}

impl From<Error> for CliError {
    fn from(error: Error) -> Self {
        Self::new(error.exit(), human_message(&error))
    }
}

/// The clean human message for a domain error: when the error carries a structured detail
/// with a `message` field (config/socket facades), that is the message; otherwise the
/// canonical `Display`.
pub fn human_message(error: &Error) -> String {
    if let Some(detail) = error.detail() {
        if let Some(message) = detail.get("message").and_then(|v| v.as_str()) {
            return message.to_string();
        }
    }
    error.to_string()
}

impl From<crate::components::client::ClientError> for CliError {
    fn from(error: crate::components::client::ClientError) -> Self {
        Self::new(error.exit(), error.message())
    }
}
