//! One error type for everything the UI can see.
//!
//! `message` says what happened, `hint` says what to do about it. Neither may ever contain
//! a password, a passphrase or private key material.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Code {
    Invalid,
    NotFound,
    Io,
    Cancelled,
    KeyEncrypted,
    KeyUnreadable,
    KeyMissing,
    FileExists,
    AgentUnavailable,
    SecretStore,
    Dns,
    Refused,
    Timeout,
    Unreachable,
    NotSsh,
    NoCommonAlgorithm,
    HostKeyRejected,
    HostKeyRevoked,
    AuthFailed,
    JumpFailed,
    ConnectionLost,
    ChannelRefused,
    /// The person said no in a system dialog.
    NotAllowed,
    /// Something with that name is already there.
    Conflict,
    Internal,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppError {
    pub code: Code,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub hint: Option<String>,
}

pub type Result<T, E = AppError> = std::result::Result<T, E>;

impl AppError {
    pub fn new(code: Code, message: impl Into<String>) -> Self {
        Self { code, message: message.into(), hint: None }
    }

    pub fn hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = Some(hint.into());
        self
    }

    pub fn invalid(message: impl Into<String>) -> Self {
        Self::new(Code::Invalid, message)
    }

    pub fn not_found(what: &str) -> Self {
        Self::new(Code::NotFound, format!("That {what} no longer exists."))
    }

    pub fn cancelled() -> Self {
        Self::new(Code::Cancelled, "Cancelled.")
    }

    pub fn io(doing: &str, e: &std::io::Error) -> Self {
        use std::io::ErrorKind::*;
        let why = match e.kind() {
            NotFound => "the file does not exist".to_string(),
            PermissionDenied => "permission was denied".to_string(),
            AlreadyExists => "a file with that name already exists".to_string(),
            _ => e.to_string(),
        };
        let code = if e.kind() == AlreadyExists { Code::FileExists } else { Code::Io };
        Self::new(code, format!("Could not {doing}: {why}."))
    }
}

impl std::fmt::Display for AppError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for AppError {}
