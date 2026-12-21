// SPDX-License-Identifier: MIT
//! The connected displays: the `displays` actions, and the client of the
//! display messages on Fulcrum's settings bridge that they share with Studio
//! Settings' Displays page.

#[cfg(test)]
mod action_tests;
mod actions;
mod layout;
#[cfg(test)]
mod tests;

pub use actions::{
    Display, DisplayConfigured, DisplayDecided, DisplayList, DisplayTrial, DisplayTrialArgs, DisplaysConfigureArgs,
    DisplaysListArgs, configure_with, keep_with, list_with, revert_with,
};
pub use layout::{MAX_SCALE, MIN_SCALE, PLACE_LIMIT, SCALE_STEP, logical_size, scale_from_percent, scale_percent};

use crate::fulcrum::{FulcrumBridge, FulcrumError};
use crowbar_protocol::settings_bridge::{ConfigureOutput, Outputs, Reply, ReplyKind, Request, TrialOutput};
pub use crowbar_protocol::settings_bridge::{DisplayMode, OutputInfo, OutputTrial};
use serde_json::{Value, json};
use std::time::Duration;

/// The mode, place, and scale a caller wants a display to have.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutputDraft {
    pub width: i32,
    pub height: i32,
    pub refresh: i32,
    pub x: i32,
    pub y: i32,
    pub scale: i32,
    /// Choose this scale explicitly even when it matches the automatic scale.
    pub pin_scale: bool,
}

impl OutputDraft {
    /// A draft that asks for what `output` already has.
    pub fn from_output(output: &OutputInfo) -> Self {
        Self {
            width: output.width,
            height: output.height,
            refresh: output.refresh,
            x: output.x,
            y: output.y,
            scale: output.scale,
            pin_scale: false,
        }
    }

    /// Whether the current output satisfies this draft without a request.
    pub fn matches_output(&self, output: &OutputInfo) -> bool {
        self.width == output.width
            && self.height == output.height
            && self.refresh == output.refresh
            && self.x == output.x
            && self.y == output.y
            && self.scale == output.scale
            && !self.pin_scale
    }

    /// Whether this draft puts `output` somewhere else.
    pub fn moves(&self, output: &OutputInfo) -> bool {
        (self.x, self.y) != (output.x, output.y)
    }

    /// This draft's changes from `before`, made again on `now`: each of the
    /// mode, the place, and the scale this draft changed is taken from it,
    /// and the rest from `now`.
    pub fn carried_onto(&self, before: &OutputInfo, now: &OutputInfo) -> Self {
        let mut carried = Self::from_output(now);
        if self.width != before.width || self.height != before.height || self.refresh != before.refresh {
            (carried.width, carried.height, carried.refresh) = (self.width, self.height, self.refresh);
        }
        if self.x != before.x || self.y != before.y {
            (carried.x, carried.y) = (self.x, self.y);
        }
        if self.pin_scale || self.scale != before.scale {
            carried.scale = self.scale;
            carried.pin_scale = self.pin_scale;
        }
        carried
    }

    /// The mode this draft asks for.
    pub fn mode(&self) -> DisplayMode {
        DisplayMode {
            width: self.width,
            height: self.height,
            refresh: self.refresh,
        }
    }

    /// The `configure_output` request that brings `live` to this draft, naming
    /// a changed mode or place as a whole and any changed or pinned scale.
    /// None when no request is needed.
    pub fn to_configure_request(&self, live: &OutputInfo) -> Option<Value> {
        if self.matches_output(live) {
            return None;
        }
        let mode_differs = self.width != live.width || self.height != live.height || self.refresh != live.refresh;
        let place_differs = self.moves(live);
        let set_scale = self.pin_scale || self.scale != live.scale;
        Some(json!(Request::ConfigureOutput(ConfigureOutput {
            name: live.name.clone(),
            width: mode_differs.then_some(i64::from(self.width)),
            height: mode_differs.then_some(i64::from(self.height)),
            refresh: mode_differs.then_some(i64::from(self.refresh)),
            x: place_differs.then_some(i64::from(self.x)),
            y: place_differs.then_some(i64::from(self.y)),
            scale: set_scale.then_some(i64::from(self.scale)),
        })))
    }
}

/// The `outputs` request, which asks Fulcrum for the connected displays.
pub fn outputs_request() -> Value {
    json!(Request::Outputs)
}

/// Reads the displays out of Fulcrum's reply to an `outputs` request.
pub fn parse_outputs_reply(reply: Value) -> Result<Vec<OutputInfo>, FulcrumError> {
    if ReplyKind::of(&reply) != Some(ReplyKind::Outputs) {
        return Err(FulcrumError::Failed("Unexpected reply when reading displays.".into()));
    }
    let Outputs { outputs } = serde_json::from_value(reply)
        .map_err(|e| FulcrumError::Failed(format!("Could not parse display list: {e}")))?;
    Ok(outputs)
}

/// Asks Fulcrum for the connected displays.
pub fn fetch_outputs(fulcrum: &dyn FulcrumBridge) -> Result<Vec<OutputInfo>, FulcrumError> {
    parse_outputs_reply(fulcrum.exchange_displays(&outputs_request())?)
}

/// Shows a mode until Fulcrum's deadline without saving it to the layout.
pub fn trial_output(fulcrum: &dyn FulcrumBridge, name: &str, mode: DisplayMode) -> Result<OutputTrial, FulcrumError> {
    let request = Request::TrialOutput(TrialOutput {
        name: name.to_owned(),
        width: i64::from(mode.width),
        height: i64::from(mode.height),
        refresh: i64::from(mode.refresh),
    });
    let reply = fulcrum.exchange_displays(&json!(request))?;
    match serde_json::from_value(reply) {
        Ok(Reply::OutputTrial(trial)) if trial.name == name && trial.deadline_ns > 0 => Ok(trial),
        _ => Err(FulcrumError::Failed(
            "Missing or invalid display trial deadline.".into(),
        )),
    }
}

/// Time left on the same monotonic clock Fulcrum used to start the trial.
pub fn trial_remaining(trial: &OutputTrial) -> Duration {
    let now = rustix::time::clock_gettime(rustix::time::ClockId::Monotonic);
    let deadline = Duration::from_nanos(u64::try_from(trial.deadline_ns).unwrap_or_default());
    deadline.saturating_sub(Duration::try_from(now).unwrap_or(Duration::MAX))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputDecision {
    Keep,
    Revert,
}

/// Keeps or cancels the exact display trial Fulcrum acknowledged.
pub fn decide_output(
    fulcrum: &dyn FulcrumBridge,
    trial: &OutputTrial,
    decision: OutputDecision,
) -> Result<(), FulcrumError> {
    let request = match decision {
        OutputDecision::Keep => Request::ConfirmOutput(trial.clone()),
        OutputDecision::Revert => Request::RevertOutput(trial.clone()),
    };
    acknowledge(fulcrum, &json!(request), &trial.name)
}

fn acknowledge(fulcrum: &dyn FulcrumBridge, request: &Value, name: &str) -> Result<(), FulcrumError> {
    let reply = fulcrum.exchange_displays(request)?;
    if ReplyKind::of(&reply) == Some(ReplyKind::Ok) {
        Ok(())
    } else {
        Err(FulcrumError::Failed(format!(
            "Unexpected reply while configuring {name}."
        )))
    }
}

/// Why [`apply_outputs`] stopped: the names of the displays it configured
/// before the request that failed, and how that request failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApplyStopped {
    pub applied: Vec<String>,
    pub error: FulcrumError,
}

/// Brings `live` to `drafts`, paired in order, with one `configure_output`
/// request for each display whose draft differs from it. Sends nothing when a
/// draft would put its display over another or a display farther past
/// [`PLACE_LIMIT`], and stops at the first request that fails. Returns the
/// names of the displays it configured.
pub fn apply_outputs(
    fulcrum: &dyn FulcrumBridge,
    live: &[OutputInfo],
    drafts: &[OutputDraft],
) -> Result<Vec<String>, ApplyStopped> {
    layout::check_places(live, drafts, None).map_err(|message| ApplyStopped {
        applied: Vec::new(),
        error: FulcrumError::Rejected(message),
    })?;
    send_drafts(fulcrum, live, drafts)
}

fn send_drafts(
    fulcrum: &dyn FulcrumBridge,
    live: &[OutputInfo],
    drafts: &[OutputDraft],
) -> Result<Vec<String>, ApplyStopped> {
    let mut applied = Vec::new();
    for (output, draft) in live.iter().zip(drafts.iter()) {
        if let Some(request) = draft.to_configure_request(output) {
            if let Err(error) = acknowledge(fulcrum, &request, &output.name) {
                return Err(ApplyStopped { applied, error });
            }
            applied.push(output.name.clone());
        }
    }
    Ok(applied)
}
