// SPDX-License-Identifier: MIT
//! OS port for the displays Fulcrum reports and configures, and the socket
//! its client reaches Fulcrum's settings bridge at (`CROWBAR_DISPLAY_SOCKET`).
//!
//! The requests and replies themselves are `crowbar_actions::displays`.

use crate::displays::{DisplayError, PartialApply};
use crowbar_actions::displays::{self, ApplyStopped, OutputDraft, OutputInfo};
use crowbar_actions::fulcrum::{FulcrumError, SOCKET_ENV};
use std::env;
use std::path::PathBuf;

fn into_partial_apply(stopped: ApplyStopped) -> PartialApply {
    PartialApply {
        applied: stopped.applied,
        error: into_display_error(stopped.error),
    }
}

fn into_display_error(err: FulcrumError) -> DisplayError {
    match err {
        FulcrumError::NotConfigured(msg) | FulcrumError::Unavailable(msg) => DisplayError::Unavailable(msg),
        FulcrumError::Rejected(msg) | FulcrumError::Failed(msg) => DisplayError::Failed(msg),
    }
}

/// Port abstracting Fulcrum's live settings bridge for displays.
pub(crate) trait FulcrumControl: Send + Sync {
    fn fetch_outputs(&self) -> Result<Vec<OutputInfo>, DisplayError>;
    fn apply_outputs(&self, live: &[OutputInfo], drafts: &[OutputDraft]) -> Result<Vec<String>, PartialApply>;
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

impl FulcrumControl for SocketFulcrumControl {
    fn fetch_outputs(&self) -> Result<Vec<OutputInfo>, DisplayError> {
        let path = self.resolve_path("Display controls are available on the CrowbarOS Fulcrum desktop.")?;
        displays::fetch_outputs(&path).map_err(into_display_error)
    }

    fn apply_outputs(&self, live: &[OutputInfo], drafts: &[OutputDraft]) -> Result<Vec<String>, PartialApply> {
        let path = self
            .resolve_path("Display controls are available on the CrowbarOS Fulcrum desktop.")
            .map_err(|error| PartialApply {
                applied: Vec::new(),
                error,
            })?;
        displays::apply_outputs(&path, live, drafts).map_err(into_partial_apply)
    }
}
