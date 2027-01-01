// SPDX-License-Identifier: MIT
use serde::Serialize;

use super::state::AgentState;
use super::types::{ControlBounds, ListSnapshot};

/// Snapshot exposed on the shell's own `crowbar-shell`-only control socket for
/// desktop checks to inspect drawer and mark state without touching logs.
#[derive(Clone, Debug, Default, Serialize)]
pub(crate) struct AgentViewSnapshot {
    pub(crate) drawer_up: bool,
    /// The display the drawer is on. None while the surface is a window.
    pub(crate) drawer_output: Option<String>,
    /// The surface is up as a window of its own, not as the drawer. Its
    /// controls are then placed from the window's corner, not the display's.
    pub(crate) popped_out: bool,
    pub(crate) mark_overlay: bool,
    pub(crate) mark_overlay_output: Option<String>,
    /// Bounds of the stop control on the Agent mark (bar or fullscreen overlay),
    /// in the display's logical pixels, when shown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) mark_stop: Option<ControlBounds>,
    /// Bounds of YOLO mode's state on the mark, which turns it off, when
    /// shown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) mark_yolo: Option<ControlBounds>,
    /// The list open above the message box, if one is.
    pub(crate) list: Option<ListSnapshot>,
    /// What the message box holds.
    pub(crate) draft: String,
    /// The drawer's controls in view as it last drew.
    pub(crate) controls: Vec<ControlBounds>,
    /// How many of `controls`, from the first, are behind an open menu or
    /// panel that takes every press on the drawer.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) behind: Option<usize>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) projects: Vec<crowbar_protocol::lever::ProjectSummary>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) inspected_project: Option<String>,
    pub(crate) state: AgentState,
}
