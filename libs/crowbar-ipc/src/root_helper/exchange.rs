// SPDX-License-Identifier: MIT
//! A caller's end of one exchange with the root helper: the handshake at the
//! contract's version, one request, and the root helper's replies, read one
//! at a time.
//!
//! What a caller does with each reply is its own: whether it answers
//! [`RootReply::Password`], what it keeps of [`RootReply::Output`], how long
//! it waits at each step, who it takes the peer to be, and what it tells its
//! own caller when a step fails.

use super::{PROTOCOL_VERSION, RootReply, RootRequest, UpdateTurn};
use crate::frames::{FrameError, FramedStream};
use crate::secret::Secret;
use std::io;
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, RawFd};
use std::time::Instant;

/// The step of [`Exchange::begin`] that failed, and how.
#[derive(Debug)]
pub enum BeginError {
    /// The caller and the root helper did not state the same version to
    /// each other.
    Handshake(FrameError),
    /// The request was not sent.
    Request(FrameError),
}

/// One request to the root helper, sent, and the replies it has yet to give.
pub struct Exchange {
    framed: FramedStream,
}

impl Exchange {
    pub fn answer_selection(&mut self, current: bool, deadline: Instant) -> Result<(), FrameError> {
        self.framed
            .write_frame_before(&super::SelectionCheck { current }, deadline)
    }

    /// On `framed`, a stream connected to the root helper, states
    /// [`PROTOCOL_VERSION`], hears the root helper state it, and sends
    /// `request`, all before `deadline`.
    pub fn begin(mut framed: FramedStream, request: &RootRequest, deadline: Instant) -> Result<Self, BeginError> {
        framed
            .handshake_before(PROTOCOL_VERSION, deadline)
            .map_err(BeginError::Handshake)?;
        framed
            .write_frame_before(request, deadline)
            .map_err(BeginError::Request)?;
        Ok(Self { framed })
    }

    /// Takes the time limit [`Exchange::begin`] left on reads off the
    /// stream, so [`Exchange::next_reply`] waits as long as the person takes
    /// to answer an ask and as long as the act takes to run.
    pub fn wait_without_limit(&self) -> io::Result<()> {
        self.framed.set_read_timeout(None)
    }

    /// The root helper's next reply, within whatever time limit the stream
    /// has on reads.
    pub fn next_reply(&mut self) -> Result<RootReply, FrameError> {
        self.framed.read_frame()
    }

    /// The root helper's next reply, if it comes before `deadline`. A reply
    /// that has come in part by then is kept, and a later read takes up
    /// where this one stopped.
    pub fn next_reply_before(&mut self, deadline: Instant) -> Result<RootReply, FrameError> {
        self.framed.read_frame_before(deadline)
    }

    /// Answers [`RootReply::Password`] with `frame`, which
    /// [`super::password_frame`] made, before `deadline`. No copy of the
    /// frame is made.
    pub fn answer_password(&mut self, frame: &Secret, deadline: Instant) -> Result<(), FrameError> {
        self.framed.write_secret_frame_before(frame.as_bytes(), deadline)
    }

    /// Answers [`RootReply::YourTurn`] before `deadline`.
    pub fn answer_turn(&mut self, turn: &UpdateTurn, deadline: Instant) -> Result<(), FrameError> {
        self.framed.write_frame_before(turn, deadline)
    }
}

impl AsFd for Exchange {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.framed.as_fd()
    }
}

impl AsRawFd for Exchange {
    fn as_raw_fd(&self) -> RawFd {
        self.framed.as_raw_fd()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frames::{encode_frame, read_frame_bytes, write_frame};
    use crate::root_helper::{
        CallerIdentity, MAX_PASSWORD_FRAME, MAX_REPLY_FRAME, MAX_REQUEST_FRAME, OutputStream, RestartReason, RootAct,
        RootErrorCode, password_frame, password_from_frame,
    };
    use serde_json::json;
    use std::io::Read;
    use std::os::unix::net::UnixStream;
    use std::time::Duration;

    fn pair() -> (FramedStream, UnixStream) {
        let (ours, theirs) = UnixStream::pair().unwrap();
        (FramedStream::from_stream(ours, MAX_REPLY_FRAME), theirs)
    }

    fn soon() -> Instant {
        Instant::now() + Duration::from_secs(10)
    }

    fn states_version(helper: &mut UnixStream, version: u32) {
        write_frame(helper, &json!({ "version": version })).unwrap();
    }

    fn install() -> RootRequest {
        RootRequest::Act {
            act: RootAct::Action {
                thing: "software".into(),
                act: "install".into(),
                args: json!({ "packages": ["tree"] }),
            },
            thread_id: Some("t-0123456789ab".into()),
        }
    }

    #[test]
    fn begin_writes_the_version_and_then_the_request_and_nothing_else() {
        let (ours, mut helper) = pair();
        states_version(&mut helper, PROTOCOL_VERSION);
        let exchange = Exchange::begin(ours, &install(), soon()).unwrap();
        drop(exchange);

        let mut sent = Vec::new();
        helper.read_to_end(&mut sent).unwrap();
        let request = br#"{"op":"act","act":{"kind":"action","thing":"software","act":"install","args":{"packages":["tree"]}},"thread_id":"t-0123456789ab"}"#;
        let mut expected = b"\0\0\0\x0d".to_vec();
        expected.extend_from_slice(br#"{"version":1}"#);
        expected.extend_from_slice(&u32::try_from(request.len()).unwrap().to_be_bytes());
        expected.extend_from_slice(request);
        assert_eq!(sent, expected);
    }

    #[test]
    fn each_reply_is_read_typed_one_at_a_time_in_the_order_it_was_written() {
        let (ours, mut helper) = pair();
        states_version(&mut helper, PROTOCOL_VERSION);
        let replies = [
            RootReply::Password {
                act: "Install software\nPackages: tree".into(),
                account: "crowbar".into(),
                wrong: false,
            },
            RootReply::Running,
            RootReply::Output {
                stream: OutputStream::Stderr,
                text: "Installing tree...\n".into(),
            },
            RootReply::Status {
                version: PROTOCOL_VERSION,
                caller: CallerIdentity::Person,
            },
            RootReply::Error {
                code: RootErrorCode::Conflict,
                message: "XBPS is busy.".into(),
            },
            RootReply::Ok {
                result: json!({ "exit_code": 0 }),
            },
        ];
        for reply in &replies {
            write_frame(&mut helper, reply).unwrap();
        }
        let mut exchange = Exchange::begin(ours, &install(), soon()).unwrap();
        exchange.wait_without_limit().unwrap();
        for (index, reply) in replies.iter().enumerate() {
            let read = if index % 2 == 0 {
                exchange.next_reply()
            } else {
                exchange.next_reply_before(soon())
            };
            assert_eq!(&read.unwrap(), reply);
        }
        let hello = read_frame_bytes(&mut helper, MAX_REQUEST_FRAME).unwrap();
        assert!(crate::frames::states_version(&hello, PROTOCOL_VERSION));
        let request: RootRequest = crate::frames::read_frame(&mut helper, MAX_REQUEST_FRAME).unwrap();
        assert_eq!(request, install());
        drop(helper);
        assert!(matches!(exchange.next_reply(), Err(FrameError::Closed)));
    }

    #[test]
    fn a_root_helper_that_states_another_version_fails_the_handshake_and_is_sent_no_request() {
        let (ours, mut helper) = pair();
        states_version(&mut helper, PROTOCOL_VERSION + 1);
        let Err(err) = Exchange::begin(ours, &install(), soon()) else {
            panic!("the exchange began");
        };
        assert!(
            matches!(
                err,
                BeginError::Handshake(FrameError::VersionMismatch {
                    expected: PROTOCOL_VERSION
                })
            ),
            "{err:?}"
        );
        let mut sent = Vec::new();
        helper.read_to_end(&mut sent).unwrap();
        assert_eq!(sent, encode_frame(&json!({ "version": PROTOCOL_VERSION })));
    }

    #[test]
    fn a_root_helper_that_hangs_up_before_its_version_fails_the_handshake() {
        let (ours, mut helper) = pair();
        let hung_up = std::thread::spawn(move || {
            let hello = read_frame_bytes(&mut helper, MAX_REQUEST_FRAME).unwrap();
            assert!(crate::frames::states_version(&hello, PROTOCOL_VERSION));
        });
        let Err(err) = Exchange::begin(ours, &install(), soon()) else {
            panic!("the exchange began");
        };
        hung_up.join().unwrap();
        assert!(matches!(err, BeginError::Handshake(FrameError::Closed)), "{err:?}");
    }

    #[test]
    fn a_request_the_root_helper_does_not_take_in_time_fails_as_the_request() {
        let more_than_the_socket_holds = RootRequest::Act {
            act: RootAct::Command {
                argv: vec!["x".repeat(8 * 1024 * 1024)],
                cwd: "/".into(),
            },
            thread_id: None,
        };
        for limit in [150, 1_000, 10_000].map(Duration::from_millis) {
            let (ours, mut helper) = pair();
            states_version(&mut helper, PROTOCOL_VERSION);
            match Exchange::begin(ours, &more_than_the_socket_holds, Instant::now() + limit) {
                Ok(_) => panic!("the exchange began"),
                Err(BeginError::Request(FrameError::TimedOut)) => return,
                Err(BeginError::Handshake(FrameError::TimedOut)) => {}
                Err(err) => panic!("{err:?}"),
            }
        }
        panic!("no handshake ended in time");
    }

    #[test]
    fn a_reply_that_comes_after_its_deadline_is_read_by_the_next_read() {
        let (ours, mut helper) = pair();
        states_version(&mut helper, PROTOCOL_VERSION);
        let mut exchange = Exchange::begin(ours, &RootRequest::Status { thread_id: None }, soon()).unwrap();
        let reply = RootReply::Ok {
            result: json!({ "done": true }),
        };
        let frame = encode_frame(&reply);
        let (first, rest) = frame.split_at(frame.len() / 2);
        std::io::Write::write_all(&mut helper, first).unwrap();
        let err = exchange
            .next_reply_before(Instant::now() + Duration::from_millis(60))
            .unwrap_err();
        assert!(matches!(err, FrameError::TimedOut), "{err:?}");
        std::io::Write::write_all(&mut helper, rest).unwrap();
        assert_eq!(exchange.next_reply_before(soon()).unwrap(), reply);
    }

    #[test]
    fn waiting_without_limit_outlasts_the_deadline_the_exchange_began_under() {
        let (ours, mut helper) = pair();
        states_version(&mut helper, PROTOCOL_VERSION);
        let limit = |exchange: &Exchange| {
            UnixStream::from(exchange.as_fd().try_clone_to_owned().unwrap())
                .read_timeout()
                .unwrap()
        };
        let mut exchange = Exchange::begin(ours, &RootRequest::Status { thread_id: None }, soon()).unwrap();
        assert!(limit(&exchange).is_some());
        exchange.wait_without_limit().unwrap();
        assert_eq!(limit(&exchange), None);
        write_frame(&mut helper, &RootReply::Running).unwrap();
        assert_eq!(exchange.next_reply().unwrap(), RootReply::Running);
    }

    #[test]
    fn a_password_is_answered_with_its_frame_alone() {
        let (ours, mut helper) = pair();
        states_version(&mut helper, PROTOCOL_VERSION);
        let request = RootRequest::Status { thread_id: None };
        let mut exchange = Exchange::begin(ours, &request, soon()).unwrap();
        let mut helper_side = FramedStream::from_stream(helper, MAX_REQUEST_FRAME);
        let hello = helper_side.read_frame_bytes_before(soon()).unwrap();
        assert!(crate::frames::states_version(&hello, PROTOCOL_VERSION));
        assert_eq!(helper_side.read_frame_before::<RootRequest>(soon()).unwrap(), request);

        let frame = password_frame(b"test-only-pw").unwrap();
        exchange.answer_password(&frame, soon()).unwrap();
        let heard = helper_side
            .read_secret_frame_before(MAX_PASSWORD_FRAME, soon())
            .unwrap();
        assert_eq!(heard.as_bytes(), frame.as_bytes());
        assert_eq!(
            password_from_frame(heard.as_bytes()).unwrap().as_bytes(),
            b"test-only-pw"
        );
        drop(exchange);
        assert!(matches!(
            helper_side.read_frame_bytes_before(soon()),
            Err(FrameError::Closed)
        ));
    }

    #[test]
    fn a_turn_is_answered_with_what_stays_and_nothing_else() {
        let (ours, mut helper) = pair();
        states_version(&mut helper, PROTOCOL_VERSION);
        write_frame(
            &mut helper,
            &json!({ "reply": "your_turn", "restart": ["kernel"], "packages": ["nss"] }),
        )
        .unwrap();
        let mut exchange = Exchange::begin(ours, &install(), soon()).unwrap();
        assert_eq!(
            exchange.next_reply().unwrap(),
            RootReply::YourTurn {
                restart: vec![RestartReason::Kernel],
                packages: vec!["nss".into()],
            }
        );
        let turn = UpdateTurn::GoOn {
            keep: vec!["nss".into()],
        };
        exchange.answer_turn(&turn, soon()).unwrap();
        for _ in ["version", "request"] {
            read_frame_bytes(&mut helper, MAX_REQUEST_FRAME).unwrap();
        }
        let answer = read_frame_bytes(&mut helper, MAX_REQUEST_FRAME).unwrap();
        assert_eq!(answer, br#"{"op":"go_on","keep":["nss"]}"#);
        assert_eq!(serde_json::from_slice::<UpdateTurn>(&answer).unwrap(), turn);
        for other in [
            json!({ "op": "go_on" }),
            json!({ "op": "go_on", "keep": [], "remove": ["nss"] }),
            json!({ "op": "stop", "keep": [] }),
        ] {
            assert!(serde_json::from_value::<UpdateTurn>(other).is_err());
        }
    }

    #[test]
    fn the_exchange_is_watched_and_its_peer_told_by_the_streams_own_descriptor() {
        let (ours, mut helper) = pair();
        states_version(&mut helper, PROTOCOL_VERSION);
        let raw = ours.as_raw_fd();
        let exchange = Exchange::begin(ours, &RootRequest::Status { thread_id: None }, soon()).unwrap();
        assert_eq!(exchange.as_raw_fd(), raw);
        assert_eq!(exchange.as_fd().as_raw_fd(), raw);
        assert_eq!(exchange.framed.raw_fd(), raw);
        assert_eq!(crate::peer_uid(&exchange).unwrap(), crate::current_euid());
    }
}
