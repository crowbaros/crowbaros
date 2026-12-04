// SPDX-License-Identifier: MIT
//! Bounded IPC client and OS port for Fulcrum's display settings bridge
//! (`CROWBAR_DISPLAY_SOCKET`).
//!
//! Input and power settings moved to `crowbar-actions` (ADR 0049); displays
//! remain here until their action slice (#580) moves them.

use crate::displays::{DisplayError, OutputDraft, OutputInfo};
use crowbar_ipc::line::{LineError, line_exchange_with_timeouts};
use serde_json::{Value, json};
use std::env;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const SOCKET_ENV: &str = "CROWBAR_DISPLAY_SOCKET";

const READ_TIMEOUT: Duration = Duration::from_secs(4);
const WRITE_TIMEOUT: Duration = Duration::from_secs(2);
pub const MAX_OUTPUTS_REPLY: usize = 1024 * 1024;
pub const MAX_ACK_REPLY: usize = 4096;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FulcrumError {
    /// `CROWBAR_DISPLAY_SOCKET` is unset (e.g. outside a Fulcrum desktop).
    NotConfigured(String),
    /// The socket exists in configuration but cannot currently be reached.
    Unavailable(String),
    /// Fulcrum rejected the request or returned an invalid/oversized reply.
    Failed(String),
}

impl FulcrumError {
    pub fn into_display_error(self) -> DisplayError {
        match self {
            Self::NotConfigured(msg) | Self::Unavailable(msg) => DisplayError::Unavailable(msg),
            Self::Failed(msg) => DisplayError::Failed(msg),
        }
    }
}

/// Port abstracting Fulcrum's live settings bridge for displays.
pub trait FulcrumControl: Send + Sync {
    fn fetch_outputs(&self) -> Result<Vec<OutputInfo>, DisplayError>;
    fn apply_outputs(&self, live: &[OutputInfo], drafts: &[OutputDraft]) -> Result<Vec<String>, DisplayError>;
}

/// Bounded Unix-socket client for Fulcrum's display settings bridge.
#[derive(Debug, Clone, Default)]
pub struct SocketFulcrumControl {
    explicit_path: Option<PathBuf>,
}

impl SocketFulcrumControl {
    pub fn from_env() -> Self {
        Self { explicit_path: None }
    }

    #[cfg(test)]
    pub fn at(path: impl Into<PathBuf>) -> Self {
        Self {
            explicit_path: Some(path.into()),
        }
    }

    fn resolve_path(&self, not_configured_msg: &str) -> Result<PathBuf, FulcrumError> {
        if let Some(path) = &self.explicit_path {
            return Ok(path.clone());
        }
        env::var_os(SOCKET_ENV)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .ok_or_else(|| FulcrumError::NotConfigured(not_configured_msg.into()))
    }
}

/// Sends one bounded JSON-line request to Fulcrum's settings bridge at `path`.
pub fn exchange_at(
    path: &Path,
    request: &Value,
    max_reply: usize,
    unavailable_msg: &str,
    default_reject_msg: &str,
) -> Result<Value, FulcrumError> {
    let reply: Value = line_exchange_with_timeouts(path, request, max_reply, READ_TIMEOUT, WRITE_TIMEOUT).map_err(
        |err| match err {
            LineError::Connect(e)
                if matches!(
                    e.kind(),
                    ErrorKind::NotFound | ErrorKind::ConnectionRefused | ErrorKind::PermissionDenied
                ) =>
            {
                FulcrumError::Unavailable(unavailable_msg.into())
            }
            LineError::Connect(e) => FulcrumError::Failed(format!("Could not reach Fulcrum settings bridge: {e}")),
            LineError::Oversized { limit } => FulcrumError::Failed(format!(
                "Fulcrum settings bridge reply exceeded maximum size of {limit} bytes."
            )),
            LineError::Incomplete => {
                FulcrumError::Failed("Fulcrum settings bridge returned an incomplete reply.".into())
            }
            LineError::Json(e) => FulcrumError::Failed(format!("Invalid Fulcrum settings bridge reply: {e}")),
            LineError::Io(e) => FulcrumError::Failed(format!("Could not talk to Fulcrum settings bridge: {e}")),
        },
    )?;

    if reply["reply"].as_str() == Some("error") {
        let message = reply["message"].as_str().unwrap_or(default_reject_msg);
        return Err(FulcrumError::Failed(message.to_string()));
    }
    Ok(reply)
}

impl FulcrumControl for SocketFulcrumControl {
    fn fetch_outputs(&self) -> Result<Vec<OutputInfo>, DisplayError> {
        let path = self
            .resolve_path("Display controls are available on the CrowbarOS Fulcrum desktop.")
            .map_err(FulcrumError::into_display_error)?;
        let reply = exchange_at(
            &path,
            &json!({ "op": "outputs" }),
            MAX_OUTPUTS_REPLY,
            "Display controls are currently unavailable on this session.",
            "Display request was refused.",
        )
        .map_err(FulcrumError::into_display_error)?;

        if reply["reply"].as_str() != Some("outputs") {
            return Err(DisplayError::Failed("Unexpected reply when reading displays.".into()));
        }
        #[derive(serde::Deserialize)]
        struct OutputsReply {
            outputs: Vec<OutputInfo>,
        }
        let parsed: OutputsReply = serde_json::from_value(reply)
            .map_err(|e| DisplayError::Failed(format!("Could not parse display list: {e}")))?;
        Ok(parsed.outputs)
    }

    fn apply_outputs(&self, live: &[OutputInfo], drafts: &[OutputDraft]) -> Result<Vec<String>, DisplayError> {
        let path = self
            .resolve_path("Display controls are available on the CrowbarOS Fulcrum desktop.")
            .map_err(FulcrumError::into_display_error)?;
        let mut applied = Vec::new();
        for (output, draft) in live.iter().zip(drafts.iter()) {
            if let Some(request) = draft.to_configure_request(output) {
                let reply = exchange_at(
                    &path,
                    &request,
                    MAX_ACK_REPLY,
                    "Display controls are currently unavailable on this session.",
                    "Display request was refused.",
                )
                .map_err(FulcrumError::into_display_error)?;
                if reply["reply"].as_str() != Some("ok") {
                    return Err(DisplayError::Failed(format!(
                        "Unexpected reply while configuring {}.",
                        output.name
                    )));
                }
                applied.push(output.name.clone());
            }
        }
        Ok(applied)
    }
}
