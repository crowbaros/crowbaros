// SPDX-License-Identifier: MIT
//! OS port for the displays Fulcrum reports and configures, and the socket
//! its client reaches Fulcrum's settings bridge at (`CROWBAR_DISPLAY_SOCKET`).
//!
//! The requests and replies themselves are `crowbar_actions::displays`.

use crate::displays::{DisplayError, PartialApply};
use crowbar_actions::displays::{
    self, ApplyStopped, DisplayMode, OutputDecision, OutputDraft, OutputInfo, OutputTrial,
};
use crowbar_actions::fulcrum::{FulcrumError, SOCKET_ENV};
use std::env;
use std::path::PathBuf;
use std::time::Duration;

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
    fn trial_output(&self, _name: &str, _mode: DisplayMode) -> Result<(OutputTrial, Duration), DisplayError> {
        Err(DisplayError::Unavailable("Display mode trials are unavailable.".into()))
    }
    fn decide_output(&self, _trial: &OutputTrial, _decision: OutputDecision) -> Result<(), DisplayError> {
        Err(DisplayError::Unavailable("Display mode trials are unavailable.".into()))
    }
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

    fn resolve_path(&self) -> Result<PathBuf, DisplayError> {
        if let Some(path) = &self.explicit_path {
            return Ok(path.clone());
        }
        env::var_os(SOCKET_ENV)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .ok_or_else(|| {
                DisplayError::Unavailable("Display controls are available on the CrowbarOS Fulcrum desktop.".into())
            })
    }
}

impl FulcrumControl for SocketFulcrumControl {
    fn fetch_outputs(&self) -> Result<Vec<OutputInfo>, DisplayError> {
        let path = self.resolve_path()?;
        displays::fetch_outputs(&path).map_err(into_display_error)
    }

    fn apply_outputs(&self, live: &[OutputInfo], drafts: &[OutputDraft]) -> Result<Vec<String>, PartialApply> {
        let path = self.resolve_path().map_err(|error| PartialApply {
            applied: Vec::new(),
            error,
        })?;
        displays::apply_outputs(&path, live, drafts).map_err(into_partial_apply)
    }

    fn trial_output(&self, name: &str, mode: DisplayMode) -> Result<(OutputTrial, Duration), DisplayError> {
        let trial = displays::trial_output(&self.resolve_path()?, name, mode).map_err(into_display_error)?;
        let remaining = displays::trial_remaining(&trial);
        Ok((trial, remaining))
    }

    fn decide_output(&self, trial: &OutputTrial, decision: OutputDecision) -> Result<(), DisplayError> {
        displays::decide_output(&self.resolve_path()?, trial, decision).map_err(into_display_error)
    }
}
