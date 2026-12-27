// SPDX-License-Identifier: MIT
//! Actions on windows and workspaces: `windows list`,
//! `workspaces show`, `windows move`, `windows focus`, `windows close`,
//! `windows minimize`, and `windows unminimize`.
//!
//! Each action is one request on Fulcrum's `crowbar_windows_v1` Wayland
//! protocol. The call goes through one of two doors:
//!
//! - **A thread's**: when `CROWBAR_THREAD_ID` is non-empty, the call is that
//!   thread's, and goes to the thread's own Wayland socket in
//!   `WAYLAND_DISPLAY`. It never falls back to the person's door.
//! - **The person's**: otherwise, the call goes to `CROWBAR_ACTIONS_SOCKET`, or
//!   to Fulcrum's person's actions socket at `/run/crowbar-apps/actions`.
//!
//! Arranging needs no share. Fulcrum refuses every action while the desktop is
//! locked, and refuses a thread's action that would move the person's keyboard
//! while they type.

mod arrange;
mod client;
mod door;
pub mod placement;
#[cfg(test)]
mod tests;

use std::ffi::OsString;

use crowbar_protocol::launcher::ActivationToken;
use fulcrum_wire::protocol::crowbar_windows_v1::crowbar_windows_op_v1;
use serde::{Deserialize, Serialize};

use crate::error::ActionError;

pub(crate) use arrange::{WindowsFocusRequest, WindowsMoveRequest, WorkspacesShowRequest};
pub use client::{IdleInhibitor, SocketWindows};
pub use door::{DEFAULT_ACTIONS_SOCKET, Door, ENV_ACTIONS_SOCKET, resolve_door};

/// The lowest workspace number.
pub const MIN_WORKSPACE: u32 = 1;
/// The highest workspace number.
pub const MAX_WORKSPACE: u32 = 9;
/// The most hex digits a window ID carries after `0x`.
pub const MAX_WINDOW_ID_DIGITS: usize = 16;
/// The JSON Schema pattern a window ID matches.
pub const WINDOW_ID_PATTERN: &str = "^0x[0-9a-f]{1,16}$";

/// Typed arguments for `windows list` (none).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WindowsListArgs {}

/// Typed arguments for `workspaces show`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkspacesShowArgs {
    pub workspace: u32,
}

/// Typed arguments for `windows move`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WindowsMoveArgs {
    pub window: String,
    pub workspace: u32,
}

/// Typed arguments for `windows focus`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WindowsFocusArgs {
    pub window: String,
}

/// Typed arguments for `windows close`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WindowsCloseArgs {
    pub window: String,
}

/// Typed arguments for `windows minimize`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WindowsMinimizeArgs {
    pub window: String,
}

/// Typed arguments for `windows unminimize`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WindowsUnminimizeArgs {
    pub window: String,
}

/// The workspace Fulcrum gives a window in its thread's Agent's workspace,
/// which is none of the person's nine: [`crowbar_protocol::lever::AGENT_WORKSPACE`],
/// as the type [`WindowInfo`] gives a workspace in.
pub const AGENT_WORKSPACE: u32 = {
    assert!(crowbar_protocol::lever::AGENT_WORKSPACE >= 0);
    crowbar_protocol::lever::AGENT_WORKSPACE.cast_unsigned()
};

/// One window, as the desktop context gives it: never what it holds.
/// `workspace` is 1 to 9, or [`AGENT_WORKSPACE`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WindowInfo {
    pub id: String,
    pub app_id: String,
    pub title: String,
    pub workspace: u32,
    pub display: Option<String>,
    pub focused: bool,
    pub minimized: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub geometry: Option<WindowGeometry>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlacementState {
    Floating,
    Snapped,
    Maximized,
    Fullscreen,
    Minimized,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WindowGeometry {
    pub state: PlacementState,
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub usable_width: i32,
    pub usable_height: i32,
    pub x_bp: u16,
    pub y_bp: u16,
    pub width_bp: u16,
    pub height_bp: u16,
}

/// Typed answer returned by `windows list`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WindowList {
    /// The workspace that shows.
    pub workspace: u32,
    pub windows: Vec<WindowInfo>,
}

/// Typed answer returned by `workspaces show`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkspaceShown {
    pub workspace: u32,
    pub shown: bool,
}

/// Typed answer returned by `windows move`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WindowMoved {
    pub window: String,
    pub workspace: u32,
    pub moved: bool,
}

/// Typed answer returned by `windows focus`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WindowFocused {
    pub window: String,
    pub focused: bool,
}

/// Typed answer returned by `windows close`: whether the window closed, and
/// if not, the dialog its app opened, if it opened one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WindowCloseAnswer {
    pub window: String,
    pub closed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dialog: Option<String>,
}

/// Typed answer returned by `windows minimize`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WindowMinimized {
    pub window: String,
    pub minimized: bool,
}

/// Typed answer returned by `windows unminimize`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WindowUnminimized {
    pub window: String,
    pub unminimized: bool,
}

/// What became of a window Fulcrum asked to close.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CloseOutcome {
    Closed,
    StillOpen { dialog: Option<String> },
}

/// Checks a workspace number is 1 to 9.
pub fn validate_workspace(workspace: u32) -> Result<(), ActionError> {
    if (MIN_WORKSPACE..=MAX_WORKSPACE).contains(&workspace) {
        Ok(())
    } else {
        Err(ActionError::invalid_input(format!(
            "Invalid workspace {workspace}: workspaces are numbered {MIN_WORKSPACE} to {MAX_WORKSPACE}."
        )))
    }
}

/// Checks a window ID is `0x` and 1 to 16 lowercase hex digits, as the desktop
/// context gives it.
pub fn validate_window_id(window: &str) -> Result<(), ActionError> {
    let ok = window.strip_prefix("0x").is_some_and(|hex| {
        (1..=MAX_WINDOW_ID_DIGITS).contains(&hex.len())
            && hex.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    });
    if ok {
        Ok(())
    } else {
        Err(ActionError::invalid_input(format!(
            "Invalid window ID '{window}': expected 0x and 1 to {MAX_WINDOW_ID_DIGITS} lowercase hex digits, as 'windows list' gives it."
        )))
    }
}

/// One action that changes where windows are.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WindowOp {
    ArrangeAgentWorkspace {
        action: crowbar_protocol::lever::WorkspaceAction,
        window: Option<String>,
        expected: crowbar_protocol::lever::WorkspaceExpectation,
    },
    ShowWorkspace {
        workspace: u32,
    },
    MoveWindow {
        window: String,
        workspace: u32,
    },
    FocusWindow {
        window: String,
    },
    /// Brings a window to the person as the answer to their launch, and
    /// spends the launch's token.
    ActivateWindow {
        window: String,
        token: String,
    },
    MinimizeWindow {
        window: String,
    },
    UnminimizeWindow {
        window: String,
    },
    /// A thread is about to start an app: for a while, a window of the
    /// person's apps that maps while they type does not take their keyboard.
    StartingApp,
}

/// Fulcrum's refusal: one of `crowbar_windows_op_v1`'s reasons and a message
/// for a person to read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refusal {
    pub reason: u32,
    pub message: String,
}

/// Fulcrum's answer to one request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Answer<T> {
    Done(T),
    Refused(Refusal),
}

/// Port to Fulcrum's `crowbar_windows_v1`. A transport failure is an
/// [`ActionError`]; Fulcrum's refusal is an [`Answer::Refused`].
pub trait WindowsPort {
    fn list(&self) -> Result<Answer<WindowList>, ActionError>;
    fn perform(&self, op: &WindowOp) -> Result<Answer<()>, ActionError>;
    fn close(&self, window: &str) -> Result<Answer<CloseOutcome>, ActionError>;
}

/// Maps Fulcrum's refusal to an action error, keeping Fulcrum's message.
pub fn refusal_error(refusal: Refusal) -> ActionError {
    let Refusal { reason, message } = refusal;
    let message = if message.trim().is_empty() {
        match reason {
            crowbar_windows_op_v1::reason::LOCKED => "The desktop is locked.".to_string(),
            crowbar_windows_op_v1::reason::TYPING => {
                "The person is typing, and this would move their keyboard.".to_string()
            }
            crowbar_windows_op_v1::reason::NOT_FOUND => "No such window.".to_string(),
            crowbar_windows_op_v1::reason::INVALID_REQUEST => "Fulcrum refused a malformed request.".to_string(),
            other => format!("Fulcrum refused the action (reason {other})."),
        }
    } else {
        message
    };
    match reason {
        crowbar_windows_op_v1::reason::LOCKED => ActionError::unavailable(message),
        crowbar_windows_op_v1::reason::TYPING => ActionError::conflict(message),
        crowbar_windows_op_v1::reason::NOT_FOUND | crowbar_windows_op_v1::reason::INVALID_REQUEST => {
            ActionError::invalid_input(message)
        }
        _ => ActionError::internal(message),
    }
}

fn settle<T>(answer: Answer<T>) -> Result<T, ActionError> {
    match answer {
        Answer::Done(value) => Ok(value),
        Answer::Refused(refusal) => Err(refusal_error(refusal)),
    }
}

/// `windows list`: every window's ID, app, title, workspace, display, whether
/// it has the keyboard, and whether it is minimized, and the workspace that
/// shows.
pub fn list(port: &dyn WindowsPort) -> Result<WindowList, ActionError> {
    settle(port.list()?)
}

/// `workspaces show`: shows a workspace.
pub fn show_workspace(port: &dyn WindowsPort, args: &WorkspacesShowArgs) -> Result<WorkspaceShown, ActionError> {
    WorkspacesShowRequest {
        workspace: args.workspace,
        expected: None,
    }
    .run(port)
}

impl WorkspacesShowRequest {
    pub(crate) fn run(self, port: &dyn WindowsPort) -> Result<WorkspaceShown, ActionError> {
        validate_workspace(self.workspace)?;
        let op = WindowOp::ShowWorkspace {
            workspace: self.workspace,
        };
        settle(port.perform(&arrange::checked(op, self.expected)?)?)?;
        Ok(WorkspaceShown {
            workspace: self.workspace,
            shown: true,
        })
    }
}

/// `windows move`: moves a window to a workspace. The workspace that shows
/// does not change.
pub fn move_window(port: &dyn WindowsPort, args: &WindowsMoveArgs) -> Result<WindowMoved, ActionError> {
    WindowsMoveRequest {
        window: args.window.clone(),
        workspace: args.workspace,
        expected: None,
    }
    .run(port)
}

impl WindowsMoveRequest {
    pub(crate) fn run(self, port: &dyn WindowsPort) -> Result<WindowMoved, ActionError> {
        validate_window_id(&self.window)?;
        validate_workspace(self.workspace)?;
        let op = WindowOp::MoveWindow {
            window: self.window.clone(),
            workspace: self.workspace,
        };
        settle(port.perform(&arrange::checked(op, self.expected)?)?)?;
        Ok(WindowMoved {
            window: self.window,
            workspace: self.workspace,
            moved: true,
        })
    }
}

/// `windows focus`: shows a window's workspace, unminimizes it if minimized,
/// raises it, and gives it the keyboard.
pub fn focus_window(port: &dyn WindowsPort, args: &WindowsFocusArgs) -> Result<WindowFocused, ActionError> {
    WindowsFocusRequest {
        window: args.window.clone(),
        expected: None,
    }
    .run(port)
}

impl WindowsFocusRequest {
    pub(crate) fn run(self, port: &dyn WindowsPort) -> Result<WindowFocused, ActionError> {
        validate_window_id(&self.window)?;
        let op = WindowOp::FocusWindow {
            window: self.window.clone(),
        };
        settle(port.perform(&arrange::checked(op, self.expected)?)?)?;
        Ok(WindowFocused {
            window: self.window,
            focused: true,
        })
    }
}

fn app_window<'a>(listed: &'a WindowList, app_id: &str) -> Option<&'a WindowInfo> {
    let mut windows = listed.windows.iter().filter(|w| w.app_id.eq_ignore_ascii_case(app_id));
    windows
        .clone()
        .find(|w| w.workspace != AGENT_WORKSPACE)
        .or_else(|| windows.next())
}

/// Shows the person the app that already runs, after a second start handed it
/// over. `token` is the start's `XDG_ACTIVATION_TOKEN`, which a launch from
/// the shell carries: Fulcrum spends it to bring the window to the person.
/// With no token, or one Fulcrum does not take, the window is focused where
/// it is.
pub fn show_running_app(
    port: &dyn WindowsPort,
    app_id: &str,
    token: Option<OsString>,
) -> Result<Option<WindowFocused>, ActionError> {
    let listed = list(port)?;
    let Some(target) = app_window(&listed, app_id) else {
        return Ok(None);
    };
    let window = target.id.clone();
    if let Some(token) = token.and_then(|token| token.into_string().ok())
        && ActivationToken::try_from(token.clone()).is_ok()
        && let Ok(Answer::Done(())) = port.perform(&WindowOp::ActivateWindow {
            window: window.clone(),
            token,
        })
    {
        return Ok(Some(WindowFocused { window, focused: true }));
    }
    focus_window(port, &WindowsFocusArgs { window }).map(Some)
}

/// `windows close`: asks a window to close, as its own close would, and
/// says whether it closed. The app may ask the person first, or refuse.
pub fn close_window(port: &dyn WindowsPort, args: &WindowsCloseArgs) -> Result<WindowCloseAnswer, ActionError> {
    validate_window_id(&args.window)?;
    let (closed, dialog) = match settle(port.close(&args.window)?)? {
        CloseOutcome::Closed => (true, None),
        CloseOutcome::StillOpen { dialog } => (false, dialog),
    };
    Ok(WindowCloseAnswer {
        window: args.window.clone(),
        closed,
        dialog,
    })
}

/// `windows minimize`: hides a window in place on its workspace.
pub fn minimize_window(port: &dyn WindowsPort, args: &WindowsMinimizeArgs) -> Result<WindowMinimized, ActionError> {
    validate_window_id(&args.window)?;
    settle(port.perform(&WindowOp::MinimizeWindow {
        window: args.window.clone(),
    })?)?;
    Ok(WindowMinimized {
        window: args.window.clone(),
        minimized: true,
    })
}

/// `windows unminimize`: restores a minimized window in place on its workspace
/// without switching workspaces or moving the keyboard.
pub fn unminimize_window(
    port: &dyn WindowsPort,
    args: &WindowsUnminimizeArgs,
) -> Result<WindowUnminimized, ActionError> {
    validate_window_id(&args.window)?;
    settle(port.perform(&WindowOp::UnminimizeWindow {
        window: args.window.clone(),
    })?)?;
    Ok(WindowUnminimized {
        window: args.window.clone(),
        unminimized: true,
    })
}
