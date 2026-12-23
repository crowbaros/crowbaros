// SPDX-License-Identifier: MIT
//! The contract of the recorder service: what the shell, `crowbar record` and
//! later clients ask of it, and what it tells them of the one recording it runs.
//!
//! Each message is one JSON line of at most [`MAX_LINE`] bytes. A connection
//! carries one request. Every request gets one [`Reply`], except
//! [`Request::Subscribe`], which gets an [`Event`] on each change, beginning
//! with the current [`State`], until either end closes, [`Request::Camera`],
//! whose connection holds the camera, and [`Request::StartForThread`], which
//! gets a second one once the recording is over.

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
/// The longest a thread's recording may be, and how long it is unless the
/// thread asks for less or more.
pub const THREAD_LIMIT: Duration = Duration::from_secs(600);
pub const THREAD_USUAL: Duration = Duration::from_secs(120);
/// The longest the recorder waits for the program that still writes a file it
/// takes over from a run that was killed, and the longest it then takes to
/// write a recording again in the form that is saved.
pub const TAKE_OVER_LIMIT: Duration = Duration::from_secs(60);
pub const REWRITE_LIMIT: Duration = Duration::from_secs(600);
/// The longest it takes, however a recording ended, until its file has its name
/// or nobody works on it any more. It leaves time for a run to start.
pub const SAVE_LIMIT: Duration = Duration::from_secs(720);
/// The folder in a thread's own files that its recordings are in.
pub const THREAD_FOLDER: &str = "recordings";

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

/// A camera the machine has.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Camera {
    /// Names it as long as it stays plugged in where it is.
    pub id: String,
    pub name: String,
}

/// Where the camera's round picture is: the square around it, in whole logical
/// pixels from the top left of what is recorded, and how large that is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Bubble {
    pub x: i32,
    pub y: i32,
    pub side: i32,
    /// The width and height of what is recorded.
    pub of: [i32; 2],
}

/// The most pixels a [`Seen::Frame`] has each way.
pub const MAX_FRAME_SIDE: u32 = 720;

/// The bubble as the shell shows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Shown {
    pub bubble: Bubble,
    /// How many pixels the frames for the shell have each way, which is
    /// [`MAX_FRAME_SIDE`] at the most.
    pub pixels: u32,
}

/// What the shell says on the connection of a [`Request::Camera`], one line
/// each.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "shell", rename_all = "snake_case")]
pub enum Told {
    /// The bubble moved or changed its size.
    Shows(Shown),
    /// The sign is shown for the opening that [`Seen::Opening`] told of.
    Signed { opening: u64 },
}

/// The recording a camera is for.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "when", rename_all = "snake_case", deny_unknown_fields)]
pub enum Stage {
    /// One that the same shell starts next, of this target.
    Before { target: Target, pointer: bool },
    /// The one with this ID, which runs.
    During { id: u64 },
}

/// What the recorder says on the connection of a [`Request::Camera`], one
/// line each.
///
/// The sign that the camera is on is up from before it is opened until after
/// it is closed. So the recorder says [`Seen::Opening`] before every opening and
/// waits for [`Told::Signed`], and says [`Seen::Resting`], [`Seen::Lost`] and the end of the connection only
/// once the camera is closed. The shell shows the sign from when it asks for
/// the camera, or hears that it opens, until it hears one of those.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "camera", rename_all = "snake_case")]
pub enum Seen {
    /// The camera is opened once the shell says that its sign is up. One that it
    /// says so of nothing in time is lost and is not opened.
    Opening { opening: u64 },
    /// A frame follows the line: `side` rows of `side` pixels, each blue,
    /// green, red and one byte unused. It is mirrored, as the person expects
    /// of themselves. The recording is not.
    Frame { side: u32 },
    /// The camera is closed until the recording goes on.
    Resting,
    /// The camera went away or never came, and is closed. The connection stays, for the
    /// recording to say so, and no frame follows.
    Lost,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Request {
    /// Begin a recording. The reply comes once the first frame is in, or with
    /// the reason there is no recording.
    Start {
        target: Target,
        pointer: bool,
        /// Whether what the desktop plays is recorded.
        desktop_sound: bool,
        microphone: bool,
    },
    /// End the recording and save it. The reply comes once the file is saved.
    ///
    /// This and the requests after it are for the recording with this `id`, or
    /// without one for whichever runs.
    Stop {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<u64>,
    },
    /// End the recording and move its file to the Trash. When something else ended
    /// it first, the reply is [`Reply::Saved`], once the file is saved.
    Discard {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<u64>,
    },
    /// Leave out what comes until [`Request::Resume`]. No source is heard once
    /// the reply comes.
    Pause {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<u64>,
    },
    Resume {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<u64>,
    },
    /// Turn the microphone on or off. One that is lost is looked for again.
    Microphone {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<u64>,
        on: bool,
    },
    /// The cameras there are. For the shell alone, as is
    /// [`Request::Camera`].
    Cameras,
    /// Put the person in the recording. The camera is open only as long as
    /// this connection is, and the end of the connection is told once it is
    /// let go of. After [`Reply::Changed`] the recorder sends [`Seen`], and
    /// the shell sends [`Told`].
    Camera {
        camera: String,
        stage: Stage,
        shown: Shown,
    },
    Status,
    Subscribe,
    /// Whether a recording for a thread could begin now, and with a
    /// `microphone`, which one it would be. Lever asks before anyone is asked
    /// for anything.
    Prepare {
        microphone: bool,
    },
    /// Begin the recording Fulcrum gave this ticket for. Fulcrum tells the
    /// recorder whose it is and all that is in it. The first reply comes as
    /// for [`Request::Start`], and after [`Reply::Began`] a second one, once
    /// the recording is over.
    StartForThread {
        ticket: String,
    },
    /// End the recording this ticket began, and answer once it is saved.
    StopForThread {
        ticket: String,
    },
}

/// A microphone by what PipeWire knows it as. Two can have one name and one
/// description, and no two have one serial.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Microphone {
    pub serial: String,
    pub name: String,
    pub description: String,
}

/// How a source of sound or the camera fares in a recording.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    #[default]
    Off,
    /// It is recorded, except while the recording is paused.
    On,
    /// It is wanted, and it is missing or went away.
    Lost,
}

/// What the recorder is doing. An `id` names one recording, and no other until
/// the machine starts again.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum State {
    #[default]
    Idle,
    /// A start is accepted and no frame is in yet.
    Starting {
        id: u64,
        target: Target,
        /// The thread it is for, or nothing for the person's own.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        thread: Option<String>,
    },
    /// `elapsed_ms` is the length recorded when this was sent, without the time
    /// it was paused.
    Recording {
        id: u64,
        target: Target,
        elapsed_ms: u64,
        paused: bool,
        desktop_sound: Source,
        microphone: Source,
        #[serde(default)]
        camera: Source,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        thread: Option<String>,
    },
    /// Capture is over and the file is being finished.
    Saving,
}

impl State {
    /// The thread the recording is for, where it is not the person's own.
    pub fn thread(&self) -> Option<&str> {
        match self {
            Self::Starting { thread, .. } | Self::Recording { thread, .. } => thread.as_deref(),
            Self::Idle | Self::Saving => None,
        }
    }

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
    /// A thread's recording was as long as it was to be.
    TimeLimit,
    /// A share or YOLO mode that a thread's recording needed ended.
    ShareEnded,
    /// The turn of the thread it was for ended.
    TurnEnded,
    /// The person stopped a thread's recording.
    PersonStopped,
}

/// A recording that has its name in the person's folder.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Saved {
    pub path: String,
    /// The size of the finished file.
    pub bytes: u64,
    pub ending: Ending,
}

/// How a source of sound did in a thread's recording.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Heard {
    /// How much of the recording it was heard in.
    pub heard_ms: u64,
    /// Whether nothing it gave was loud enough to hear.
    pub silent: bool,
    /// Whether it was missing or went away before the end.
    pub lost: bool,
}

/// A thread's recording, in the thread's own files.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Made {
    pub path: String,
    pub ending: Ending,
    pub length_ms: u64,
    pub bytes: u64,
    /// Nothing where it was not to be recorded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub desktop_sound: Option<Heard>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub microphone: Option<Heard>,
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
    /// A thread asked for what is the person's, or a program that may be a
    /// thread's did.
    Thread,
    /// The ticket is not good, or what it stood for is not allowed any more.
    NotAllowed,
    /// There is no microphone, or none that can be told from another, or it is
    /// not the one that was named.
    NoMicrophone,
    /// The person ended a thread's recording before it began.
    PersonStopped,
    /// The recording is a thread's, which the person can stop, discard, and
    /// turn the microphone of off, and nothing else.
    ForThread,
    /// The desktop or the encoder could not be reached.
    Unavailable,
    BadRequest,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "reply", rename_all = "snake_case")]
pub enum Reply {
    Started,
    /// A recording for a thread has started, and this is the file it is to be.
    Began {
        path: String,
    },
    Saved(Saved),
    /// A recording for a thread could begin.
    Ready {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        microphone: Option<Microphone>,
    },
    /// A thread's recording is over.
    Made(Made),
    /// The recording is in the Trash.
    Discarded,
    /// A thread's recording is over, and it could not be saved or moved to the
    /// Trash. `message` says what there is of it.
    Unsaved {
        ending: Ending,
        message: String,
    },
    /// The recording is as it was asked to be.
    Changed,
    Cameras {
        cameras: Vec<Camera>,
    },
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

    const SHOWN: Shown = Shown {
        bubble: Bubble {
            x: 1,
            y: 2,
            side: 3,
            of: [4, 5],
        },
        pixels: 6,
    };

    #[test]
    fn what_is_said_while_a_camera_is_held_has_these_words() {
        assert_eq!(
            there_and_back(&SHOWN),
            r#"{"bubble":{"x":1,"y":2,"side":3,"of":[4,5]},"pixels":6}"#
        );
        assert_eq!(
            there_and_back(&Seen::Frame { side: 240 }),
            r#"{"camera":"frame","side":240}"#
        );
        assert_eq!(
            there_and_back(&Told::Shows(SHOWN)),
            r#"{"shell":"shows","bubble":{"x":1,"y":2,"side":3,"of":[4,5]},"pixels":6}"#
        );
        assert_eq!(
            there_and_back(&Told::Signed { opening: 7 }),
            r#"{"shell":"signed","opening":7}"#
        );
        assert_eq!(
            there_and_back(&Seen::Opening { opening: 7 }),
            r#"{"camera":"opening","opening":7}"#
        );
        assert_eq!(there_and_back(&Seen::Resting), r#"{"camera":"resting"}"#);
        assert_eq!(there_and_back(&Seen::Lost), r#"{"camera":"lost"}"#);
        let target = Target::Display { output: "DP-1".into() };
        assert_eq!(
            there_and_back(&Stage::Before { target, pointer: true }),
            r#"{"when":"before","target":{"kind":"display","output":"DP-1"},"pointer":true}"#
        );
        there_and_back(&Reply::Cameras {
            cameras: vec![Camera {
                id: "a".into(),
                name: "Lab Camera".into(),
            }],
        });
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
                pointer: true,
                desktop_sound: true,
                microphone: false,
            }),
            r#"{"op":"start","target":{"kind":"region","output":"DP-1","x":1,"y":2,"width":3,"height":4},"pointer":true,"desktop_sound":true,"microphone":false}"#
        );
        for (request, line) in [
            (Request::Stop { id: None }, r#"{"op":"stop"}"#),
            (Request::Stop { id: Some(7) }, r#"{"op":"stop","id":7}"#),
            (Request::Discard { id: Some(7) }, r#"{"op":"discard","id":7}"#),
            (Request::Pause { id: None }, r#"{"op":"pause"}"#),
            (Request::Resume { id: None }, r#"{"op":"resume"}"#),
            (
                Request::Microphone { id: None, on: true },
                r#"{"op":"microphone","on":true}"#,
            ),
            (Request::Cameras, r#"{"op":"cameras"}"#),
            (
                Request::Camera {
                    camera: "usb-0:1:1.0-0".into(),
                    stage: Stage::During { id: 7 },
                    shown: SHOWN,
                },
                r#"{"op":"camera","camera":"usb-0:1:1.0-0","stage":{"when":"during","id":7},"shown":{"bubble":{"x":1,"y":2,"side":3,"of":[4,5]},"pixels":6}}"#,
            ),
        ] {
            assert_eq!(there_and_back(&request), line);
        }
        assert_eq!(there_and_back(&Request::Status), r#"{"op":"status"}"#);
        assert_eq!(there_and_back(&Request::Subscribe), r#"{"op":"subscribe"}"#);
    }

    #[test]
    fn replies_and_events_have_these_words() {
        let saved = Saved {
            path: "/home/p/Videos/Recordings/recording-20261221-120000.mp4".into(),
            bytes: 1_500_000,
            ending: Ending::WindowClosed,
        };
        assert_eq!(
            there_and_back(&Reply::Saved(saved.clone())),
            r#"{"reply":"saved","path":"/home/p/Videos/Recordings/recording-20261221-120000.mp4","bytes":1500000,"ending":"window_closed"}"#
        );
        there_and_back(&Event::Saved(saved));
        assert_eq!(
            there_and_back(&Event::State {
                status: State::Recording {
                    id: 7,
                    target: Target::Window { id: "0x2a".into() },
                    elapsed_ms: 1500,
                    paused: false,
                    desktop_sound: Source::On,
                    microphone: Source::Lost,
                    camera: Source::On,
                    thread: None,
                }
            }),
            r#"{"event":"state","status":{"state":"recording","id":7,"target":{"kind":"window","id":"0x2a"},"elapsed_ms":1500,"paused":false,"desktop_sound":"on","microphone":"lost","camera":"on"}}"#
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
    fn a_threads_messages_have_these_words_and_carry_nothing_beside_the_ticket() {
        let ticket = || "0f".repeat(16);
        for (request, line) in [
            (
                Request::Prepare { microphone: true },
                r#"{"op":"prepare","microphone":true}"#.to_owned(),
            ),
            (
                Request::StartForThread { ticket: ticket() },
                format!(r#"{{"op":"start_for_thread","ticket":"{}"}}"#, ticket()),
            ),
            (
                Request::StopForThread { ticket: ticket() },
                format!(r#"{{"op":"stop_for_thread","ticket":"{}"}}"#, ticket()),
            ),
        ] {
            assert_eq!(there_and_back(&request), line);
        }
        for more in ["microphone", "camera", "thread", "seconds", "path"] {
            let line = format!(r#"{{"op":"start_for_thread","ticket":"{}","{more}":true}}"#, ticket());
            assert!(serde_json::from_str::<Request>(&line).is_err(), "{more}");
        }
        let made = Made {
            path: "/threads/t-0123456789ab/recordings/recording-20261221-120000.mp4".into(),
            ending: Ending::TimeLimit,
            length_ms: 1500,
            bytes: 10,
            desktop_sound: None,
            microphone: Some(Heard {
                heard_ms: 700,
                silent: false,
                lost: true,
            }),
        };
        assert_eq!(
            there_and_back(&Reply::Made(made)),
            r#"{"reply":"made","path":"/threads/t-0123456789ab/recordings/recording-20261221-120000.mp4","ending":"time_limit","length_ms":1500,"bytes":10,"microphone":{"heard_ms":700,"silent":false,"lost":true}}"#
        );
        let microphone = Some(Microphone {
            serial: "58".into(),
            name: "alsa_input.desk".into(),
            description: "Desk Microphone".into(),
        });
        there_and_back(&Reply::Ready { microphone });
        assert_eq!(
            there_and_back(&Reply::Ready { microphone: None }),
            r#"{"reply":"ready"}"#
        );
        let own = State::Starting {
            id: 1,
            target: Target::Window { id: "0x2a".into() },
            thread: Some("t-0123456789ab".into()),
        };
        assert_eq!(own.thread(), Some("t-0123456789ab"));
        assert!(there_and_back(&own).contains(r#""thread":"t-0123456789ab""#));
    }

    #[test]
    fn only_idle_takes_a_start() {
        let target = Target::Display { output: "DP-1".into() };
        assert!(!State::Idle.is_busy());
        for state in [
            State::Starting {
                id: 1,
                target: target.clone(),
                thread: None,
            },
            State::Recording {
                id: 1,
                target,
                elapsed_ms: 0,
                paused: false,
                desktop_sound: Source::Off,
                microphone: Source::Off,
                camera: Source::Off,
                thread: Some("t-0123456789ab".into()),
            },
            State::Saving,
        ] {
            assert!(state.is_busy(), "{state:?}");
        }
    }
}
