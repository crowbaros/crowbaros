// SPDX-License-Identifier: MIT
//! Bounded IPC client and OS port for Fulcrum's display settings bridge
//! (`CROWBAR_DISPLAY_SOCKET`).
//!
//! Input and power settings moved to `crowbar-actions` (ADR 0049); displays
//! remain here until their action slice (#580) moves them.

use crate::displays::{DisplayError, OutputDraft, OutputInfo};
use crowbar_actions::fulcrum::{FulcrumError as ActionsFulcrumError, SOCKET_ENV, exchange_at};
use serde_json::{Value, json};
use std::env;
use std::path::{Path, PathBuf};

const MAX_OUTPUTS_REPLY: usize = 1024 * 1024;
const MAX_ACK_REPLY: usize = 4096;

fn into_display_error(err: ActionsFulcrumError) -> DisplayError {
    match err {
        ActionsFulcrumError::NotConfigured(msg) | ActionsFulcrumError::Unavailable(msg) => {
            DisplayError::Unavailable(msg)
        }
        ActionsFulcrumError::Rejected(msg) | ActionsFulcrumError::Failed(msg) => DisplayError::Failed(msg),
    }
}

/// Port abstracting Fulcrum's live settings bridge for displays.
pub(crate) trait FulcrumControl: Send + Sync {
    fn fetch_outputs(&self) -> Result<Vec<OutputInfo>, DisplayError>;
    fn apply_outputs(&self, live: &[OutputInfo], drafts: &[OutputDraft]) -> Result<Vec<String>, DisplayError>;
}

/// Bounded Unix-socket client for Fulcrum's display settings bridge.
#[derive(Debug, Clone, Default)]
pub(crate) struct SocketFulcrumControl {
    explicit_path: Option<PathBuf>,
}

impl SocketFulcrumControl {
    pub(crate) fn from_env() -> Self {
        Self { explicit_path: None }
    }

    #[cfg(test)]
    pub(crate) fn at(path: impl Into<PathBuf>) -> Self {
        Self {
            explicit_path: Some(path.into()),
        }
    }

    fn resolve_path(&self, not_configured_msg: &str) -> Result<PathBuf, DisplayError> {
        if let Some(path) = &self.explicit_path {
            return Ok(path.clone());
        }
        env::var_os(SOCKET_ENV)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .ok_or_else(|| DisplayError::Unavailable(not_configured_msg.into()))
    }
}

fn exchange(path: &Path, request: &Value, max_reply: usize) -> Result<Value, DisplayError> {
    exchange_at(
        path,
        request,
        max_reply,
        "Display controls are currently unavailable on this session.",
        "Display request was refused.",
    )
    .map_err(into_display_error)
}

impl FulcrumControl for SocketFulcrumControl {
    fn fetch_outputs(&self) -> Result<Vec<OutputInfo>, DisplayError> {
        let path = self.resolve_path("Display controls are available on the CrowbarOS Fulcrum desktop.")?;
        let reply = exchange(&path, &json!({ "op": "outputs" }), MAX_OUTPUTS_REPLY)?;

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
        let path = self.resolve_path("Display controls are available on the CrowbarOS Fulcrum desktop.")?;
        let mut applied = Vec::new();
        for (output, draft) in live.iter().zip(drafts.iter()) {
            if let Some(request) = draft.to_configure_request(output) {
                let reply = exchange(&path, &request, MAX_ACK_REPLY)?;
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
