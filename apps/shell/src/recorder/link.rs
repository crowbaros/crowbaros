// SPDX-License-Identifier: MIT
//! The shell's end of the recorder's surface socket. Each request has a connection and a thread of
//! its own. One more connection follows what the recorder does, and is made again when it ends.

use std::{
    io::BufReader,
    os::unix::net::UnixStream,
    path::{Path, PathBuf},
    sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, sync_channel},
    time::Duration,
};

use crowbar_ipc::line::{LineError, read_bounded_line, read_buffered_bounded_bytes, write_json_line};
use crowbar_protocol::recorder::{
    self, Camera, MAX_LINE, Refusal, Reply, Request, SOCKET_ENV, START_ANSWER, SURFACE_SOCKET, Saved, State,
};

use super::{Mirror, Sight};
use crate::channel::Sender;

const FIRST_WAIT: Duration = Duration::from_millis(200);
const LONGEST_WAIT: Duration = Duration::from_secs(5);
/// Longer than the recorder takes to do what it is asked of a recording, or to give up.
const CHANGE: Duration = Duration::from_secs(10);
const WRITE: Duration = Duration::from_secs(2);
/// How long the recorder has to say which cameras there are.
const CAMERAS: Duration = Duration::from_millis(500);

/// What the link tells the shell.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Event {
    /// The recorder says what it is doing.
    State(State),
    /// A recording has its file.
    Saved(Saved),
    /// No connection follows the recorder.
    Lost,
    /// The answer to a request: what refused it, or `None` when it reached no recorder.
    Answered(Request, Result<(), Option<(Refusal, String)>>),
    /// A recording the shell discarded is in the Trash.
    Discarded,
    /// A recording the shell asked to discard had its file first.
    SavedFirst(Saved),
    /// What the camera of the [`Mirror`] with this turn does.
    Camera(u64, Sight),
}

/// Sends requests to the recorder and never waits for one.
#[derive(Clone)]
pub(crate) struct Client(Option<Link>);

#[derive(Clone)]
struct Link {
    requests: Sender<Request>,
    /// The recorder's socket and who hears of it, or nothing in a test.
    socket: Option<(PathBuf, Sender<Event>)>,
    #[cfg(any(test, feature = "gallery"))]
    cameras: Vec<Camera>,
}

impl Client {
    pub(crate) fn disconnected() -> Self {
        Self(None)
    }

    /// Sends `request`, whose answer comes as an [`Event`]. False if there is nothing to send it to.
    pub(crate) fn send(&self, request: Request) -> bool {
        self.0.as_ref().is_some_and(|link| link.requests.send(request).is_ok())
    }

    /// Asks for the camera with a [`Request::Camera`], and holds it.
    pub(crate) fn hold(&self, turn: u64, request: Request) -> Option<Mirror> {
        let link = self.0.as_ref()?;
        if let Some((path, events)) = &link.socket {
            let (path, events) = (path.clone(), events.clone());
            return Some(Mirror::open(
                turn,
                move || connect(&path, &request),
                move |sight| events.send(Event::Camera(turn, sight)).is_ok(),
            ));
        }
        #[cfg(any(test, feature = "gallery"))]
        {
            let _ = link.requests.send(request);
            Some(Mirror::blank(turn))
        }
        #[cfg(not(any(test, feature = "gallery")))]
        None
    }

    /// The cameras there are. It waits for the recorder, so never ask on the shell's own thread.
    pub(crate) fn cameras(&self) -> Vec<Camera> {
        let Some(link) = &self.0 else { return Vec::new() };
        #[cfg(any(test, feature = "gallery"))]
        if link.socket.is_none() {
            return link.cameras.clone();
        }
        match link.socket.as_ref().map(|(path, _)| exchange(path, &Request::Cameras)) {
            Some(Ok(Reply::Cameras { cameras })) => cameras,
            Some(Err(error)) => {
                log::warn!("Recorder: the cameras: {error}");
                Vec::new()
            }
            _ => Vec::new(),
        }
    }

    #[cfg(test)]
    pub(crate) fn capture() -> (Self, crate::channel::Receiver<Request>) {
        Self::capture_with(&[])
    }

    /// One whose recorder has these cameras, by ID and name.
    #[cfg(any(test, feature = "gallery"))]
    pub(crate) fn capture_with(cameras: &[(&str, &str)]) -> (Self, crate::channel::Receiver<Request>) {
        let (requests, sent) = crate::channel::channel();
        let camera = |&(id, name): &(&str, &str)| Camera {
            id: id.into(),
            name: name.into(),
        };
        let link = Link {
            requests,
            socket: None,
            cameras: cameras.iter().map(camera).collect(),
        };
        (Self(Some(link)), sent)
    }
}

/// Starts the link to the socket Base gives the shell's account, or the one [`SOCKET_ENV`] names.
pub(crate) fn start_from_env(events: Sender<Event>) -> Client {
    let path = std::env::var_os(SOCKET_ENV)
        .filter(|path| !path.is_empty())
        .map_or_else(|| PathBuf::from(SURFACE_SOCKET), PathBuf::from);
    start(path, events)
}

fn start(path: PathBuf, events: Sender<Event>) -> Client {
    let (to, requests) = crate::channel::channel::<Request>();
    let (wake, woken) = sync_channel(1);
    let (socket, told) = (path.clone(), events.clone());
    std::thread::spawn(move || {
        while let Ok(request) = requests.recv_blocking() {
            let (socket, told, wake) = (socket.clone(), told.clone(), wake.clone());
            std::thread::spawn(move || {
                let answer = ask(&socket, &request);
                follow_soon(&wake);
                let _ = told.send(match answer {
                    Ok(Came::Discarded) => Event::Discarded,
                    Ok(Came::SavedFirst(saved)) => Event::SavedFirst(saved),
                    Ok(Came::Done) => Event::Answered(request, Ok(())),
                    Err(why) => Event::Answered(request, Err(why)),
                });
            });
        }
    });
    let link = Link {
        requests: to,
        socket: Some((path.clone(), events.clone())),
        #[cfg(any(test, feature = "gallery"))]
        cameras: Vec::new(),
    };
    std::thread::spawn(move || follow(&path, &events, &woken));
    Client(Some(link))
}

/// Ends the wait before the next connection, if there is one.
fn follow_soon(wake: &SyncSender<()>) {
    let _ = wake.try_send(());
}

/// What came of a request that was not refused.
enum Came {
    Done,
    Discarded,
    SavedFirst(Saved),
}

fn ask(path: &Path, request: &Request) -> Result<Came, Option<(Refusal, String)>> {
    match exchange(path, request) {
        Ok(Reply::Refused { refusal, message }) => Err(Some((refusal, message))),
        Ok(Reply::Discarded) => Ok(Came::Discarded),
        Ok(Reply::Saved(saved)) if matches!(request, Request::Discard { .. }) => Ok(Came::SavedFirst(saved)),
        Ok(_) => Ok(Came::Done),
        Err(error) => {
            log::warn!("Recorder: {error}");
            Err(None)
        }
    }
}

fn connect(path: &Path, request: &Request) -> Result<UnixStream, LineError> {
    let mut stream = UnixStream::connect(path).map_err(LineError::Connect)?;
    stream.set_write_timeout(Some(WRITE)).map_err(LineError::Io)?;
    write_json_line(&mut stream, request)?;
    Ok(stream)
}

/// How long a request is given to answer. A stop answers once the file is saved, however long that
/// takes.
fn patience(request: &Request) -> Option<Duration> {
    match request {
        Request::Start { .. } => Some(START_ANSWER),
        Request::Pause { .. } | Request::Resume { .. } | Request::Microphone { .. } => Some(CHANGE),
        Request::Cameras => Some(CAMERAS),
        _ => None,
    }
}

fn exchange(path: &Path, request: &Request) -> Result<Reply, LineError> {
    let stream = connect(path, request)?;
    stream.set_read_timeout(patience(request)).map_err(LineError::Io)?;
    let line = read_bounded_line(&stream, MAX_LINE)?;
    serde_json::from_str(&line).map_err(LineError::Json)
}

fn follow(path: &Path, events: &Sender<Event>, woken: &Receiver<()>) {
    let mut wait = FIRST_WAIT;
    loop {
        let heard = hear(path, |event| events.send(event).is_ok());
        if events.send(Event::Lost).is_err() {
            return;
        }
        if heard {
            wait = FIRST_WAIT;
        }
        match woken.recv_timeout(wait) {
            Ok(()) => wait = FIRST_WAIT,
            Err(RecvTimeoutError::Timeout) => wait = (wait * 2).min(LONGEST_WAIT),
            Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

/// Passes on what the recorder tells until the connection ends or `tell` is done. True if there was
/// anything.
fn hear(path: &Path, mut tell: impl FnMut(Event) -> bool) -> bool {
    let Ok(stream) = connect(path, &Request::Subscribe) else {
        return false;
    };
    let mut reader = BufReader::new(stream);
    let mut heard = false;
    while let Ok(line) = read_buffered_bounded_bytes(&mut reader, MAX_LINE, false) {
        let event = match serde_json::from_slice(&line) {
            Ok(recorder::Event::State { status }) => Event::State(status),
            Ok(recorder::Event::Saved(saved)) => Event::Saved(saved),
            Ok(recorder::Event::Lost { message }) => {
                log::warn!("SHELL recording lost: {message}");
                continue;
            }
            Err(error) => {
                log::warn!("Recorder: an event: {error}");
                break;
            }
        };
        heard = true;
        if !tell(event) {
            break;
        }
    }
    heard
}

#[cfg(test)]
mod tests {
    use super::*;
    use crowbar_protocol::recorder::{Ending, Source, Target};
    use std::{io::Write, os::unix::net::UnixListener};

    fn display() -> Target {
        Target::Display { output: "DP-1".into() }
    }

    fn recording() -> State {
        State::Recording {
            id: 1,
            target: display(),
            elapsed_ms: 1500,
            paused: false,
            desktop_sound: Source::On,
            microphone: Source::Off,
            camera: Source::Off,
            thread: None,
        }
    }

    struct Recorder {
        listener: UnixListener,
        path: PathBuf,
        _dir: tempfile::TempDir,
    }

    impl Recorder {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("surface");
            Self {
                listener: UnixListener::bind(&path).unwrap(),
                path,
                _dir: dir,
            }
        }

        fn accept(&self) -> (Request, UnixStream) {
            let (stream, _) = self.listener.accept().unwrap();
            let line = read_bounded_line(&stream, MAX_LINE).unwrap();
            (serde_json::from_str(&line).unwrap(), stream)
        }

        fn accept_other_than_subscribe(&self) -> (Request, UnixStream) {
            loop {
                let (request, stream) = self.accept();
                if request != Request::Subscribe {
                    return (request, stream);
                }
            }
        }
    }

    fn tell(stream: &mut UnixStream, message: &impl serde::Serialize) {
        writeln!(stream, "{}", serde_json::to_string(message).unwrap()).unwrap();
    }

    fn says(status: State) -> recorder::Event {
        recorder::Event::State { status }
    }

    #[test]
    fn the_link_follows_the_recorder_and_follows_it_again_after_it_goes() {
        let recorder = Recorder::new();
        let (events, heard) = crate::channel::channel();
        let _client = start(recorder.path.clone(), events);
        for _ in 0..2 {
            let (request, mut stream) = recorder.accept();
            assert_eq!(request, Request::Subscribe);
            tell(&mut stream, &says(State::Idle));
            let saved = Saved {
                path: "/home/p/Videos/Recordings/a.mp4".into(),
                bytes: 7,
                ending: Ending::Stopped,
            };
            tell(&mut stream, &recorder::Event::Saved(saved.clone()));
            tell(&mut stream, &recorder::Event::Lost { message: "Why.".into() });
            tell(&mut stream, &says(recording()));
            assert_eq!(heard.recv_blocking(), Ok(Event::State(State::Idle)));
            assert_eq!(heard.recv_blocking(), Ok(Event::Saved(saved)));
            assert_eq!(heard.recv_blocking(), Ok(Event::State(recording())));
            drop(stream);
            assert_eq!(heard.recv_blocking(), Ok(Event::Lost));
        }
    }

    #[test]
    fn a_line_that_is_no_event_or_too_long_ends_the_connection() {
        for bad in ["{}\n".to_owned(), format!("{}\n", "x".repeat(MAX_LINE + 1))] {
            let recorder = Recorder::new();
            let (events, heard) = crate::channel::channel();
            let _client = start(recorder.path.clone(), events);
            let (_, mut stream) = recorder.accept();
            tell(&mut stream, &says(recording()));
            let _ = stream.write_all(bad.as_bytes());
            assert_eq!(heard.recv_blocking(), Ok(Event::State(recording())));
            assert_eq!(heard.recv_blocking(), Ok(Event::Lost));
        }
    }

    #[test]
    fn each_request_is_answered_by_what_came_of_it() {
        let start_it = Request::Start {
            target: display(),
            pointer: true,
            desktop_sound: true,
            microphone: false,
        };
        let refused = Reply::Refused {
            refusal: Refusal::LowDisk,
            message: "There is too little room to record.".into(),
        };
        let saved = Reply::Saved(Saved {
            path: "/a.mp4".into(),
            bytes: 7,
            ending: Ending::Stopped,
        });
        let low = Some((Refusal::LowDisk, "There is too little room to record.".into()));
        for (request, reply, answer) in [
            (start_it.clone(), Some(Reply::Started), Ok(())),
            (start_it.clone(), Some(refused), Err(low)),
            (Request::Stop { id: Some(1) }, Some(saved), Ok(())),
            (start_it, None, Err(None)),
        ] {
            let recorder = Recorder::new();
            let (events, heard) = crate::channel::channel();
            let client = start(recorder.path.clone(), events);
            assert!(client.send(request.clone()));
            let (got, mut stream) = recorder.accept_other_than_subscribe();
            assert_eq!(got, request);
            if let Some(reply) = reply {
                tell(&mut stream, &reply);
            }
            drop(stream);
            loop {
                match heard.recv_blocking().unwrap() {
                    Event::Answered(asked, came) => {
                        assert_eq!((asked, came), (request, answer));
                        break;
                    }
                    other => assert_eq!(other, Event::Lost),
                }
            }
        }
    }

    #[test]
    fn a_start_is_given_longer_than_the_recorder_takes_and_a_stop_all_the_time_it_needs() {
        let start = Request::Start {
            target: display(),
            pointer: true,
            desktop_sound: true,
            microphone: false,
        };
        assert!(patience(&start).unwrap() > recorder::START_LIMIT);
        assert_eq!(patience(&Request::Stop { id: None }), None);
    }

    #[test]
    fn a_discard_that_is_done_is_told_as_one() {
        let recorder = Recorder::new();
        let (events, heard) = crate::channel::channel();
        let client = start(recorder.path.clone(), events);
        assert!(client.send(Request::Discard { id: Some(1) }));
        let (got, mut stream) = recorder.accept_other_than_subscribe();
        assert_eq!(got, Request::Discard { id: Some(1) });
        tell(&mut stream, &Reply::Discarded);
        loop {
            match heard.recv_blocking().unwrap() {
                Event::Lost => {}
                other => {
                    assert_eq!(other, Event::Discarded);
                    break;
                }
            }
        }
    }

    #[test]
    fn a_discard_answered_with_a_file_is_not_told_as_done() {
        let recorder = Recorder::new();
        let (events, heard) = crate::channel::channel();
        let client = start(recorder.path.clone(), events);
        assert!(client.send(Request::Discard { id: Some(1) }));
        let (_, mut stream) = recorder.accept_other_than_subscribe();
        let saved = Saved {
            path: "/a.mp4".into(),
            bytes: 7,
            ending: Ending::Locked,
        };
        tell(&mut stream, &Reply::Saved(saved.clone()));
        loop {
            match heard.recv_blocking().unwrap() {
                Event::Lost => {}
                other => {
                    assert_eq!(other, Event::SavedFirst(saved));
                    break;
                }
            }
        }
    }

    #[test]
    fn a_request_with_no_recorder_is_answered_as_unreached() {
        let dir = tempfile::tempdir().unwrap();
        let (events, heard) = crate::channel::channel();
        let client = start(dir.path().join("surface"), events);
        assert!(client.send(Request::Stop { id: None }));
        loop {
            match heard.recv_blocking().unwrap() {
                Event::Answered(asked, came) => {
                    assert_eq!((asked, came), (Request::Stop { id: None }, Err(None)));
                    break;
                }
                other => assert_eq!(other, Event::Lost),
            }
        }
        assert!(!Client::disconnected().send(Request::Stop { id: None }));
    }
}
