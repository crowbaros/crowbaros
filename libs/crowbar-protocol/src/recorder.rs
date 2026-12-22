// SPDX-License-Identifier: MIT
//! The contract of the recorder service: what the shell, `crowbar record` and
//! later clients ask of it, and what it tells them of the one recording it runs.
//!
//! Each message is one JSON line of at most [`MAX_LINE`] bytes. A connection
//! carries one request. Every request gets one [`Reply`], except
//! [`Request::Subscribe`], which gets an [`Event`] on each change, beginning
//! with the current [`State`], until either end closes.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::time::Duration;

/// The socket for the shell's account.
pub const SURFACE_SOCKET: &str = "/run/crowbar-recorder/surface";
pub const SOCKET_ENV: &str = "CROWBAR_RECORDER_SOCKET";
const SOCKET_NAME: &str = "crowbar-recorder/socket";
pub const MAX_LINE: usize = 16 * 1024;
/// The longest the recorder looks for an encoder before it answers a start.
pub const START_LIMIT: Duration = Duration::from_secs(30);
/// How long a client waits for the answer to a start: longer than
/// [`START_LIMIT`], so no recording begins after its client gave up.
pub const START_ANSWER: Duration = Duration::from_secs(45);

/// The socket for the person's account.
pub fn socket_path(uid: u32) -> PathBuf {
    PathBuf::from(format!("/run/user/{uid}")).join(SOCKET_NAME)
}

/// The person's socket, or the one [`SOCKET_ENV`] names.
pub fn socket_for_caller(uid: u32) -> PathBuf {
    std::env::var_os(SOCKET_ENV)
        .filter(|value| !value.is_empty())
        .map_or_else(|| socket_path(uid), PathBuf::from)
}

/// What to record.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Target {
    /// A display, by its connector name.
    Display { output: String },
    /// Part of a display, in its logical coordinates.
    Region {
        output: String,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
    },
    /// A window, by the ID Fulcrum gives it.
    Window { id: String },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Request {
    /// Begin a recording. The reply comes once the first frame is in, or with
    /// the reason there is no recording.
    Start {
        target: Target,
        pointer: bool,
    },
    /// End the recording and save it. The reply comes once the file is saved.
    Stop,
    Status,
    Subscribe,
}

/// What the recorder is doing.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum State {
    #[default]
    Idle,
    /// A start is accepted and no frame is in yet.
    Starting { target: Target },
    /// `elapsed_ms` is the length recorded when this was sent.
    Recording { target: Target, elapsed_ms: u64 },
    /// Capture is over and the file is being finished.
    Saving,
}

impl State {
    /// Whether another recording would be refused.
    pub fn is_busy(&self) -> bool {
        *self != Self::Idle
    }
}

/// Why a recording ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Ending {
    /// Someone asked it to stop.
    Stopped,
    Locked,
    WindowClosed,
    DisplayRemoved,
    LowDisk,
    /// Capture or encoding failed. What was recorded until then is saved.
    Failed,
    /// The recorder itself went away, and its next run saved the file.
    Interrupted,
}

/// A recording that has its name in the person's folder.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Saved {
    pub path: String,
    pub ending: Ending,
}

/// Why a request was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Refusal {
    AlreadyRecording,
    NotRecording,
    Locked,
    /// The display or window is not there to record.
    NoTarget,
    LowDisk,
    /// A thread asked. Recording is the person's.
    Thread,
    /// The desktop or the encoder could not be reached.
    Unavailable,
    BadRequest,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "reply", rename_all = "snake_case")]
pub enum Reply {
    Started,
    Saved(Saved),
    Status {
        status: State,
    },
    /// `message` is a sentence for a person.
    Refused {
        refusal: Refusal,
        message: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum Event {
    State {
        status: State,
    },
    Saved(Saved),
    /// A recording ended with nothing saved.
    Lost {
        message: String,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    fn there_and_back<T: Serialize + for<'a> Deserialize<'a> + PartialEq + std::fmt::Debug>(value: &T) -> String {
        let line = serde_json::to_string(value).unwrap();
        assert_eq!(&serde_json::from_str::<T>(&line).unwrap(), value);
        line
    }

    #[test]
    fn requests_have_these_words() {
        let region = Target::Region {
            output: "DP-1".into(),
            x: 1,
            y: 2,
            width: 3,
            height: 4,
        };
        assert_eq!(
            there_and_back(&Request::Start {
                target: region,
                pointer: true
            }),
            r#"{"op":"start","target":{"kind":"region","output":"DP-1","x":1,"y":2,"width":3,"height":4},"pointer":true}"#
        );
        assert_eq!(there_and_back(&Request::Stop), r#"{"op":"stop"}"#);
        assert_eq!(there_and_back(&Request::Status), r#"{"op":"status"}"#);
        assert_eq!(there_and_back(&Request::Subscribe), r#"{"op":"subscribe"}"#);
    }

    #[test]
    fn replies_and_events_have_these_words() {
        let saved = Saved {
            path: "/home/p/Videos/Recordings/recording-20261221-120000.mp4".into(),
            ending: Ending::WindowClosed,
        };
        assert_eq!(
            there_and_back(&Reply::Saved(saved.clone())),
            r#"{"reply":"saved","path":"/home/p/Videos/Recordings/recording-20261221-120000.mp4","ending":"window_closed"}"#
        );
        there_and_back(&Event::Saved(saved));
        assert_eq!(
            there_and_back(&Event::State {
                status: State::Recording {
                    target: Target::Window { id: "0x2a".into() },
                    elapsed_ms: 1500
                }
            }),
            r#"{"event":"state","status":{"state":"recording","target":{"kind":"window","id":"0x2a"},"elapsed_ms":1500}}"#
        );
        assert_eq!(
            there_and_back(&Reply::Refused {
                refusal: Refusal::AlreadyRecording,
                message: "A recording is already running.".into()
            }),
            r#"{"reply":"refused","refusal":"already_recording","message":"A recording is already running."}"#
        );
    }

    #[test]
    fn only_idle_takes_a_start() {
        let target = Target::Display { output: "DP-1".into() };
        assert!(!State::Idle.is_busy());
        for state in [
            State::Starting { target: target.clone() },
            State::Recording { target, elapsed_ms: 0 },
            State::Saving,
        ] {
            assert!(state.is_busy(), "{state:?}");
        }
    }
}
