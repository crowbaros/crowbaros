//! One connection to Lever's person socket, and everything the client waits on
//! at once: Lever, the person's typing, and Ctrl-C.
//!
//! Uses `crowbar-ipc` for 4-byte big-endian JSON framing and version-1
//! handshakes, and `crowbar-protocol` for Lever's typed wire protocol.

mod private;
pub(crate) use private::PrivateInput;

use crate::sys;
use crowbar_ipc::frames::{FrameDecoder, LARGE_MAX_FRAME, VERSION_1, states_version, version_frame};
use crowbar_protocol::lever::{
    ClientRequest, ClosedWhy, Event, Reply, RequestState, ServerMessage, default_person_socket_path, read_reply,
};
use std::borrow::Cow;
use std::collections::VecDeque;
use std::io::{Error, ErrorKind, IsTerminal, Read, Result, Write};
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::net::UnixStream;

pub(crate) fn plain(text: &str) -> Cow<'_, str> {
    let stays = |character: char| !character.is_control() || character == '\n' || character == '\t';
    if text.chars().all(stays) {
        return Cow::Borrowed(text);
    }
    let shown = text
        .chars()
        .filter(|&character| character != '\r')
        .map(|character| match character {
            character if stays(character) => character,
            // The pictures of the first 32 characters are in their order, from U+2400.
            '\0'..='\x1f' => char::from_u32(0x2400 + u32::from(character)).unwrap_or(char::REPLACEMENT_CHARACTER),
            '\x7f' => '\u{2421}',
            _ => char::REPLACEMENT_CHARACTER,
        });
    Cow::Owned(shown.collect())
}

/// What `next` does with the person's typing while it waits.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Typing {
    /// It waits in the terminal, unread.
    Waits,
    /// A line of it is what is waited for.
    Wanted,
    /// It waits in the terminal, unread, and its end is what is waited
    /// for: Ctrl-D, or the end of what was piped in, with nothing typed
    /// before it. What is typed stays the terminal's, so Ctrl-C drops it as
    /// a terminal does, and its end is not seen past it.
    UntilItEnds,
}

/// What the client waited for, and got.
pub(crate) enum Happening {
    /// A reply or broadcast event from Lever.
    Server(Box<ServerMessage>),
    /// A line the person typed, without its end.
    Line(String),
    /// The person's typing ended: Ctrl-D, or the end of what was piped in.
    EndOfInput,
    /// Ctrl-C.
    Interrupt,
}

enum PendingReply {
    Synchronous,
    Asynchronous,
    Stop(String, u64),
}

pub(crate) struct Connection {
    stream: UnixStream,
    decoder: FrameDecoder,
    /// Events that came while a reply was waited for.
    events: VecDeque<ServerMessage>,
    interrupts: RawFd,
    /// Where the person types: standard input, which is never closed here.
    input: RawFd,
    /// What the person typed that does not make a whole line yet.
    typed: Vec<u8>,
    typing_ended: bool,
    /// Whether something typed was seen to wait in the terminal while only
    /// the end of typing was waited for. It is left there, and not looked
    /// at again until a line is wanted.
    typed_ahead: bool,
    pending_replies: VecDeque<PendingReply>,
    /// Requests set aside so, by ID: their withdrawal, when it comes, is
    /// set aside too, as nothing was shown of them. Any other end is shown.
    set_aside: Vec<String>,
}

/// Lever closed the connection, and its last frame said why: the client
/// fell behind reading what the Agent sent. The threads it watched go on.
#[derive(Debug)]
pub(crate) struct FellBehind {
    pub(crate) threads: Vec<String>,
}

impl std::fmt::Display for FellBehind {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Lever closed the connection: this client fell behind reading what the Agent sent")
    }
}

impl std::error::Error for FellBehind {}

/// A message from Lever, unless it is the last frame of a connection Lever
/// closes, which is given as the error it is.
fn decoded(mut frame: Vec<u8>) -> Result<ServerMessage> {
    let parsed = serde_json::from_slice(&frame);
    crowbar_ipc::secret::wipe(&mut frame);
    let message: ServerMessage = parsed.map_err(|err| Error::new(ErrorKind::InvalidData, err))?;
    match message {
        ServerMessage::Event(Event::Closed {
            why: ClosedWhy::FellBehind,
            threads,
        }) => Err(Error::new(ErrorKind::ConnectionAborted, FellBehind { threads })),
        ServerMessage::Event(Event::Closed { why, .. }) => Err(Error::new(
            ErrorKind::ConnectionAborted,
            format!("Lever closed the connection ({})", plain(why.as_str())),
        )),
        message => Ok(message),
    }
}

/// Why there is no connection to Lever.
pub(crate) enum Unconnected {
    /// In words for the person.
    Why(String),
    /// The person pressed Ctrl-C while Lever was waited for.
    Interrupted,
}

impl Connection {
    /// Connects to Lever and states the version. An error says why not, in
    /// words for the person.
    pub(crate) fn connect() -> std::result::Result<Connection, Unconnected> {
        let path = default_person_socket_path();
        let stream = UnixStream::connect(&path).map_err(|error| {
            Unconnected::Why(format!(
                "Lever is not running: nothing answers at {} ({error}).",
                path.display()
            ))
        })?;
        let interrupts =
            sys::interrupts().map_err(|error| Unconnected::Why(format!("Could not listen for Ctrl-C: {error}.")))?;
        let mut connection = Connection::over(stream, interrupts);
        match connection.exchange_versions() {
            Ok(answer) if states_version(&answer, VERSION_1) => Ok(connection),
            Err(error) if error.kind() == ErrorKind::Interrupted => Err(Unconnected::Interrupted),
            _ => Err(Unconnected::Why(format!(
                "Lever at {} closed the connection: it serves another account, or speaks another version than {VERSION_1}.",
                path.display()
            ))),
        }
    }

    /// States the version, and gives Lever's first frame, which is to state
    /// the same one.
    fn exchange_versions(&mut self) -> Result<Vec<u8>> {
        self.stream
            .write_all(&version_frame(VERSION_1))
            .and_then(|()| self.next_raw_frame())
    }

    fn over(stream: UnixStream, interrupts: RawFd) -> Connection {
        Connection {
            stream,
            decoder: FrameDecoder::new_private(LARGE_MAX_FRAME),
            events: VecDeque::new(),
            interrupts,
            input: 0,
            typed: Vec::new(),
            typing_ended: false,
            typed_ahead: false,
            pending_replies: VecDeque::new(),
            set_aside: Vec::new(),
        }
    }

    fn write_request(&mut self, request: &ClientRequest, reply: PendingReply) -> Result<()> {
        request
            .write_to(&mut self.stream)
            .map_err(|error| self.why_closed(error))?;
        self.pending_replies.push_back(reply);
        Ok(())
    }

    /// Lever closed the connection while a request went out: the reason its
    /// last frame gave, read from what it sent before it closed, or `error`
    /// when it gave none.
    fn why_closed(&mut self, error: Error) -> Error {
        if !matches!(error.kind(), ErrorKind::BrokenPipe | ErrorKind::ConnectionReset) {
            return error;
        }
        loop {
            match self.next_raw_frame() {
                Ok(frame) => {
                    if let Err(why) = decoded(frame) {
                        return why;
                    }
                }
                Err(interrupted) if interrupted.kind() == ErrorKind::Interrupted => return interrupted,
                Err(_) => return error,
            }
        }
    }

    fn receive(&mut self) -> Result<()> {
        let mut bytes = [0u8; 65536];
        let count = self.stream.read(&mut bytes)?;
        if count == 0 {
            return Err(Error::new(ErrorKind::UnexpectedEof, "Lever closed the connection"));
        }
        self.decoder.push(&bytes[..count]);
        crowbar_ipc::secret::wipe(&mut bytes[..count]);
        Ok(())
    }

    fn next_raw_frame(&mut self) -> Result<Vec<u8>> {
        loop {
            if let Some(frame) = self
                .decoder
                .next_frame()
                .map_err(|_| Error::new(ErrorKind::InvalidData, "Lever sent a frame too long to read"))?
            {
                return Ok(frame);
            }
            if sys::readable(&[self.interrupts, self.stream.as_raw_fd()])?[0] {
                return Err(Error::new(ErrorKind::Interrupted, "Ctrl-C"));
            }
            self.receive()?;
        }
    }

    fn take_decoded(&mut self) -> Result<Option<ServerMessage>> {
        let Some(frame) = self
            .decoder
            .next_frame()
            .map_err(|_| Error::new(ErrorKind::InvalidData, "Lever sent a frame too long to read"))?
        else {
            return Ok(None);
        };
        decoded(frame).map(Some)
    }

    /// The next message from Lever, waited for. Ctrl-C ends the wait, with an
    /// error of the kind `Interrupted`: a Lever that is slow to answer, or
    /// does not, is still one the person can leave.
    fn message(&mut self) -> Result<ServerMessage> {
        let frame = self.next_raw_frame()?;
        decoded(frame)
    }

    /// Sends a request, and gives its reply. Events that come first are kept
    /// for `next`, in their order. So are the replies to requests `send` did
    /// not wait for, which are not this one's. Unrecognized broadcast events
    /// are skipped so forward-compatible additions do not terminate the session.
    pub(crate) fn request(&mut self, request: &ClientRequest) -> Result<Reply> {
        self.write_request(request, PendingReply::Synchronous)?;
        loop {
            let reply = read_reply(self, Connection::message, Connection::keep)?;
            self.pending_replies.pop_front();
            if self.pending_replies.is_empty() {
                return Ok(reply);
            }
        }
    }

    fn keep(&mut self, event: Event) -> Result<()> {
        if event != Event::Unknown && !self.withdrawn_by_stop(&event) {
            self.events.push_back(ServerMessage::Event(event));
        }
        Ok(())
    }

    /// Sends Stop for one turn of a thread. Until Lever replies to it, a
    /// request of that turn that waits is one it withdraws, and is not
    /// given: Lever sent it before it took the Stop.
    pub(crate) fn stop(&mut self, thread: &str, turn: u64) -> Result<()> {
        self.write_request(
            &ClientRequest::Stop {
                thread: thread.to_string(),
                turn: Some(turn),
            },
            PendingReply::Stop(thread.to_owned(), turn),
        )
    }

    /// Whether an event is a request the Stop under way withdraws, or the
    /// end of one set aside so. Either is not given.
    fn withdrawn_by_stop(&mut self, event: &Event) -> bool {
        let Event::Request { thread, turn, request } = event else {
            return false;
        };
        if request.state != RequestState::Waiting {
            // Drop from set_aside on any end, but suppress only withdrawals (other terminals' answers still show).
            let before = self.set_aside.len();
            self.set_aside.retain(|r| r != &request.id);
            return self.set_aside.len() < before && request.state == RequestState::Withdrawn;
        }
        let withdrawn = self.pending_replies.iter().any(|reply| {
            matches!(reply, PendingReply::Stop(stopped_thread, stopped_turn) if stopped_thread == thread && stopped_turn == turn)
        });
        if withdrawn {
            self.set_aside.push(request.id.clone());
        }
        withdrawn
    }

    /// Sends a request whose reply is not waited for here: `next` gives it
    /// as a server message, so nothing is missed while it comes. If `next` is
    /// not asked before the next `request`, that drops it.
    pub(crate) fn send(&mut self, request: &ClientRequest) -> Result<()> {
        self.write_request(request, PendingReply::Asynchronous)
    }

    pub(crate) fn end_piped_input(&mut self) {
        crowbar_ipc::secret::wipe(&mut self.typed);
        self.typed.clear();
        self.typing_ended = true;
    }

    pub(crate) fn start_terminal_choice(&mut self) -> Result<()> {
        crowbar_ipc::secret::wipe(&mut self.typed);
        self.typed.clear();
        rustix::termios::tcflush(std::io::stdin(), rustix::termios::QueueSelector::IFlush)?;
        Ok(())
    }

    /// Waits for the next thing to happen: a server message, Ctrl-C, or, as
    /// `typing` has it, a line from the person or the end of their typing.
    pub(crate) fn next(&mut self, typing: Typing) -> Result<Happening> {
        self.next_with_private_input(typing, None)
    }

    pub(crate) fn next_with_private_input(
        &mut self,
        typing: Typing,
        mut private: Option<&mut PrivateInput>,
    ) -> Result<Happening> {
        // Re-check stdin when a line is wanted; Ctrl-C may have dropped earlier type-ahead.
        if typing == Typing::Wanted {
            self.typed_ahead = false;
        }
        loop {
            if let Some(event) = self.events.pop_front() {
                return Ok(Happening::Server(Box::new(event)));
            }
            if let Some(message) = self.take_decoded()? {
                match message.as_event() {
                    None if matches!(self.pending_replies.pop_front(), Some(PendingReply::Synchronous)) => continue,
                    Some(Event::Unknown) => continue,
                    Some(event) if self.withdrawn_by_stop(event) => continue,
                    None | Some(_) => {}
                }
                return Ok(Happening::Server(Box::new(message)));
            }
            if typing == Typing::Wanted && private.is_none() {
                if let Some(end) = self.typed.iter().position(|&byte| byte == b'\n') {
                    let line: Vec<u8> = self.typed.drain(..=end).collect();
                    return Ok(Happening::Line(
                        String::from_utf8_lossy(&line[..end]).trim_end_matches('\r').to_string(),
                    ));
                }
                if self.typing_ended {
                    if self.typed.is_empty() {
                        return Ok(Happening::EndOfInput);
                    }
                    let line = std::mem::take(&mut self.typed);
                    return Ok(Happening::Line(String::from_utf8_lossy(&line).to_string()));
                }
            }
            if typing == Typing::UntilItEnds && self.typing_ended && self.typed.is_empty() {
                return Ok(Happening::EndOfInput);
            }
            let mut waited = vec![self.interrupts, self.stream.as_raw_fd()];
            let partial = !self.decoder.is_empty();
            let looked_at = match typing {
                Typing::Waits => false,
                _ if partial => {
                    typing == Typing::Wanted
                        && private.is_none()
                        && !self.typed_ahead
                        && self.typed.is_empty()
                        && self
                            .pending_replies
                            .iter()
                            .any(|reply| matches!(reply, PendingReply::Synchronous | PendingReply::Stop(..)))
                }
                Typing::Wanted => true,
                // Its end is read once, and cannot be seen past anything typed before it.
                Typing::UntilItEnds => !self.typing_ended && !self.typed_ahead && self.typed.is_empty(),
            };
            if looked_at {
                waited.push(self.input);
            }
            let ready = sys::readable(&waited)?;
            if ready[0] {
                let mut byte = [0u8; 64];
                sys::read(self.interrupts, &mut byte)?;
                return Ok(Happening::Interrupt);
            }
            // Drain Lever before reading stdin so server output displays first and Ctrl-C can still drop typed lines.
            if ready[1] {
                self.receive()?;
                continue;
            }
            if ready.get(2) == Some(&true) {
                if partial && sys::waiting(self.input) != Some(0) {
                    self.typed_ahead = true;
                    continue;
                }
                if let Some(entry) = private.as_deref_mut() {
                    if let Some(line) = entry.read()? {
                        return Ok(Happening::Line(line));
                    }
                    continue;
                }
                // Leave unread type-ahead in the terminal driver when only watching for EOF.
                if typing == Typing::UntilItEnds && sys::waiting(self.input).is_some_and(|count| count > 0) {
                    self.typed_ahead = true;
                    continue;
                }
                let mut bytes = [0u8; 4096];
                match sys::read(self.input, &mut bytes)? {
                    0 if std::io::stdin().is_terminal() => self.end_piped_input(),
                    0 => self.typing_ended = true,
                    count => self.typed.extend_from_slice(&bytes[..count]),
                }
            }
        }
    }
}

#[cfg(test)]
pub(crate) fn mock_lever(
    requests: usize,
    replies: Vec<String>,
) -> (Connection, std::thread::JoinHandle<Vec<ClientRequest>>, [UnixStream; 2]) {
    let (ours, mut theirs) = UnixStream::pair().unwrap();
    let (quiet, kept) = UnixStream::pair().unwrap();
    let handle = std::thread::spawn(move || {
        let mut received = Vec::with_capacity(requests);
        let mut length = [0u8; 4];
        for _ in 0..requests {
            theirs.read_exact(&mut length).unwrap();
            let mut body = vec![0u8; u32::from_be_bytes(length) as usize];
            theirs.read_exact(&mut body).unwrap();
            let req: ClientRequest = serde_json::from_slice(&body).unwrap();
            received.push(req);
        }
        for reply in &replies {
            let framed = [&(reply.len() as u32).to_be_bytes(), reply.as_bytes()].concat();
            theirs.write_all(&framed).unwrap();
        }
        let _ = theirs.shutdown(std::net::Shutdown::Write);
        let _ = theirs.read(&mut length);
        received
    });
    (Connection::over(ours, quiet.as_raw_fd()), handle, [quiet, kept])
}

#[cfg(test)]
pub(crate) fn mock_lever_turns(
    replies: Vec<String>,
) -> (Connection, std::thread::JoinHandle<Vec<ClientRequest>>, [UnixStream; 2]) {
    let (ours, mut theirs) = UnixStream::pair().unwrap();
    let (quiet, kept) = UnixStream::pair().unwrap();
    let handle = std::thread::spawn(move || {
        let mut received = Vec::with_capacity(replies.len());
        let mut length = [0u8; 4];
        for reply in &replies {
            if matches!(
                serde_json::from_str::<ServerMessage>(reply).unwrap(),
                ServerMessage::Reply(_)
            ) {
                theirs.read_exact(&mut length).unwrap();
                let mut body = vec![0u8; u32::from_be_bytes(length) as usize];
                theirs.read_exact(&mut body).unwrap();
                let req: ClientRequest = serde_json::from_slice(&body).unwrap();
                received.push(req);
            }
            let framed = [&(reply.len() as u32).to_be_bytes(), reply.as_bytes()].concat();
            theirs.write_all(&framed).unwrap();
        }
        let _ = theirs.shutdown(std::net::Shutdown::Write);
        let _ = theirs.read(&mut length);
        received
    });
    (Connection::over(ours, quiet.as_raw_fd()), handle, [quiet, kept])
}

pub(crate) fn current_cwd() -> Result<String> {
    std::env::current_dir()
        .ok()
        .filter(|p| p.is_absolute())
        .and_then(|p| p.into_os_string().into_string().ok())
        .ok_or_else(|| {
            Error::other(
                "Cannot use the current folder. Choose an available folder with a readable path and try again.",
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crowbar_ipc::frames::encode_frame;
    use serde_json::json;

    fn against(requests: usize, replies: &'static [&'static str]) -> (Connection, [UnixStream; 2]) {
        against_then(requests, replies, false)
    }

    /// As `against`, and with `close`, Lever then says no more: a message
    /// waited for that does not come is an error, not a wait for ever.
    fn against_then(requests: usize, replies: &'static [&'static str], close: bool) -> (Connection, [UnixStream; 2]) {
        let (ours, mut theirs) = UnixStream::pair().unwrap();
        let (quiet, kept) = UnixStream::pair().unwrap();
        std::thread::spawn(move || {
            let mut length = [0u8; 4];
            for _ in 0..requests {
                theirs.read_exact(&mut length).unwrap();
                theirs
                    .read_exact(&mut vec![0u8; u32::from_be_bytes(length) as usize])
                    .unwrap();
            }
            for reply in replies {
                let framed = [&(reply.len() as u32).to_be_bytes(), reply.as_bytes()].concat();
                theirs.write_all(&framed).unwrap();
            }
            if close {
                let _ = theirs.shutdown(std::net::Shutdown::Write);
            }
            let _ = theirs.read(&mut length);
        });
        (Connection::over(ours, quiet.as_raw_fd()), [quiet, kept])
    }

    #[test]
    fn a_request_lever_closed_the_connection_before_gives_the_reason_its_last_frame_gave() {
        let (ours, mut theirs) = UnixStream::pair().unwrap();
        let (quiet, _kept) = UnixStream::pair().unwrap();
        let closed = br#"{"event":"closed","why":"fell-behind","threads":["t-1"]}"#;
        theirs
            .write_all(&[&(closed.len() as u32).to_be_bytes(), &closed[..]].concat())
            .unwrap();
        drop(theirs);
        let mut lever = Connection::over(ours, quiet.as_raw_fd());
        let error = lever
            .send(&ClientRequest::Stop {
                thread: "t-1".to_string(),
                turn: Some(1),
            })
            .unwrap_err();
        let behind = error.get_ref().and_then(|why| why.downcast_ref::<FellBehind>());
        assert_eq!(
            behind.map(|behind| behind.threads.clone()),
            Some(vec!["t-1".to_string()])
        );
    }

    #[test]
    fn the_client_states_the_version_first_as_one_frame_and_gives_levers_answer() {
        const STATED: &[u8] = b"\0\0\0\x0d{\"version\":1}";
        let (ours, mut theirs) = UnixStream::pair().unwrap();
        let (quiet, _kept) = UnixStream::pair().unwrap();
        let lever = std::thread::spawn(move || {
            let mut stated = [0u8; STATED.len()];
            theirs.read_exact(&mut stated).unwrap();
            theirs.write_all(STATED).unwrap();
            theirs.shutdown(std::net::Shutdown::Write).unwrap();
            let mut more = Vec::new();
            theirs.read_to_end(&mut more).unwrap();
            (stated, more)
        });
        let mut connection = Connection::over(ours, quiet.as_raw_fd());
        let answer = connection.exchange_versions().unwrap();
        assert_eq!(answer, br#"{"version":1}"#);
        assert!(states_version(&answer, VERSION_1));
        drop(connection);
        let (stated, more) = lever.join().unwrap();
        assert_eq!(stated, STATED);
        assert_eq!(more, b"");
    }

    #[test]
    fn a_reply_to_a_request_that_was_not_waited_for_is_not_taken_for_the_next_requests() {
        let (mut lever, _quiet) = against(
            2,
            &[
                r#"{"reply":"ok"}"#,
                r#"{"event":"stopped","thread":"t-1","turn":1}"#,
                r#"{"reply":"sent","thread":"t-1","turn":2}"#,
            ],
        );
        lever
            .send(&ClientRequest::Stop {
                thread: "t-1".into(),
                turn: None,
            })
            .unwrap();
        assert_eq!(
            lever
                .request(&ClientRequest::Send {
                    secrets: Default::default(),
                    goal: None,
                    conversation: None,
                    request: None,
                    draft_key: None,
                    expected_mode: None,
                    expected_start: None,
                    project: None,
                    thread: Some("t-1".into()),
                    retry: None,
                    text: "hi".into(),
                    has_quotes: false,
                    cwd: None,
                    workspace: None,
                    instance: None,
                    mode: None,
                    model: None,
                    effort: None,
                    switches: Default::default(),
                    shares: Vec::new(),
                    images: Vec::new(),
                    documents: Vec::new(),
                    delegate: None,
                })
                .unwrap(),
            Reply::Sent {
                thread: "t-1".into(),
                turn: 2,
                switches: Default::default(),
            }
        );
        assert!(matches!(
            lever.next(Typing::Waits).unwrap(),
            Happening::Server(msg) if matches!(*msg, ServerMessage::Event(Event::Stopped { ref thread, turn: 1 }) if thread == "t-1")
        ));

        let (mut lever, _quiet) = against(1, &[r#"{"reply":"ok"}"#, r#"{"reply":"sent","thread":"t-1","turn":2}"#]);
        lever
            .send(&ClientRequest::Stop {
                thread: "t-1".into(),
                turn: None,
            })
            .unwrap();
        assert!(matches!(
            lever.next(Typing::Waits).unwrap(),
            Happening::Server(msg) if matches!(*msg, ServerMessage::Reply(Reply::Ok))
        ));
        assert_eq!(
            lever
                .request(&ClientRequest::Send {
                    secrets: Default::default(),
                    goal: None,
                    conversation: None,
                    request: None,
                    draft_key: None,
                    expected_mode: None,
                    expected_start: None,
                    project: None,
                    thread: Some("t-1".into()),
                    retry: None,
                    text: "hi".into(),
                    has_quotes: false,
                    cwd: None,
                    workspace: None,
                    instance: None,
                    mode: None,
                    model: None,
                    effort: None,
                    switches: Default::default(),
                    shares: Vec::new(),
                    images: Vec::new(),
                    documents: Vec::new(),
                    delegate: None,
                })
                .unwrap(),
            Reply::Sent {
                thread: "t-1".into(),
                turn: 2,
                switches: Default::default(),
            }
        );
    }

    #[test]
    fn each_stop_sets_aside_its_turns_waiting_requests_until_lever_replies_to_it() {
        let request = |id: &str, turn: u64| {
            format!(r#"{{"event":"request","thread":"t-1","turn":{turn},"request":"{id}","state":"waiting"}}"#)
        };
        let frames: Vec<String> = vec![
            request("r-2", 1),
            request("r-5", 3),
            r#"{"reply":"ok"}"#.to_string(),
            request("r-6", 1),
            r#"{"reply":"ok"}"#.to_string(),
            request("r-7", 3),
        ];
        let frames: &'static [&'static str] = Box::leak(
            frames
                .into_iter()
                .map(|f| &*Box::leak(f.into_boxed_str()))
                .collect::<Vec<_>>()
                .into_boxed_slice(),
        );
        let (mut lever, _quiet) = against_then(2, frames, true);
        lever.stop("t-1", 1).unwrap();
        lever.stop("t-1", 3).unwrap();
        let mut given = Vec::new();
        for _ in 0..4 {
            match lever.next(Typing::Waits).unwrap() {
                Happening::Server(msg) => match *msg {
                    ServerMessage::Event(Event::Request { request, .. }) => given.push(request.id),
                    ServerMessage::Reply(_) => given.push("reply".to_string()),
                    ServerMessage::Event(_) => panic!("unexpected server message"),
                },
                _ => panic!("only Lever speaks here"),
            }
        }
        assert_eq!(given, ["reply", "r-6", "reply", "r-7"]);
    }

    #[test]
    fn what_lever_sent_is_given_before_anything_typed_is_read() {
        let (mut lever, _quiet) = against(0, &[r#"{"event":"message","thread":"t-1","turn":2,"text":"hi"}"#]);
        let (typing, mut keys) = UnixStream::pair().unwrap();
        lever.input = typing.as_raw_fd();
        keys.write_all(b"a draft\n").unwrap();
        sys::readable(&[lever.stream.as_raw_fd()]).unwrap();
        assert!(matches!(
            lever.next(Typing::Wanted).unwrap(),
            Happening::Server(msg) if matches!(*msg, ServerMessage::Event(Event::Message { ref thread, turn: 2, .. }) if thread == "t-1")
        ));
        assert_eq!(sys::waiting(lever.input), Some(8));
        assert!(lever.typed.is_empty());
        lever.events.push_back(ServerMessage::Event(Event::Done {
            thread: "t-1".into(),
            turn: 2,
        }));
        lever.typed_ahead = true;
        assert!(matches!(
            lever.next(Typing::Wanted).unwrap(),
            Happening::Server(msg) if matches!(*msg, ServerMessage::Event(Event::Done { .. }))
        ));
        assert!(!lever.typed_ahead);
        assert!(matches!(lever.next(Typing::Wanted).unwrap(), Happening::Line(line) if line == "a draft"));
    }

    #[test]
    fn a_message_of_levers_that_comes_in_two_parts_is_given_before_anything_typed() {
        for interrupted in [false, true] {
            partial_message_precedes_typing(interrupted);
        }
    }

    fn partial_message_precedes_typing(interrupted: bool) {
        let (ours, mut theirs) = UnixStream::pair().unwrap();
        let (quiet, mut pressed) = UnixStream::pair().unwrap();
        let mut lever = Connection::over(ours, quiet.as_raw_fd());
        if interrupted {
            pressed.write_all(b"c").unwrap();
            let error = lever.request(&ClientRequest::Status).unwrap_err();
            assert_eq!(error.kind(), ErrorKind::Interrupted);
            assert!(matches!(lever.next(Typing::Waits).unwrap(), Happening::Interrupt));
        }
        let (typing, mut keys) = UnixStream::pair().unwrap();
        lever.input = typing.as_raw_fd();
        let message = r#"{"event":"message","thread":"t-1","turn":2,"text":"hi"}"#;
        let framed = [&(message.len() as u32).to_be_bytes(), message.as_bytes()].concat();
        theirs.write_all(&framed[..10]).unwrap();
        keys.write_all(b"a draft\n").unwrap();
        let rest = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(100));
            theirs.write_all(&framed[10..]).unwrap();
            theirs
        });
        assert!(matches!(
            lever.next(Typing::Wanted).unwrap(),
            Happening::Server(msg) if matches!(*msg, ServerMessage::Event(Event::Message { ref thread, turn: 2, .. }) if thread == "t-1")
        ));
        assert_eq!(sys::waiting(lever.input), Some(8));
        let _theirs = rest.join().unwrap();
        assert!(matches!(lever.next(Typing::Wanted).unwrap(), Happening::Line(line) if line == "a draft"));
    }

    #[test]
    fn what_lever_says_is_shown_with_no_character_that_drives_a_terminal() {
        assert!(matches!(
            plain("Plain words,\n\tand a tab. Ünïcödé too."),
            Cow::Borrowed(_)
        ));
        assert_eq!(
            plain("\x1b]52;c;aGk=\x07 \x1b[2J safe\rfake\r\n\u{9b}31m\x7f\0"),
            "␛]52;c;aGk=␇ ␛[2J safefake\n\u{fffd}31m␡␀"
        );
    }

    #[test]
    fn unrecognized_events_are_skipped_without_dropping_the_session_or_reply_order() {
        let (mut lever, _quiet) = against(
            1,
            &[
                r#"{"event":"future-notification","thread":"t-1","extra":123}"#,
                r#"{"reply":"ok"}"#,
                r#"{"event":"another-future-event","payload":{"nested":true}}"#,
                r#"{"event":"done","thread":"t-1","turn":1}"#,
            ],
        );
        assert_eq!(lever.request(&ClientRequest::Status).unwrap(), Reply::Ok);
        assert!(matches!(
            lever.next(Typing::Waits).unwrap(),
            Happening::Server(msg) if matches!(*msg, ServerMessage::Event(Event::Done { ref thread, turn: 1 }) if thread == "t-1")
        ));
    }

    #[test]
    fn withdrawn_by_stop_keeps_other_terminal_answers_and_clears_set_aside() {
        let frames: Vec<String> = vec![
            r#"{"event":"request","thread":"t-1","turn":1,"request":"r-1","state":"waiting"}"#.to_string(),
            r#"{"event":"request","thread":"t-1","turn":1,"request":"r-2","state":"waiting"}"#.to_string(),
            r#"{"event":"request","thread":"t-1","turn":1,"request":"r-1","state":"answered","answer":"once"}"#
                .to_string(),
            r#"{"event":"request","thread":"t-1","turn":1,"request":"r-2","state":"withdrawn"}"#.to_string(),
            r#"{"reply":"ok"}"#.to_string(),
        ];
        let frames: &'static [&'static str] = Box::leak(
            frames
                .into_iter()
                .map(|f| &*Box::leak(f.into_boxed_str()))
                .collect::<Vec<_>>()
                .into_boxed_slice(),
        );
        let (mut lever, _quiet) = against_then(1, frames, true);
        lever.stop("t-1", 1).unwrap();
        let mut given = Vec::new();
        for _ in 0..2 {
            match lever.next(Typing::Waits).unwrap() {
                Happening::Server(msg) => match *msg {
                    ServerMessage::Event(Event::Request { request, .. }) => {
                        given.push(format!("{}:{}", request.id, request.state));
                    }
                    ServerMessage::Reply(_) => given.push("reply".to_string()),
                    ServerMessage::Event(_) => panic!("unexpected server message"),
                },
                _ => panic!("only Lever speaks here"),
            }
        }
        assert_eq!(given, ["r-1:answered", "reply"]);
        assert!(lever.set_aside.is_empty());
    }

    #[test]
    fn until_it_ends_leaves_unread_typing_in_input_for_next_wanted_line() {
        let attempt = |delay: std::time::Duration| {
            let (ours, mut theirs) = UnixStream::pair().unwrap();
            let (quiet, _kept) = UnixStream::pair().unwrap();
            let mut lever = Connection::over(ours, quiet.as_raw_fd());
            let (typing, mut keys) = UnixStream::pair().unwrap();
            lever.input = typing.as_raw_fd();
            keys.write_all(b"hello\n").unwrap();
            let delayed = std::thread::spawn(move || {
                std::thread::sleep(delay);
                let msg = r#"{"event":"done","thread":"t-1","turn":1}"#;
                let framed = [&(msg.len() as u32).to_be_bytes(), msg.as_bytes()].concat();
                theirs.write_all(&framed).unwrap();
                theirs
            });
            assert!(matches!(
                lever.next(Typing::UntilItEnds).unwrap(),
                Happening::Server(msg) if matches!(*msg, ServerMessage::Event(Event::Done { ref thread, turn: 1 }) if thread == "t-1")
            ));
            let typed_ahead = lever.typed_ahead;
            assert!(lever.typed.is_empty());
            assert_eq!(sys::waiting(lever.input), Some(6));
            assert!(matches!(lever.next(Typing::Wanted).unwrap(), Happening::Line(line) if line == "hello"));
            let _theirs = delayed.join().unwrap();
            typed_ahead
        };
        assert!(
            [50, 500, 5000]
                .into_iter()
                .any(|ms| attempt(std::time::Duration::from_millis(ms)))
        );
    }

    fn given(lever: &mut Connection) -> Vec<String> {
        let mut given = Vec::new();
        while let Some(message) = lever.events.pop_front() {
            given.push(serde_json::to_string(&message).unwrap());
        }
        given
    }

    const A_MESSAGE: &str = r#"{"event":"message","thread":"t-1","turn":2,"text":"hi"}"#;
    const A_TURNS_END: &str = r#"{"event":"done","thread":"t-1","turn":2}"#;

    #[test]
    fn a_request_keeps_the_events_before_its_reply_in_their_order_and_gives_the_first_reply() {
        let (mut lever, _quiet) = against(
            1,
            &[
                A_MESSAGE,
                r#"{"event":"some-later-event","extra":true}"#,
                A_TURNS_END,
                r#"{"reply":"sent","thread":"t-1","turn":2}"#,
                r#"{"reply":"ok"}"#,
            ],
        );
        assert_eq!(
            lever.request(&ClientRequest::Status).unwrap(),
            Reply::Sent {
                thread: "t-1".into(),
                turn: 2,
                switches: Default::default(),
            }
        );
        assert_eq!(given(&mut lever), [A_MESSAGE, A_TURNS_END]);
        assert!(lever.pending_replies.is_empty());
    }

    #[test]
    fn a_refusal_and_a_reply_of_a_later_lever_are_each_the_reply_to_a_request() {
        let (mut lever, _quiet) = against(
            1,
            &[
                A_MESSAGE,
                r#"{"reply":"error","code":"no-thread","message":"No.","thread":"t-9"}"#,
            ],
        );
        assert_eq!(
            lever.request(&ClientRequest::Status).unwrap(),
            Reply::Error {
                code: "no-thread".into(),
                message: "No.".into(),
                request: None,
                thread: Some("t-9".into()),
            }
        );
        assert_eq!(given(&mut lever), [A_MESSAGE]);

        let (mut lever, _quiet) = against(1, &[r#"{"reply":"some-later-reply","extra":true}"#]);
        assert_eq!(lever.request(&ClientRequest::Status).unwrap(), Reply::Unknown);
    }

    #[test]
    fn a_request_whose_reply_does_not_come_fails_and_keeps_the_events_that_came() {
        let (mut lever, _quiet) = against_then(1, &[A_MESSAGE], true);
        let error = lever.request(&ClientRequest::Status).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::UnexpectedEof);
        assert_eq!(error.to_string(), "Lever closed the connection");
        assert_eq!(given(&mut lever), [A_MESSAGE]);

        let (mut lever, _quiet) = against(1, &[A_MESSAGE, "not json", r#"{"reply":"ok"}"#]);
        let error = lever.request(&ClientRequest::Status).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidData);
        assert_eq!(error.to_string(), "expected ident at line 1 column 2");
        assert_eq!(given(&mut lever), [A_MESSAGE]);

        let (mut lever, _quiet) = against(1, &[r#"{"neither":1}"#, r#"{"reply":"ok"}"#]);
        let error = lever.request(&ClientRequest::Status).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidData);
        assert_eq!(
            error.to_string(),
            "expected a Lever message with a \"reply\" or \"event\" field"
        );

        let (mut lever, _quiet) = against(1, &[r#"{"event":"done","thread":"t-1","turn":"two"}"#]);
        let error = lever.request(&ClientRequest::Status).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidData);
        assert_eq!(error.to_string(), "invalid type: string \"two\", expected u64");

        let (mut lever, _quiet) = against(1, &[]);
        let too_long = u32::try_from(LARGE_MAX_FRAME + 1).unwrap();
        lever
            .decoder
            .push(&encode_frame(&json!({ "event": "done", "thread": "t-1", "turn": 2 })));
        lever.decoder.push(&too_long.to_be_bytes());
        let error = lever.request(&ClientRequest::Status).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidData);
        assert_eq!(error.to_string(), "Lever sent a frame too long to read");
        assert_eq!(given(&mut lever), [A_TURNS_END]);
    }

    #[test]
    fn ctrl_c_ends_the_wait_for_a_reply_unless_the_reply_has_already_come() {
        let (mut lever, [_quiet, mut pressed]) = against(2, &[]);
        pressed.write_all(b"c").unwrap();
        lever
            .decoder
            .push(&encode_frame(&json!({ "event": "done", "thread": "t-1", "turn": 2 })));
        let error = lever.request(&ClientRequest::Status).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Interrupted);
        assert_eq!(error.to_string(), "Ctrl-C");
        assert_eq!(given(&mut lever), [A_TURNS_END]);
        assert_eq!(lever.pending_replies.len(), 1);

        lever.decoder.push(&encode_frame(&json!({
            "reply": "error", "code": "storage-error", "message": "Could not read the earlier status."
        })));
        lever.decoder.push(&encode_frame(&json!({ "reply": "ok" })));
        assert_eq!(lever.request(&ClientRequest::Status).unwrap(), Reply::Ok);
        assert!(lever.pending_replies.is_empty());
    }

    #[test]
    fn interrupting_a_request_hides_only_its_reply_from_the_event_loop() {
        let (mut lever, [_quiet, mut pressed]) = against(3, &[]);
        lever.send(&ClientRequest::Status).unwrap();
        pressed.write_all(b"c").unwrap();
        let error = lever.request(&ClientRequest::Status).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Interrupted);
        assert!(matches!(lever.next(Typing::Waits).unwrap(), Happening::Interrupt));
        lever.stop("t-1", 1).unwrap();
        for message in ["Earlier answer", "Interrupted lookup", "Stop failed"] {
            lever.decoder.push(&encode_frame(&json!({
                "reply":"error","code":"storage-error","message":message
            })));
        }
        for expected in ["Earlier answer", "Stop failed"] {
            let Happening::Server(reply) = lever.next(Typing::Waits).unwrap() else {
                panic!("Expected a reply");
            };
            let ServerMessage::Reply(Reply::Error { message, .. }) = *reply else {
                panic!("Expected a refusal");
            };
            assert_eq!(message, expected);
        }
    }

    #[test]
    fn a_request_passes_over_the_replies_still_owed_and_what_a_stop_withdraws() {
        let (mut lever, _quiet) = against(
            3,
            &[
                r#"{"event":"request","thread":"t-1","turn":1,"request":"r-1","state":"waiting"}"#,
                r#"{"event":"request","thread":"t-1","turn":2,"request":"r-2","state":"waiting"}"#,
                r#"{"reply":"error","code":"no-thread","message":"No."}"#,
                r#"{"event":"request","thread":"t-1","turn":1,"request":"r-1","state":"withdrawn"}"#,
                r#"{"event":"request","thread":"t-1","turn":1,"request":"r-3","state":"waiting"}"#,
                r#"{"reply":"ok"}"#,
                r#"{"event":"request","thread":"t-1","turn":1,"request":"r-4","state":"waiting"}"#,
                r#"{"reply":"sent","thread":"t-1","turn":3}"#,
            ],
        );
        lever.send(&ClientRequest::Status).unwrap();
        lever.stop("t-1", 1).unwrap();
        assert_eq!(lever.pending_replies.len(), 2);
        assert_eq!(
            lever.request(&ClientRequest::Status).unwrap(),
            Reply::Sent {
                thread: "t-1".into(),
                turn: 3,
                switches: Default::default(),
            }
        );
        assert!(lever.pending_replies.is_empty());
        assert_eq!(lever.set_aside, ["r-3"]);
        let kept: Vec<String> = lever
            .events
            .drain(..)
            .map(|message| match message {
                ServerMessage::Event(Event::Request { request, .. }) => request.id,
                other => panic!("unexpected server message: {other:?}"),
            })
            .collect();
        assert_eq!(kept, ["r-2", "r-4"]);
    }
}
