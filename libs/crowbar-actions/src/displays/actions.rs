// SPDX-License-Identifier: MIT
//! The `displays` actions: what they take, what they answer, and what they
//! refuse before Fulcrum hears of it.

use super::{
    DisplayMode, OutputDecision, OutputDraft, OutputInfo, OutputTrial, decide_output, fetch_outputs, layout,
    send_drafts, trial_output, trial_remaining,
};
use crate::error::ActionError;
use crate::fulcrum::{FulcrumBridge, FulcrumError};
use crate::settings_store::deserialize_some;
use serde::{Deserialize, Serialize};

/// Typed arguments for `displays list` (none).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DisplaysListArgs {}

/// One connected display as `displays list` answers it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Display {
    pub name: String,
    pub identity: String,
    pub width: i32,
    pub height: i32,
    /// In millihertz.
    pub refresh: i32,
    pub x: i32,
    pub y: i32,
    pub scale_percent: i64,
    pub logical_width: i32,
    pub logical_height: i32,
    pub modes: Vec<DisplayMode>,
}

impl From<OutputInfo> for Display {
    fn from(output: OutputInfo) -> Self {
        let (logical_width, logical_height) = layout::logical_size(output.width, output.height, output.scale);
        Self {
            name: output.name,
            identity: output.identity,
            width: output.width,
            height: output.height,
            refresh: output.refresh,
            x: output.x,
            y: output.y,
            scale_percent: layout::scale_percent(output.scale),
            logical_width,
            logical_height,
            modes: output.modes,
        }
    }
}

/// Typed answer returned by `displays list`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DisplayList {
    pub displays: Vec<Display>,
}

/// Typed arguments for `displays configure`. A field left out stays as it is.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DisplaysConfigureArgs {
    pub name: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_some"
    )]
    pub width: Option<i32>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_some"
    )]
    pub height: Option<i32>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_some"
    )]
    pub refresh: Option<i32>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_some"
    )]
    pub x: Option<i32>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_some"
    )]
    pub y: Option<i32>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_some"
    )]
    pub scale_percent: Option<i32>,
}

/// A mode on trial, which Fulcrum takes back unless `displays keep` names it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DisplayTrial {
    pub trial_id: String,
    pub expires_in_seconds: u64,
}

/// Typed answer returned by `displays configure`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DisplayConfigured {
    pub name: String,
    /// Whether Fulcrum was asked to save or try anything. A named scale always
    /// is, since that fixes a scale Fulcrum chose itself.
    pub changed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trial: Option<DisplayTrial>,
}

/// Typed arguments for `displays keep` and `displays revert`: the display and
/// the trial `displays configure` answered.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DisplayTrialArgs {
    pub name: String,
    pub trial_id: String,
}

/// Typed answer returned by `displays keep` and `displays revert`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DisplayDecided {
    pub name: String,
    /// Whether this call saved the mode.
    pub kept: bool,
}

fn refused(error: FulcrumError) -> ActionError {
    match error {
        FulcrumError::Rejected(message) => ActionError::conflict(message),
        other => other.into_action_error(),
    }
}

/// Lists the connected displays (`displays list`).
pub fn list_with(fulcrum: &dyn FulcrumBridge) -> Result<DisplayList, ActionError> {
    let displays = fetch_outputs(fulcrum).map_err(refused)?;
    Ok(DisplayList {
        displays: displays.into_iter().map(Display::from).collect(),
    })
}

/// Sets one display's mode, place, or scale (`displays configure`). A new
/// mode starts a trial. Anything else is saved at once.
pub fn configure_with(
    args: &DisplaysConfigureArgs,
    fulcrum: &dyn FulcrumBridge,
) -> Result<DisplayConfigured, ActionError> {
    let scale = args.validate()?;
    let live = fetch_outputs(fulcrum).map_err(refused)?;
    let index = live
        .iter()
        .position(|output| output.name == args.name)
        .ok_or_else(|| not_connected(&args.name, &live))?;
    let output = &live[index];
    let mode = args.mode(output)?;
    let configured = |changed, trial| DisplayConfigured {
        name: args.name.clone(),
        changed,
        trial,
    };
    let placed = args.x.is_some() || args.y.is_some();
    let current = OutputDraft::from_output(output);
    if mode != current.mode() {
        if placed || scale.is_some() {
            return Err(ActionError::invalid_input(
                "Change the mode on its own. Once it is kept, set the place or scale.",
            ));
        }
        let trial = trial_output(fulcrum, &args.name, mode).map_err(refused)?;
        let left = trial_remaining(&trial).as_nanos().div_ceil(1_000_000_000);
        return Ok(configured(
            true,
            Some(DisplayTrial {
                trial_id: trial.deadline_ns.to_string(),
                expires_in_seconds: u64::try_from(left).unwrap_or(u64::MAX),
            }),
        ));
    }
    let mut drafts: Vec<_> = live.iter().map(OutputDraft::from_output).collect();
    drafts[index] = OutputDraft {
        x: args.x.unwrap_or(output.x),
        y: args.y.unwrap_or(output.y),
        scale: scale.unwrap_or(output.scale),
        pin_scale: scale.is_some(),
        ..current
    };
    layout::check_places(&live, &drafts, placed.then_some(index)).map_err(ActionError::invalid_input)?;
    let applied = send_drafts(fulcrum, &live, &drafts).map_err(|stopped| refused(stopped.error))?;
    Ok(configured(!applied.is_empty(), None))
}

/// Saves the mode a display is trying (`displays keep`).
pub fn keep_with(args: &DisplayTrialArgs, fulcrum: &dyn FulcrumBridge) -> Result<DisplayDecided, ActionError> {
    decide(args, OutputDecision::Keep, fulcrum)
}

/// Puts back the mode a display had before its trial (`displays revert`).
pub fn revert_with(args: &DisplayTrialArgs, fulcrum: &dyn FulcrumBridge) -> Result<DisplayDecided, ActionError> {
    decide(args, OutputDecision::Revert, fulcrum)
}

fn decide(
    args: &DisplayTrialArgs,
    decision: OutputDecision,
    fulcrum: &dyn FulcrumBridge,
) -> Result<DisplayDecided, ActionError> {
    let deadline_ns = args
        .trial_id
        .parse()
        .ok()
        .filter(|deadline: &i64| *deadline > 0 && deadline.to_string() == args.trial_id);
    let (false, Some(deadline_ns)) = (args.name.is_empty(), deadline_ns) else {
        return Err(ActionError::invalid_input(
            "Give the display's name and the trial_id displays configure answered.",
        ));
    };
    let trial = OutputTrial {
        name: args.name.clone(),
        deadline_ns,
    };
    decide_output(fulcrum, &trial, decision).map_err(refused)?;
    Ok(DisplayDecided {
        name: trial.name,
        kept: decision == OutputDecision::Keep,
    })
}

fn not_connected(name: &str, live: &[OutputInfo]) -> ActionError {
    let connected: Vec<_> = live.iter().map(|output| output.name.as_str()).collect();
    ActionError::invalid_input(if connected.is_empty() {
        format!("No display is named {name:?}. None is connected.")
    } else {
        format!("No display is named {name:?}. Connected: {}.", connected.join(", "))
    })
}

impl DisplaysConfigureArgs {
    fn validate(&self) -> Result<Option<i32>, ActionError> {
        if self.name.is_empty() {
            return Err(ActionError::invalid_input("Name the display to configure."));
        }
        let fields = [
            self.width,
            self.height,
            self.refresh,
            self.x,
            self.y,
            self.scale_percent,
        ];
        if fields.iter().all(Option::is_none) {
            return Err(ActionError::invalid_input(
                "Provide at least one setting to change: width, height, refresh, x, y, or scale_percent.",
            ));
        }
        if self.width.is_some_and(|width| width < 1)
            || self.height.is_some_and(|height| height < 1)
            || self.refresh.is_some_and(|refresh| refresh < 0)
        {
            return Err(ActionError::invalid_input(
                "A mode's width and height are at least 1 and its refresh is not negative.",
            ));
        }
        let limit = -layout::PLACE_LIMIT..=layout::PLACE_LIMIT;
        if [self.x, self.y].iter().flatten().any(|at| !limit.contains(at)) {
            return Err(ActionError::invalid_input(format!(
                "A place is within {} pixels of the desktop's origin.",
                layout::PLACE_LIMIT
            )));
        }
        self.scale_percent
            .map(|percent| {
                layout::scale_from_percent(percent).ok_or_else(|| {
                    ActionError::invalid_input(format!(
                        "A scale is a percentage from 100 to 300 in steps of 5, not {percent}."
                    ))
                })
            })
            .transpose()
    }

    fn mode(&self, output: &OutputInfo) -> Result<DisplayMode, ActionError> {
        let current = OutputDraft::from_output(output).mode();
        if self.width.is_none() && self.height.is_none() && self.refresh.is_none() {
            return Ok(current);
        }
        let width = self.width.unwrap_or(current.width);
        let height = self.height.unwrap_or(current.height);
        let resized = (width, height) != (current.width, current.height);
        let refresh = self.refresh.or((!resized).then_some(current.refresh));
        output
            .modes
            .iter()
            .copied()
            .filter(|mode| (mode.width, mode.height) == (width, height))
            .filter(|mode| refresh.is_none_or(|refresh| mode.refresh == refresh))
            .max_by_key(|mode| mode.refresh)
            .ok_or_else(|| {
                let rate = refresh.map_or_else(String::new, |refresh| format!(" at {refresh} mHz"));
                ActionError::invalid_input(format!(
                    "{} has no mode {width}x{height}{rate}. displays list names the modes it has.",
                    output.name
                ))
            })
    }
}
