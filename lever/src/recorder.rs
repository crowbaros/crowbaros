//! One recording for a thread, from Lever's side: it asks Fulcrum on the
//! thread's own socket, takes the ticket to the recorder, and holds on to
//! both until the recording is over. Fulcrum decides, and tells the recorder
//! what to record. Lever only carries the ticket.
//!
//! [`run`] blocks, so it has a thread of its own.

use crate::wayland::{DISPLAY_ID, RawWayland, WireError};
use crowbar_fs::capture::Kind;
use crowbar_ipc::line::{line_exchange_with_timeouts, read_buffered_bounded_bytes, write_json_line};
use crowbar_protocol::recorder::{self, Ending, Made, Microphone, Refusal, Reply, Request};
use fulcrum_wire::protocol::crowbar_agent_v1::{
    crowbar_agent_ops_v1 as ops,
    crowbar_agent_recording_v1::{self as recording, missing, reason},
};
use fulcrum_wire::protocol::wayland::wl_display;
use fulcrum_wire::{ArgReader, NewId};
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use std::io::{BufRead, BufReader};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::{Duration, Instant};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
/// How long the recorder has to answer what takes it no time.
const REPLY_TIMEOUT: Duration = Duration::from_secs(10);
/// How often a wait looks whether it is still wanted.
const SLICE: Duration = Duration::from_millis(100);
/// How long a tool may wait for the recorder's next run to save what a killed
/// one left. What takes longer is looked for without it.
const SOON: Duration = Duration::from_secs(70);

/// What a thread asks to have recorded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Target {
    Window(String),
    Display(String),
}

#[derive(Clone, Debug)]
pub(crate) struct Asked {
    pub(crate) target: Target,
    pub(crate) desktop_sound: bool,
    pub(crate) microphone: bool,
    pub(crate) seconds: u32,
}

/// Where to ask.
#[derive(Clone, Debug)]
pub(crate) struct Places {
    /// The thread's own Wayland socket.
    pub(crate) fulcrum: PathBuf,
    pub(crate) recorder: PathBuf,
}

/// How a recording ended, or why there is none.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    /// The person has not shared what it needs.
    NotShared {
        picture: bool,
        desktop_sound: bool,
    },
    /// Nothing was recorded, for a reason in a sentence the Agent can act on.
    Refused(String),
    Made(Made),
    Discarded,
    /// It began, and all that is known of it is why it ended, if the recorder
    /// said so, and what there is of its file.
    Lost {
        message: String,
        ending: Option<Ending>,
        file: Found,
    },
    /// The person ended it before it began.
    PersonStopped,
}

/// What there is of a file that a recording was to be.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Found {
    Saved,
    /// It is written, and has yet to get its name.
    Unsaved,
    Nothing,
}

/// Looks for the recording that is to be the file `path`.
pub(crate) fn look_for(path: &str) -> Found {
    let path = Path::new(path);
    let (Some(folder), Some(name)) = (path.parent(), path.file_name().and_then(|name| name.to_str())) else {
        return Found::Nothing;
    };
    let saved = || path.symlink_metadata().is_ok_and(|file| file.is_file());
    if saved() {
        Found::Saved
    } else if Kind::Recording.has_draft_for(folder, name) {
        Found::Unsaved
    } else if saved() {
        Found::Saved
    } else {
        Found::Nothing
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum News {
    /// It records, into the file it is to be.
    Recording(String),
    Done(Outcome),
}

/// What Lever wants of a recording, from another thread.
#[derive(Debug, Default)]
pub(crate) struct Control(AtomicU8);

const STOP: u8 = 1;
const LET_GO: u8 = 2;

impl Control {
    /// End the recording and save it.
    pub(crate) fn stop(&self) {
        self.0.fetch_max(STOP, Ordering::Relaxed);
    }

    /// Withdraw the request with its ask, or end the recording.
    pub(crate) fn let_go(&self) {
        self.0.store(LET_GO, Ordering::Relaxed);
    }

    fn wants_stop(&self) -> bool {
        self.0.load(Ordering::Relaxed) == STOP
    }

    fn is_let_go(&self) -> bool {
        self.0.load(Ordering::Relaxed) == LET_GO
    }
}

fn refused(words: &str) -> Outcome {
    Outcome::Refused(words.to_owned())
}

fn unavailable(why: impl std::fmt::Display) -> Outcome {
    Outcome::Refused(format!("Recording is not available right now: {why}"))
}

const ANOTHER_RUNS: &str = "Another recording is running. Try again once it has ended.";
const SHARE_WENT: &str = "A share this recording needed ended before the person answered for the microphone, so nothing was recorded. Ask them what they want before you try again.";
const WITHDRAWN: &str = "The recording was called off before it began.";

fn fulcrum_refusal(why: u32, lacking: u32) -> Outcome {
    match why {
        reason::NOT_SHARED => Outcome::NotShared {
            picture: lacking & missing::PICTURE != 0,
            desktop_sound: lacking & missing::DESKTOP_SOUND != 0,
        },
        reason::LOCKED => refused(
            "The desktop is locked, and nothing is recorded while it is. Try again once the person has unlocked it.",
        ),
        reason::STOPPED => refused("The person stopped the Agent. Wait for their next message."),
        reason::NOT_FOUND => refused("There is no such window or display. desktop_context lists what is there."),
        reason::DECLINED => refused(
            "The person did not allow the microphone, so nothing was recorded. Record without it, or ask them what they want.",
        ),
        reason::BUSY => refused("This thread already asks for a recording or makes one. stop_recording ends it."),
        reason::RECORDING => refused(ANOTHER_RUNS),
        _ => refused("Recording is not available right now."),
    }
}

fn recorder_refusal(refusal: Refusal, message: &str) -> Outcome {
    match refusal {
        Refusal::AlreadyRecording => refused(ANOTHER_RUNS),
        Refusal::NotAllowed => refused("What allowed this recording ended before it began."),
        Refusal::PersonStopped => Outcome::PersonStopped,
        Refusal::NoMicrophone => {
            Outcome::Refused(format!("{message} Record without the microphone, or tell the person."))
        }
        _ => refused(message),
    }
}

/// Makes one recording, and tells what becomes of it. The last news is
/// [`News::Done`].
pub(crate) fn run(asked: &Asked, places: &Places, control: &Control, mut tell: impl FnMut(News)) {
    let outcome = make(asked, places, control, &mut tell).unwrap_or_else(|outcome| outcome);
    tell(News::Done(outcome));
}

fn make(asked: &Asked, places: &Places, control: &Control, tell: &mut dyn FnMut(News)) -> Result<Outcome, Outcome> {
    let ask = |request: &Request| {
        line_exchange_with_timeouts::<_, Reply>(
            &places.recorder,
            request,
            recorder::MAX_LINE,
            REPLY_TIMEOUT,
            REPLY_TIMEOUT,
        )
        .map_err(|error| unavailable(format!("{error}.")))
    };
    let microphone = match ask(&Request::Prepare {
        microphone: asked.microphone,
    })? {
        Reply::Ready { microphone } => microphone,
        Reply::Refused { refusal, message } => return Err(recorder_refusal(refusal, &message)),
        _ => return Err(unavailable("the recorder gave an unexpected answer.")),
    };
    if asked.microphone != microphone.is_some() {
        return Err(unavailable("the recorder named no microphone."));
    }
    let mut request = FulcrumRequest::send(asked, microphone, &places.fulcrum).map_err(unavailable)?;
    let ticket = request.answer(control)?;

    let stream = UnixStream::connect(&places.recorder).map_err(|error| unavailable(format!("{error}.")))?;
    let start = Request::StartForThread { ticket: ticket.clone() };
    write_json_line(&mut &stream, &start).map_err(|error| unavailable(format!("{error}.")))?;
    let _ = stream.set_read_timeout(Some(recorder::START_ANSWER));
    let mut answers = BufReader::new(&stream);
    let path = match reply(&mut answers) {
        Ok(Reply::Began { path }) => path,
        Ok(Reply::Refused { refusal, message }) => return Err(recorder_refusal(refusal, &message)),
        Ok(_) => return Err(unavailable("the recorder gave an unexpected answer.")),
        Err(why) => return Err(unavailable(why)),
    };
    tell(News::Recording(path.clone()));
    Ok(follow(answers, request, control, &ticket, places, &path))
}

/// Waits for the recording to be over. It lasts no longer than `request`, so
/// letting go of that ends it.
fn follow(
    mut answers: BufReader<&UnixStream>,
    request: FulcrumRequest,
    control: &Control,
    ticket: &str,
    places: &Places,
    path: &str,
) -> Outcome {
    let mut request = Some(request);
    let mut stopping = None;
    while answers.buffer().is_empty() && !readable(answers.get_ref(), SLICE) {
        if control.is_let_go() {
            request = None;
        } else if control.wants_stop() && stopping.is_none() && request.is_some() {
            stopping = UnixStream::connect(&places.recorder).ok().filter(|stream| {
                let ticket = ticket.to_owned();
                write_json_line(&mut &*stream, &Request::StopForThread { ticket }).is_ok()
            });
            if stopping.is_none() {
                request = None;
            }
        }
    }
    let _ = answers.get_ref().set_read_timeout(Some(REPLY_TIMEOUT));
    match reply(&mut answers) {
        Ok(Reply::Made(made)) => Outcome::Made(made),
        Ok(Reply::Discarded) => Outcome::Discarded,
        Ok(Reply::Unsaved { ending, message }) => Outcome::Lost {
            message,
            ending: Some(ending),
            file: look_for(path),
        },
        Ok(_) | Err(_) => Outcome::Lost {
            message: "The recorder ended unexpectedly.".into(),
            ending: None,
            file: found_soon(path, control),
        },
    }
}

fn readable(stream: &UnixStream, within: Duration) -> bool {
    let mut fds = [PollFd::new(stream, PollFlags::IN)];
    let within = Timespec {
        tv_sec: 0,
        tv_nsec: i64::from(within.subsec_nanos()),
    };
    !matches!(poll(&mut fds, Some(&within)), Ok(0) | Err(rustix::io::Errno::INTR))
}

/// The next answer on a connection that has more than one.
fn reply(answers: &mut impl BufRead) -> Result<Reply, String> {
    let line = read_buffered_bounded_bytes(answers, recorder::MAX_LINE, false).map_err(|error| format!("{error}."))?;
    serde_json::from_slice(&line).map_err(|_| "the recorder's answer could not be read.".into())
}

/// Waits a while for a killed recorder's next run to save the file `path`, as
/// long as it may and somebody wants to know.
fn found_soon(path: &str, control: &Control) -> Found {
    let by = Instant::now() + SOON;
    loop {
        let found = look_for(path);
        if found != Found::Unsaved || control.is_let_go() || Instant::now() >= by {
            return found;
        }
        std::thread::sleep(SLICE);
    }
}

/// A request to Fulcrum, which goes with its ask, its ticket and its recording
/// when this is dropped.
struct FulcrumRequest {
    wayland: RawWayland,
    object: u32,
}

impl FulcrumRequest {
    fn send(asked: &Asked, microphone: Option<Microphone>, socket: &Path) -> Result<Self, WireError> {
        let by = Instant::now() + CONNECT_TIMEOUT;
        let mut wayland = RawWayland::connect(socket, by)?;
        let callback = wayland.alloc_id();
        let sync = wl_display::Request::Sync {
            callback: NewId(callback),
        };
        wayland.send(DISPLAY_ID, sync, by)?;
        loop {
            match wayland.next_event(by)? {
                Some(event) if event.header.object == callback => break,
                Some(_) => {}
                None => return Err(WireError::Timeout("registry")),
            }
        }
        let ops = wayland.bind_global(ops::NAME, ops::VERSION, by)?;
        let object = wayland.alloc_id();
        let (window_id, display) = match &asked.target {
            Target::Window(id) => (Some(id.clone()), None),
            Target::Display(name) => (None, Some(name.clone())),
        };
        let words = microphone.map(|named| (named.serial, named.name, named.description));
        let (microphone, microphone_name, microphone_description) = words.map_or((None, None, None), |words| {
            (Some(words.0), Some(words.1), Some(words.2))
        });
        let record = ops::Request::Record {
            id: NewId(object),
            window_id,
            display,
            desktop_sound: u32::from(asked.desktop_sound),
            seconds: asked.seconds,
            microphone,
            microphone_name,
            microphone_description,
        };
        wayland.send(ops, record, by)?;
        Ok(Self { wayland, object })
    }

    /// Fulcrum's ticket, however long the person takes to answer an ask, or
    /// why there is none.
    fn answer(&mut self, control: &Control) -> Result<String, Outcome> {
        let mut asks = false;
        loop {
            if control.is_let_go() || control.wants_stop() {
                return Err(refused(WITHDRAWN));
            }
            let event = self.wayland.next_event(Instant::now() + SLICE);
            let Some(event) = event.map_err(|error| unavailable(format!("{error}.")))? else {
                continue;
            };
            if event.header.object != self.object {
                continue;
            }
            let mut words = ArgReader::new(&event.body, self.wayland.fds());
            match recording::Event::decode(event.header.opcode, &mut words) {
                Ok(recording::Event::Asking) => asks = true,
                Ok(recording::Event::Ticket { ticket }) => return Ok(ticket),
                Ok(recording::Event::Refused {
                    reason: reason::NOT_SHARED,
                    ..
                }) if asks => return Err(refused(SHARE_WENT)),
                Ok(recording::Event::Refused { reason, missing }) => return Err(fulcrum_refusal(reason, missing)),
                Err(_) => return Err(unavailable("Fulcrum's answer could not be read.")),
            }
        }
    }
}
