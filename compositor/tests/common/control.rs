//! The peer's end of one of Fulcrum's own channels: the shell's control
//! channel, or the unlock authority's. It frames each message by hand, as
//! the README has it, so that a test never checks the compositor's framing
//! against the compositor's own code.

use std::{
    io::{Read, Write},
    os::unix::net::UnixStream,
    path::Path,
    time::Duration,
};

use super::Compositor;

/// The frame that states the version these tests speak.
pub(crate) const VERSION: &str = r#"{"version":1}"#;

const SNAPSHOT_EVENT: &str = r#"{"event":"snapshot","#;

pub(crate) struct Control {
    pub stream: UnixStream,
}

impl Control {
    /// The shell's control channel, past the exchange of versions.
    pub(crate) fn connect(compositor: &Compositor) -> Control {
        Control::at(&compositor.dir.join("control"))
    }

    /// The channel at `path`, past the exchange of versions.
    pub(crate) fn at(path: &Path) -> Control {
        let mut control = Control::silent(path);
        control.send(VERSION);
        assert_eq!(
            control.frame().as_deref(),
            Some(VERSION),
            "the compositor stated no version"
        );
        control
    }

    /// The channel at `path`, with nothing said yet.
    pub(crate) fn silent(path: &Path) -> Control {
        let stream = UnixStream::connect(path).unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        Control { stream }
    }

    /// Sends one message as one frame: its length in four bytes, the most
    /// significant first, and then the message.
    pub(crate) fn send(&mut self, message: &str) {
        self.try_send(message).unwrap();
    }

    /// Sends one message as one frame, to a compositor that may have closed
    /// the connection already.
    pub(crate) fn try_send(&mut self, message: &str) -> std::io::Result<()> {
        let mut frame = (message.len() as u32).to_be_bytes().to_vec();
        frame.extend_from_slice(message.as_bytes());
        self.stream.write_all(&frame)
    }

    fn next(&mut self) -> Next {
        let mut length = [0u8; 4];
        match self.stream.read(&mut length[..1]) {
            Ok(0) => return Next::Closed,
            // A reset: the compositor closed with bytes of ours unread.
            Err(error) if error.kind() == std::io::ErrorKind::ConnectionReset => return Next::Closed,
            Err(_) => return Next::Nothing,
            Ok(_) => {}
        }
        self.stream
            .read_exact(&mut length[1..])
            .expect("part of a frame's length");
        let mut message = vec![0u8; u32::from_be_bytes(length) as usize];
        self.stream.read_exact(&mut message).expect("part of a frame");
        Next::Frame(String::from_utf8(message).unwrap())
    }

    /// The next frame's message. None once the compositor has closed the
    /// connection, or when no frame comes before the read gives up: where
    /// the two must be told apart, see [`Control::closed_without_a_word`].
    pub(crate) fn frame(&mut self) -> Option<String> {
        match self.next() {
            Next::Frame(message) => Some(message),
            Next::Closed | Next::Nothing => None,
        }
    }

    /// The next frame, or none within `wait`.
    pub(crate) fn frame_within(&mut self, wait: Duration) -> Option<String> {
        self.stream.set_read_timeout(Some(wait)).unwrap();
        let frame = self.frame();
        self.stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        frame
    }

    /// The next message that is not a snapshot event: the shell is sent
    /// those unasked, and passes them over as it does any event.
    pub(crate) fn message(&mut self) -> String {
        loop {
            let message = self.frame().expect("the compositor sent no frame");
            if !message.starts_with(SNAPSHOT_EVENT) {
                return message;
            }
        }
    }

    /// The next snapshot event, passing over anything else.
    pub(crate) fn snapshot_event(&mut self) -> String {
        loop {
            let message = self.frame().expect("the compositor sent no frame");
            if message.starts_with(SNAPSHOT_EVENT) {
                return message;
            }
        }
    }

    /// Sends one request and reads its reply.
    pub(crate) fn ask(&mut self, request: &str) -> String {
        self.send(request);
        self.message()
    }

    /// Whether the compositor closes the connection, having sent nothing
    /// but snapshot events first. A connection it leaves open and silent is
    /// not closed.
    pub(crate) fn closed_with_no_reply(&mut self) -> bool {
        loop {
            match self.next() {
                Next::Frame(message) if message.starts_with(SNAPSHOT_EVENT) => {}
                Next::Frame(_) | Next::Nothing => return false,
                Next::Closed => return true,
            }
        }
    }

    /// Whether the compositor closes the connection having sent nothing at
    /// all. A connection it leaves open and silent is not closed.
    pub(crate) fn closed_without_a_word(&mut self) -> bool {
        matches!(self.next(), Next::Closed)
    }
}

enum Next {
    Frame(String),
    Closed,
    Nothing,
}

/// The token in the reply to `launching`.
pub(crate) fn launch_token(reply: &str) -> &str {
    reply
        .strip_prefix(r#"{"reply":"launching","token":""#)
        .and_then(|rest| rest.strip_suffix(r#""}"#))
        .filter(|token| token.len() == 32 && token.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .unwrap_or_else(|| panic!("not the reply to a launch: {reply}"))
}
