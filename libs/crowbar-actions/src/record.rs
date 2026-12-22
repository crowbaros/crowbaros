// SPDX-License-Identifier: MIT
//! The person's screen recording actions. The recorder service captures,
//! encodes and saves.

use crate::displays;
use crate::error::ActionError;
use crate::fulcrum::FulcrumBridge;
use crowbar_ipc::line::{LineError, read_bounded_line, write_json_line};
use crowbar_protocol::recorder::{
    MAX_LINE, Refusal, Reply, Request, START_ANSWER, Saved, State, Target, socket_for_caller,
};
use serde::{Deserialize, Serialize};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::Duration;

const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);
/// Longer than the recorder takes to do what it is asked, or to give up.
const CHANGE_TIMEOUT: Duration = Duration::from_secs(10);
/// The recorder answers a stop once the file is saved, however long it is.
const STOP_TIMEOUT: Duration = Duration::from_secs(660);

/// Typed arguments for `record start`. With no target it records the display,
/// when there is one alone.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecordStartArgs {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub region: Option<RecordRegion>,
    /// Whether the pointer is in the recording. It is when this is left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pointer: Option<bool>,
    /// Whether what the desktop plays is in the recording. It is when this is
    /// left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub desktop_sound: Option<bool>,
    /// Whether the microphone is in the recording. It is not when this is left
    /// out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub microphone: Option<bool>,
}

/// Part of a display, in its logical pixels from its top left corner.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecordRegion {
    pub display: String,
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

/// Typed arguments for `record stop` (none).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecordStopArgs {}

/// Typed arguments for `record status` (none).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecordStatusArgs {}

/// Typed arguments for `record pause` (none).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecordPauseArgs {}

/// Typed arguments for `record resume` (none).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecordResumeArgs {}

/// Typed arguments for `record discard` (none).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecordDiscardArgs {}

/// Typed answer returned by `record start`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecordStarted {
    pub target: Target,
}

fn target(args: &RecordStartArgs, fulcrum: &dyn FulcrumBridge) -> Result<Target, ActionError> {
    match (&args.display, &args.window, &args.region) {
        (Some(output), None, None) => Ok(Target::Display { output: output.clone() }),
        (None, Some(id), None) => Ok(Target::Window { id: id.clone() }),
        (None, None, Some(region)) => {
            if region.x < 0 || region.y < 0 || region.width <= 0 || region.height <= 0 {
                return Err(ActionError::invalid_input(
                    "A region starts at 0,0 or beyond and is at least one pixel each way.",
                ));
            }
            Ok(Target::Region {
                output: region.display.clone(),
                x: region.x,
                y: region.y,
                width: region.width,
                height: region.height,
            })
        }
        (None, None, None) => only_display(fulcrum),
        _ => Err(ActionError::invalid_input(
            "Choose one of a display, a window and a region.",
        )),
    }
}

fn only_display(fulcrum: &dyn FulcrumBridge) -> Result<Target, ActionError> {
    let mut names = displays::list_with(fulcrum)?
        .displays
        .into_iter()
        .map(|display| display.name);
    match (names.next(), names.next()) {
        (Some(output), None) => Ok(Target::Display { output }),
        (None, _) => Err(ActionError::unavailable("No display is connected.")),
        (Some(first), Some(second)) => {
            let names: Vec<_> = [first, second].into_iter().chain(names).collect();
            Err(ActionError::invalid_input(format!(
                "Choose what to record: a display ({}), a window from windows list, or a region.",
                names.join(", ")
            )))
        }
    }
}

/// Sends a request and reads the reply. A refusal can come before the request
/// is read, so it is looked for even when the request could not be sent.
fn exchange(socket: &Path, request: &Request, timeout: Duration) -> Result<Reply, LineError> {
    let mut stream = UnixStream::connect(socket).map_err(LineError::Connect)?;
    stream.set_read_timeout(Some(timeout)).map_err(LineError::Io)?;
    stream.set_write_timeout(Some(REQUEST_TIMEOUT)).map_err(LineError::Io)?;
    let sent = write_json_line(&mut stream, request);
    let line = read_bounded_line(&stream, MAX_LINE);
    if line.is_err() {
        sent?;
    }
    serde_json::from_str(&line?).map_err(LineError::Json)
}

fn ask(request: &Request, timeout: Duration) -> Result<Reply, ActionError> {
    let socket = socket_for_caller(crowbar_ipc::current_euid());
    let reply = exchange(&socket, request, timeout).map_err(|error| match error {
        LineError::Connect(_) | LineError::Io(_) | LineError::Incomplete => {
            ActionError::unavailable(format!("The screen recorder is unavailable: {error}."))
        }
        LineError::Oversized { .. } | LineError::Json(_) => {
            ActionError::io(format!("The screen recorder's reply could not be read: {error}."))
        }
    })?;
    match reply {
        Reply::Refused { refusal, message } => Err(match refusal {
            Refusal::AlreadyRecording | Refusal::NotRecording | Refusal::ForThread | Refusal::PersonStopped => {
                ActionError::conflict(message)
            }
            Refusal::NoTarget | Refusal::BadRequest => ActionError::invalid_input(message),
            Refusal::Thread | Refusal::NotAllowed => ActionError::permission_denied(message),
            Refusal::Locked | Refusal::LowDisk | Refusal::NoMicrophone | Refusal::Unavailable => {
                ActionError::unavailable(message)
            }
        }),
        other => Ok(other),
    }
}

fn unexpected() -> ActionError {
    ActionError::io("The screen recorder gave an unexpected reply.")
}

/// Starts a recording (`record start`), answering once it runs.
pub fn start_with(args: &RecordStartArgs, fulcrum: &dyn FulcrumBridge) -> Result<RecordStarted, ActionError> {
    let target = target(args, fulcrum)?;
    let start = Request::Start {
        target: target.clone(),
        pointer: args.pointer.unwrap_or(true),
        desktop_sound: args.desktop_sound.unwrap_or(true),
        microphone: args.microphone.unwrap_or(false),
    };
    match ask(&start, START_ANSWER)? {
        Reply::Started => Ok(RecordStarted { target }),
        _ => Err(unexpected()),
    }
}

/// Ends the recording (`record stop`), answering once its file is saved.
pub fn stop(_: &RecordStopArgs) -> Result<Saved, ActionError> {
    match ask(&Request::Stop { id: None }, STOP_TIMEOUT)? {
        Reply::Saved(saved) => Ok(saved),
        Reply::Discarded => Err(ActionError::conflict("The recording was moved to the Trash.")),
        _ => Err(unexpected()),
    }
}

/// Leaves out what comes until `record resume` (`record pause`).
pub fn pause(_: &RecordPauseArgs) -> Result<State, ActionError> {
    change(&Request::Pause { id: None })
}

/// Goes on with a paused recording (`record resume`).
pub fn resume(_: &RecordResumeArgs) -> Result<State, ActionError> {
    change(&Request::Resume { id: None })
}

fn change(request: &Request) -> Result<State, ActionError> {
    match ask(request, CHANGE_TIMEOUT)? {
        Reply::Changed => status(&RecordStatusArgs {}),
        _ => Err(unexpected()),
    }
}

/// Ends the recording and moves its file to the Trash (`record discard`).
pub fn discard(_: &RecordDiscardArgs) -> Result<(), ActionError> {
    match ask(&Request::Discard { id: None }, STOP_TIMEOUT)? {
        Reply::Discarded => Ok(()),
        Reply::Saved(saved) => Err(ActionError::conflict(format!(
            "The recording was saved before it could be discarded: {}",
            saved.path
        ))),
        _ => Err(unexpected()),
    }
}

/// Reads what the recorder is doing (`record status`).
pub fn status(_: &RecordStatusArgs) -> Result<State, ActionError> {
    match ask(&Request::Status, REQUEST_TIMEOUT)? {
        Reply::Status { status } => Ok(status),
        _ => Err(unexpected()),
    }
}
