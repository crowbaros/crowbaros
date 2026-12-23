// SPDX-License-Identifier: MIT
//! Typed error kinds and exit codes shared by the actions library and `crowbar`.

pub use crowbar_ipc::root_helper::AskRefusal;
use crowbar_ipc::root_helper::ask_refusal;
use serde::{Deserialize, Serialize};
use std::fmt;

/// Machine-readable error kind for an OS action.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ErrorKind {
    /// Unknown action, bad arguments, missing required input, or out-of-range value.
    InvalidInput,
    /// Optimistic concurrency mismatch or another save holds the lock.
    Conflict,
    /// A required directory, desktop service, or runtime resource is unavailable.
    Unavailable,
    /// Filesystem or OS permission prevented the action.
    PermissionDenied,
    /// An existing settings file is malformed, oversized, or uses an unknown schema.
    CorruptState,
    /// Unexpected filesystem or I/O failure.
    IoError,
    /// Unexpected internal error.
    Internal,
}

impl ErrorKind {
    /// Stable kebab-case identifier printed in CLI and JSON errors.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::InvalidInput => "invalid-input",
            Self::Conflict => "conflict",
            Self::Unavailable => "unavailable",
            Self::PermissionDenied => "permission-denied",
            Self::CorruptState => "corrupt-state",
            Self::IoError => "io-error",
            Self::Internal => "internal",
        }
    }

    /// Exit status returned by the `crowbar` command for this error kind.
    pub const fn exit_code(self) -> u8 {
        match self {
            Self::InvalidInput => 2,
            Self::Conflict => 3,
            Self::Unavailable => 4,
            Self::PermissionDenied => 5,
            Self::CorruptState => 6,
            Self::IoError | Self::Internal => 1,
        }
    }
}

impl fmt::Display for ErrorKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Structured error returned by any CrowbarOS action.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActionError {
    pub kind: ErrorKind,
    pub message: String,
}

impl ActionError {
    pub fn new(kind: ErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
        }
    }

    pub fn invalid_input(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::InvalidInput, message)
    }

    pub fn conflict(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::Conflict, message)
    }

    pub fn unavailable(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::Unavailable, message)
    }

    pub fn permission_denied(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::PermissionDenied, message)
    }

    /// The person's settings are there, and a sandbox hides them from this process.
    pub fn settings_hidden() -> Self {
        Self::unavailable("This program cannot see the person's settings here.")
    }

    /// Which no at Fulcrum's ask this error is, as the root helper reports
    /// one, or `None` for any other error.
    pub fn ask_refusal(&self) -> Option<AskRefusal> {
        match self.kind {
            ErrorKind::PermissionDenied => ask_refusal(AskRefusal::CODE, &self.message),
            _ => None,
        }
    }

    pub fn corrupt_state(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::CorruptState, message)
    }

    pub fn io(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::IoError, message)
    }

    pub fn internal(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::Internal, message)
    }

    pub const fn exit_code(&self) -> u8 {
        self.kind.exit_code()
    }
}

impl fmt::Display for ActionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ActionError {}
