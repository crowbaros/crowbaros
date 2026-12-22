// SPDX-License-Identifier: MIT
//! OS port for the displays Fulcrum reports and configures.
//!
//! Every read and change goes through `crowbar_actions::displays`, which the
//! `displays` actions share.

use crate::displays::{DisplayError, PartialApply};
use crowbar_actions::displays::{
    self, ApplyStopped, DisplayMode, OutputDecision, OutputDraft, OutputInfo, OutputTrial,
};
use crowbar_actions::fulcrum::{FulcrumError, SocketFulcrumBridge};
#[cfg(test)]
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
        FulcrumError::NotConfigured(_) => {
            DisplayError::Unavailable("Display controls are available on the CrowbarOS Fulcrum desktop.".into())
        }
        FulcrumError::Unavailable(msg) => DisplayError::Unavailable(msg),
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

/// Fulcrum's displays, over its settings bridge.
#[derive(Debug, Clone)]
pub(crate) struct SocketFulcrumControl {
    bridge: SocketFulcrumBridge,
}

impl SocketFulcrumControl {
    pub(crate) fn from_env() -> Self {
        Self {
            bridge: SocketFulcrumBridge::from_env(),
        }
    }

    #[cfg(test)]
    pub(crate) fn at(path: impl Into<PathBuf>) -> Self {
        Self {
            bridge: SocketFulcrumBridge::at(path),
        }
    }
}

impl FulcrumControl for SocketFulcrumControl {
    fn fetch_outputs(&self) -> Result<Vec<OutputInfo>, DisplayError> {
        displays::fetch_outputs(&self.bridge).map_err(into_display_error)
    }

    fn apply_outputs(&self, live: &[OutputInfo], drafts: &[OutputDraft]) -> Result<Vec<String>, PartialApply> {
        displays::apply_outputs(&self.bridge, live, drafts).map_err(into_partial_apply)
    }

    fn trial_output(&self, name: &str, mode: DisplayMode) -> Result<(OutputTrial, Duration), DisplayError> {
        let trial = displays::trial_output(&self.bridge, name, mode).map_err(into_display_error)?;
        let remaining = displays::trial_remaining(&trial);
        Ok((trial, remaining))
    }

    fn decide_output(&self, trial: &OutputTrial, decision: OutputDecision) -> Result<(), DisplayError> {
        displays::decide_output(&self.bridge, trial, decision).map_err(into_display_error)
    }
}
