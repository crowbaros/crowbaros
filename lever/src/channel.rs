//! Framed protocol v1 handling for Lever's surface, person, and tool sockets.
//!
//! Decoupled from `service` behind [`RequestDispatcher`] so framing and
//! backpressure can be tested or reused without importing Lever's service core.

use crate::log::{Event, Log};
use crate::version::PROTOCOL_VERSION;
use crowbar_ipc::frames::{self, FrameDecoder};
use crowbar_ipc::secret::wipe;
use crowbar_protocol::lever as wire;
use serde::Serialize;
use serde_json::Value;
use std::collections::{HashSet, VecDeque};
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};

/// Maximum inbound JSON frame length on Lever's sockets (24 MiB), sized to carry
/// `MAX_SEND_IMAGES` base64-encoded PNG attachments alongside message text.
pub use wire::SURFACE_MAX_FRAME;

/// No frame Lever sends is longer than this (4 MiB). A message that is goes
/// in parts, each a frame no longer, which the peer joins.
pub const SENT_MAX_FRAME: usize = frames::DEFAULT_MAX_FRAME;

/// An event with the `seq` Lever gave it.
#[derive(Serialize)]
pub struct Sequenced<'a, T: Serialize> {
    #[serde(flatten)]
    pub event: &'a T,
    pub seq: u64,
}

/// A reply as Lever sends it: one the contract's [`wire::Reply`] names, or
/// one of the replies that say more or less than it can.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum ReplyFrame {
    Reply(Box<wire::Reply>),
    StoppedAll(wire::StoppedAll),
    TerminalTextTaken(wire::TerminalTextTaken),
    UnnamedThreadRefused(wire::UnnamedThreadRefused),
}

impl ReplyFrame {
    fn search_request(&self) -> Option<u64> {
        if let Self::Reply(reply) = self
            && let wire::Reply::HistoryResults { request, .. } = reply.as_ref()
        {
            Some(*request)
        } else {
            None
        }
    }
}

impl From<wire::Reply> for ReplyFrame {
    fn from(reply: wire::Reply) -> Self {
        Self::Reply(Box::new(reply))
    }
}

impl From<wire::StoppedAll> for ReplyFrame {
    fn from(reply: wire::StoppedAll) -> Self {
        Self::StoppedAll(reply)
    }
}

impl From<wire::TerminalTextTaken> for ReplyFrame {
    fn from(reply: wire::TerminalTextTaken) -> Self {
        Self::TerminalTextTaken(reply)
    }
}

/// An event as Lever sends it: one the contract's [`wire::Event`] names, or
/// the `message` of a turn a wait started.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum EventFrame {
    Event(Box<wire::Event>),
    WaitMessage(Box<wire::WaitMessage>),
}

impl From<wire::Event> for EventFrame {
    fn from(event: wire::Event) -> Self {
        Self::Event(Box::new(event))
    }
}

/// One broadcast event targeted at peers subscribed to `thread_id`.
pub struct Broadcast {
    pub thread_id: String,
    pub message: EventFrame,
}

/// One deferred reply targeted at a specific peer connection.
pub struct PeerReply {
    pub peer_id: u64,
    pub message: ReplyFrame,
    pub subscribe: Option<String>,
}

/// Outbound messages produced by harness activity or timers.
#[derive(Default)]
pub struct Effects {
    pub broadcasts: Vec<Broadcast>,
    pub replies: Vec<PeerReply>,
}

/// Result of handling one decoded client request on a [`Peer`].
pub struct DispatchResult<B> {
    pub reply: Option<ReplyFrame>,
    pub subscribe: Option<String>,
    pub broadcasts: Vec<B>,
}

/// Port between the framed channel layer and the request handler (`Service`).
pub trait RequestDispatcher {
    type Broadcast;

    fn dispatch_request(
        &mut self,
        peer_id: u64,
        channel: Channel,
        peer: Option<PeerProcess>,
        request: &Value,
        log: &mut Log,
    ) -> DispatchResult<Self::Broadcast>;
}
/// Once this many bytes of replies wait for a peer, Lever reads no more from
/// it, and answers no more of what it has read from it, until the peer has
/// taken them. A peer that reads slowly, or not at all, is then held where it
/// is: its own writes stall, nothing it sent is lost, and the replies Lever
/// keeps for it stay within one reply of this mark.
const WAITING_MARK: usize = 1024 * 1024;
/// Events are not held back as replies are: a thread goes on working whether
/// or not a peer that watches it reads. So a peer that lets this many bytes
/// of events wait, over and above the longest one still waiting, is closed,
/// and the last frame it reads says why. The record has everything it
/// missed, and `resume` reads it. The longest
/// event is set aside because a peer is behind for what it has not read, not
/// for the size of what it is sent: one event longer than this reaches a
/// peer that reads, with the events that follow it.
const EVENT_BACKLOG: usize = 4 * WAITING_MARK;

/// How long Lever waits on a peer before it closes it. A peer that has
/// stated its version and owes Lever nothing has no deadline, however long it
/// stays quiet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Deadlines {
    /// From connecting to stating its version.
    pub version: Duration,
    /// From beginning a frame to finishing it, and, while Lever keeps the
    /// mark of replies for it or waits only for it to take what it is owed,
    /// between one byte it takes and the next.
    pub stall: Duration,
}

impl Deadlines {
    pub const DEFAULT: Self = Self {
        version: Duration::from_secs(10),
        stall: Duration::from_secs(30),
    };
}

/// The process that connected, as the kernel saw it then, and when it
/// started, so it is not mistaken for a process given its ID later.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PeerProcess {
    pub pid: u32,
    pub start_time: Option<u64>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Channel {
    pub peer: &'static str,
    pub whose: &'static str,
    pub uid: u32,
    pub is_person: bool,
    pub is_tool: bool,
}

pub struct Peer {
    id: u64,
    /// The process that connected, as the kernel saw it then.
    process: Option<PeerProcess>,
    stream: UnixStream,
    channel: Channel,
    reader: FrameDecoder,
    write_buf: Vec<u8>,
    private_output: bool,
    /// Bytes of events queued for this peer, less every byte it has taken
    /// since: how far behind the threads it watches it has fallen. A reply it
    /// takes counts too, so a peer still reading a long reply is given that
    /// much more room.
    events_waiting: usize,
    /// The events still waiting that are longer than every event queued
    /// after them, longest first: each with its length and where it ends in
    /// all that was ever queued for this peer. The first is the longest
    /// event still waiting, and it goes when the peer has taken it.
    longest_events: VecDeque<(usize, u64)>,
    /// Bytes ever queued for this peer, and bytes it has ever taken.
    queued: u64,
    taken: u64,
    /// Where, in all that was ever queued for this peer, the frame it is
    /// partway through ends. No further than `taken` when it is partway
    /// through none.
    frame_end: u64,
    /// The peer let more events wait than Lever keeps for it.
    fell_behind: bool,
    /// Lever closed the peer for what it sent.
    broke_protocol: bool,
    /// Lever is sending this peer the rest of the frame it is partway
    /// through and the frame that says why it closes, and nothing more.
    parting: bool,
    /// Requests this peer sent may be waiting, read and unanswered, for it
    /// to take the replies before them.
    held: bool,
    /// This peer has one request waiting on an asynchronous reply from the
    /// harness (such as `models` or `set-model`). Further requests from this
    /// peer stay buffered until that reply is delivered.
    waiting_reply: bool,
    refusal_key: Option<String>,
    pending_search: Option<u64>,
    /// The peer has closed its sending side. It is still owed the replies to
    /// what it sent.
    input_ended: bool,
    /// Lever found it could send this peer nothing more.
    lost: bool,
    subscriptions: HashSet<String>,
    pub(crate) missed_list: Option<MissedList>,
    handshaked: bool,
    closing: bool,
    closed_logged: bool,
    connected: Instant,
    frame_since: Option<Instant>,
    stalled_since: Option<Instant>,
}

#[derive(Clone, Copy)]
pub(crate) struct MissedList {
    pub(crate) finished: bool,
}

impl Drop for Peer {
    fn drop(&mut self) {
        if self.private_output {
            wipe(&mut self.write_buf);
        }
    }
}

impl Peer {
    pub fn new(id: u64, stream: UnixStream, channel: Channel) -> Self {
        let process = crowbar_ipc::peer_cred(&stream)
            .ok()
            .map(|cred| cred.pid)
            .filter(|pid| *pid != 0)
            .map(|pid| PeerProcess {
                pid,
                start_time: crate::sys::start_time(pid),
            });
        Self {
            id,
            process,
            stream,
            channel,
            reader: FrameDecoder::new_private(SURFACE_MAX_FRAME),
            write_buf: Vec::new(),
            private_output: false,
            events_waiting: 0,
            longest_events: VecDeque::new(),
            queued: 0,
            taken: 0,
            frame_end: 0,
            fell_behind: false,
            broke_protocol: false,
            parting: false,
            held: false,
            waiting_reply: false,
            refusal_key: None,
            pending_search: None,
            input_ended: false,
            lost: false,
            subscriptions: HashSet::new(),
            missed_list: None,
            handshaked: false,
            closing: false,
            closed_logged: false,
            connected: Instant::now(),
            frame_since: None,
            stalled_since: None,
        }
    }

    pub fn id(&self) -> u64 {
        self.id
    }

    pub fn is_person(&self) -> bool {
        self.channel.is_person
    }

    pub fn fd(&self) -> RawFd {
        self.stream.as_raw_fd()
    }

    pub fn wants_write(&self) -> bool {
        !self.write_buf.is_empty()
    }

    /// Whether Lever reads more from this peer: not while replies wait up
    /// to the mark, not while requests it has read are unanswered, and not
    /// while a deferred reply from the harness is in flight.
    pub fn wants_read(&self) -> bool {
        !self.closing && !self.input_ended && !self.held && !self.waiting_reply && self.write_buf.len() < WAITING_MARK
    }

    /// Whether requests this peer sent wait to be answered, and it has taken
    /// enough of its replies for Lever to answer more of them.
    pub fn is_held(&self) -> bool {
        self.held && !self.closing && !self.waiting_reply && self.write_buf.len() < WAITING_MARK
    }

    pub(crate) fn ready_for_search(&mut self) -> bool {
        if self.pending_search.is_none() || self.closing || self.lost || self.waiting_reply {
            return false;
        }
        if self.write_buf.len() >= WAITING_MARK {
            self.held = true;
        }
        !self.held
    }

    /// Delivers a deferred reply. Only the ordinary reply releases buffered
    /// requests. Search results are keyed by the latest accepted request.
    pub fn deliver_reply(&mut self, msg: &ReplyFrame, subscribe: Option<String>) {
        if let Some(request) = msg.search_request() {
            if self.pending_search != Some(request) || !self.ready_for_search() {
                return;
            }
            self.pending_search = None;
            self.queue(msg);
            if self.input_ended {
                self.closing = true;
            }
            return;
        }
        self.waiting_reply = false;
        if let Some(thread_id) = subscribe {
            self.subscriptions.insert(thread_id);
        }
        let key = self.refusal_key.take().filter(|_| msg.names_no_request());
        if let ReplyFrame::Reply(message) = msg
            && let wire::Reply::Fleet(result) = message.as_ref()
            && matches!(result.as_ref(), wire::FleetReply::Offered { .. })
        {
            let mut frame = zeroize::Zeroizing::new(Vec::with_capacity(1028));
            if frames::write_private_frame(&mut *frame, msg, 1024).is_err() {
                self.lost = true;
                return;
            }
            self.queue_frame(&frame);
            self.private_output = true;
        } else if let Some(key) = key {
            self.queue(&msg.clone().for_request(key));
        } else {
            self.queue(msg);
        }
        if !self.closing {
            self.held = true;
        }
    }

    pub fn is_done(&self) -> bool {
        self.closing && self.write_buf.is_empty()
    }

    pub fn is_on(&self, channel: Channel) -> bool {
        self.channel == channel
    }

    pub fn is_subscribed(&self, thread_id: &str) -> bool {
        self.handshaked && !self.closing && !self.lost && self.subscriptions.contains(thread_id)
    }

    fn queue<T: Serialize>(&mut self, msg: &T) -> Option<usize> {
        if self.closing {
            return None;
        }
        match frames::try_encode_frame_parts(msg, SENT_MAX_FRAME) {
            Ok(frame) => self.queue_frame(&frame),
            Err(_) => None,
        }
    }

    fn queue_frame(&mut self, frame: &[u8]) -> Option<usize> {
        if self.closing {
            return None;
        }
        self.queued += frame.len() as u64;
        if self.private_output && self.write_buf.capacity() - self.write_buf.len() < frame.len() {
            let mut grown = Vec::with_capacity(self.write_buf.len() + frame.len());
            grown.extend_from_slice(&self.write_buf);
            wipe(&mut self.write_buf);
            self.write_buf = grown;
        }
        self.write_buf.extend_from_slice(frame);
        Some(frame.len())
    }

    /// Queues an event of a thread this peer watches, with the `seq` Lever
    /// gave it.
    pub fn queue_event<T: Serialize>(&mut self, event: &T, seq: u64) -> bool {
        if let Some(length) = self.queue(&Sequenced { event, seq }) {
            while self
                .longest_events
                .back()
                .is_some_and(|(longest, _)| *longest <= length)
            {
                self.longest_events.pop_back();
            }
            self.longest_events.push_back((length, self.queued));
            self.events_waiting += length;
            true
        } else {
            false
        }
    }

    /// Whether this peer reads the events Lever has for it. Logs why when it
    /// does not, and Lever then drops it.
    pub fn keeps_up(&mut self, log: &mut Log) -> bool {
        let longest = self.longest_events.front().map_or(0, |(length, _)| *length);
        if self.events_waiting <= EVENT_BACKLOG + longest {
            return true;
        }
        self.fell_behind = true;
        if !self.closed_logged {
            self.closed_logged = true;
            let _ = log.write(
                Event::Connection,
                &format!(
                    "closed, {} left more than {} MiB of events unread",
                    self.channel.peer,
                    EVENT_BACKLOG / (1024 * 1024)
                ),
            );
        }
        false
    }

    /// Lever can send this peer nothing more, and will drop it at its next
    /// turn in the loop, once what it sent has been carried out.
    pub fn lose(&mut self) {
        self.lost = true;
    }

    pub fn is_lost(&self) -> bool {
        self.lost
    }

    pub fn is_parting(&self) -> bool {
        self.parting
    }

    /// The threads this peer watches, among them anything else it is
    /// subscribed to.
    pub fn subscriptions(&self) -> impl Iterator<Item = &str> {
        self.subscriptions.iter().map(String::as_str)
    }

    /// Ends what Lever sends a peer that fell behind with `last`, so the
    /// peer reads why it was closed. Lever drops every frame the peer has
    /// not begun to take, keeps the rest of the one it is partway through,
    /// and puts `last` after it. It reads nothing more from the peer and
    /// sends it no more events, and closes it once it has taken them.
    /// Returns whether the peer is still to take them; `false` for a peer
    /// that did not fall behind.
    pub fn part(&mut self, last: &EventFrame, seq: u64) -> bool {
        if !self.will_part() {
            return false;
        }
        self.parting = true;
        self.stalled_since = None;
        let _ = self.stream.shutdown(std::net::Shutdown::Read);
        self.lost = false;
        self.subscriptions.clear();
        let begun = usize::try_from(self.frame_end.saturating_sub(self.taken)).unwrap_or(usize::MAX);
        self.discard_from(begun);
        self.events_waiting = 0;
        self.longest_events.clear();
        self.closing = false;
        self.queue(&Sequenced { event: last, seq });
        self.closing = true;
        if !self.private_output {
            self.write_buf.shrink_to_fit();
        }
        self.reader = FrameDecoder::new_private(SURFACE_MAX_FRAME);
        self.on_writable()
    }

    /// Whether [`Peer::part`] would part this peer: it fell behind, and is
    /// neither parting already nor closed for what it sent.
    pub fn will_part(&self) -> bool {
        self.fell_behind && !self.parting && !self.broke_protocol
    }

    /// Gives up on a parting peer that has not taken why it was closed, to
    /// make room for a new connection. Lever drops it at its next turn.
    pub fn give_way(&mut self) {
        self.lost = true;
    }

    /// Whether a parting peer was given up on.
    pub fn gave_way(&self) -> bool {
        self.parting && self.lost
    }

    /// Drops what is queued for this peer from `kept` bytes on. `kept` is
    /// where a frame begins.
    fn discard_from(&mut self, kept: usize) {
        if kept < self.write_buf.len() {
            self.queued -= (self.write_buf.len() - kept) as u64;
            if self.private_output {
                wipe(&mut self.write_buf[kept..]);
            }
            self.write_buf.truncate(kept);
        }
    }

    /// Carries out the requests a peer sent whole before it went, with
    /// nobody to answer: a message it sent is still the person's message,
    /// and a stop it sent still stops the turn. That takes in what it sent
    /// and Lever had not yet read. Not for a peer Lever closed for what it
    /// sent, whose later frames mean nothing.
    pub fn finish_requests<D: RequestDispatcher>(&mut self, service: &mut D, log: &mut Log) -> Vec<D::Broadcast> {
        // Bound reads so a continuously writing peer cannot starve shutdown.
        const MOST_READS: usize = 1024;
        let mut broadcasts = Vec::new();
        let mut buf = [0u8; 8192];
        let mut reads = 0;
        while !self.closing {
            match self.reader.next_frame() {
                Ok(Some(mut frame)) => {
                    let kept = self.write_buf.len();
                    self.handle_frame(&frame, service, log, &mut broadcasts);
                    wipe(&mut frame);
                    self.discard_from(kept);
                    continue;
                }
                Ok(None) => {}
                Err(_) => {
                    self.broke_protocol = true;
                    break;
                }
            }
            if self.input_ended || reads == MOST_READS {
                break;
            }
            reads += 1;
            match self.stream.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    self.reader.push(&buf[..n]);
                    wipe(&mut buf[..n]);
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(_) => break,
            }
        }
        broadcasts
    }

    /// Lever is about to drop this peer. Logs that it left, unless its close
    /// is in the log already, so each peer that goes has one line saying so.
    pub fn on_gone(&mut self, log: &mut Log) {
        if !self.closed_logged {
            self.closed_logged = true;
            let _ = log.write(Event::Connection, &format!("{} left", self.channel.peer));
        }
    }

    fn close_with_reason(&mut self, why: &str, log: &mut Log) {
        if !self.closed_logged {
            self.closed_logged = true;
            let _ = log.write(Event::Connection, &format!("closed, {why}"));
        }
        self.broke_protocol = true;
        self.closing = true;
    }

    /// Reads once and answers every complete frame that read finished, then
    /// writes what it can. Returns `(alive, broadcasts)` where `broadcasts`
    /// should be delivered to every subscribed peer.
    pub fn on_readable<D: RequestDispatcher>(&mut self, service: &mut D, log: &mut Log) -> (bool, Vec<D::Broadcast>) {
        let mut buf = [0u8; 8192];
        let n = loop {
            match self.stream.read(&mut buf) {
                Ok(n) => break n,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => return (self.on_writable(), Vec::new()),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(_) => {
                    if !self.closed_logged {
                        self.closed_logged = true;
                        let _ = log.write(Event::Connection, &format!("{} disconnected", self.channel.peer));
                    }
                    return (false, Vec::new());
                }
            }
        };

        if n == 0 {
            if !self.closed_logged {
                self.closed_logged = true;
                let peer = self.channel.peer;
                let msg = if self.handshaked {
                    format!("{peer} left")
                } else {
                    format!("{peer} left before it stated a version")
                };
                let _ = log.write(Event::Connection, &msg);
            }
            self.input_ended = true;
            if !self.held && !self.waiting_reply && self.pending_search.is_none() {
                self.closing = true;
            }
            return (self.on_writable(), Vec::new());
        }

        self.reader.push(&buf[..n]);
        wipe(&mut buf[..n]);
        let broadcasts = self.dispatch(service, log);
        (self.on_writable(), broadcasts)
    }

    /// Answers the requests read from this peer, in order, until the replies
    /// that wait for it reach the mark. The rest wait, read and unanswered,
    /// until the peer has taken replies: a peer that sends many requests and
    /// reads no reply has Lever keep one reply past the mark for it, not one
    /// for every request.
    ///
    /// It also stops at a request that has something to tell who is
    /// watching, so that is told before the next request is answered: a
    /// `resume` that follows a `send` then reads a record whose new turn its
    /// peer has been told of once, not twice.
    pub fn dispatch<D: RequestDispatcher>(&mut self, service: &mut D, log: &mut Log) -> Vec<D::Broadcast> {
        let mut broadcasts = Vec::new();
        self.held = false;
        while !self.closing && !self.waiting_reply {
            if self.write_buf.len() >= WAITING_MARK {
                self.held = true;
                break;
            }
            match self.reader.next_frame() {
                Ok(Some(mut frame)) => {
                    self.handle_frame(&frame, service, log, &mut broadcasts);
                    wipe(&mut frame);
                    if self.waiting_reply {
                        break;
                    }
                    if !broadcasts.is_empty() {
                        self.held = true;
                        break;
                    }
                }
                Ok(None) => {
                    if self.input_ended && self.pending_search.is_none() {
                        self.closing = true;
                    }
                    break;
                }
                Err(err) => self.close_with_reason(&err.to_string(), log),
            }
        }
        broadcasts
    }

    /// Flushes queued outbound bytes. Returns `false` if the peer is finished or
    /// errored and should be removed.
    pub fn on_writable(&mut self) -> bool {
        while !self.write_buf.is_empty() {
            match self.stream.write(&self.write_buf) {
                Ok(0) => return false,
                Ok(n) => {
                    self.stalled_since = None;
                    self.pass_frames(n);
                    if self.private_output {
                        let left = self.write_buf.len() - n;
                        self.write_buf.copy_within(n.., 0);
                        wipe(&mut self.write_buf[left..]);
                        self.write_buf.truncate(left);
                        self.private_output = left != 0;
                    } else {
                        self.write_buf.drain(..n);
                    }
                    self.events_waiting = self.events_waiting.saturating_sub(n);
                    self.taken += n as u64;
                    while self.longest_events.front().is_some_and(|(_, ends)| *ends <= self.taken) {
                        self.longest_events.pop_front();
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(_) => return false,
            }
        }
        !self.is_done()
    }

    /// Moves `frame_end` past the messages the next `taken` bytes reach,
    /// read from their frames' length headers: past the last part of a
    /// message that goes in parts.
    fn pass_frames(&mut self, taken: usize) {
        let mut next = usize::try_from(self.frame_end.saturating_sub(self.taken)).unwrap_or(usize::MAX);
        let mut in_parts = false;
        while next < taken || in_parts {
            let Some(header) = self
                .write_buf
                .get(next..next + 4)
                .and_then(|header| <[u8; 4]>::try_from(header).ok())
            else {
                next = next.max(taken);
                break;
            };
            let length = u32::from_be_bytes(header);
            in_parts = length > 1 && self.write_buf.get(next + 4) == Some(&frames::PART_MARK);
            next += 4 + length as usize;
        }
        self.frame_end = self.taken + next as u64;
    }

    /// Starts and stops this peer's clocks as of `now`, and closes it when
    /// one has run out, with one line in the log saying why. Returns when the
    /// next one runs out, if any runs.
    pub fn clock(&mut self, now: Instant, deadlines: Deadlines, log: &mut Log) -> Option<Instant> {
        if self.lost {
            return None;
        }
        if self.stalled_since.is_some_and(|since| since + deadlines.stall <= now) && !self.on_writable() {
            self.lost = true;
            return None;
        }
        let mid_frame = self.handshaked && self.wants_read() && !self.reader.is_empty();
        self.frame_since = mid_frame.then(|| self.frame_since.unwrap_or(now));
        let stalled = self.write_buf.len() >= WAITING_MARK || (self.closing && !self.write_buf.is_empty());
        self.stalled_since = stalled.then(|| self.stalled_since.unwrap_or(now));

        let peer = self.channel.peer;
        let within = Self::span(deadlines.version);
        let stall = Self::span(deadlines.stall);
        let (due, why) = [
            (!self.handshaked && !self.closing).then(|| {
                (
                    self.connected + deadlines.version,
                    format!("{peer} stated no version within {within}"),
                )
            }),
            self.frame_since.map(|since| {
                (
                    since + deadlines.stall,
                    format!("{peer} left a frame unfinished for {stall}"),
                )
            }),
            self.stalled_since.map(|since| {
                (
                    since + deadlines.stall,
                    format!("{peer} took nothing of what waits for it for {stall}"),
                )
            }),
        ]
        .into_iter()
        .flatten()
        .min_by_key(|(due, _)| *due)?;
        if now < due {
            return Some(due);
        }
        let only_left = self.input_ended && !self.broke_protocol && !self.parting;
        if !self.closed_logged || only_left {
            self.closed_logged = true;
            let _ = log.write(Event::Connection, &format!("closed, {why}"));
        }
        if !self.handshaked {
            self.closing = true;
        }
        self.lost = true;
        None
    }

    fn span(span: Duration) -> String {
        if span.subsec_nanos() == 0 {
            format!("{} s", span.as_secs())
        } else {
            format!("{} ms", span.as_millis())
        }
    }

    fn handle_frame<D: RequestDispatcher>(
        &mut self,
        frame: &[u8],
        service: &mut D,
        log: &mut Log,
        broadcasts: &mut Vec<D::Broadcast>,
    ) {
        self.frame_since = None;
        if !self.handshaked {
            if !frames::states_version(frame, PROTOCOL_VERSION as u32) {
                let peer = self.channel.peer;
                self.close_with_reason(
                    &format!("{peer}'s first frame did not state version {PROTOCOL_VERSION}"),
                    log,
                );
                return;
            }
            self.handshaked = true;
            let _ = log.write(
                Event::Connection,
                &format!("{} stated version {PROTOCOL_VERSION}", self.channel.peer),
            );
            self.queue_frame(&frames::version_frame(frames::VERSION_1));
            return;
        }

        let Ok(mut value) = serde_json::from_slice::<Value>(frame) else {
            let peer = self.channel.peer;
            self.close_with_reason(&format!("{peer} sent invalid JSON"), log);
            return;
        };

        let process = self.process.filter(|process| {
            !matches!(value["op"].as_str(), Some("fleet" | "linked-project"))
                || matches!(
                    crowbar_ipc::cgroup::caller_for_peer_under(
                        &self.stream,
                        process.pid,
                        crowbar_ipc::cgroup::DEFAULT_LEVER_CGROUP_PATH
                    ),
                    Ok(crowbar_ipc::cgroup::CgroupCaller::Other)
                )
        });
        let mut outcome = service.dispatch_request(self.id, self.channel, process, &value, log);
        let refusal_key = refusal_key(&value);
        if value["op"] == "fleet"
            && let Some(code) = value.get_mut("code")
            && let Value::String(text) = code.take()
        {
            drop(wire::SecretValue::new(text));
        }
        let private = match value["op"].as_str() {
            Some("answer-secret") => value.get_mut("values"),
            Some("send") => value.get_mut("secrets"),
            _ => None,
        };
        if let Some(fields) = private.and_then(Value::as_object_mut) {
            for field in fields.values_mut() {
                if let Value::String(text) = field.take() {
                    drop(wire::SecretValue::new(text));
                }
            }
        }
        if let Some(key) = &refusal_key
            && outcome.reply.as_ref().is_some_and(ReplyFrame::names_no_request)
        {
            outcome.reply = outcome.reply.map(|reply| reply.for_request(key.clone()));
        }
        match outcome.reply {
            Some(reply) => {
                if reply.search_request().is_some() {
                    self.pending_search = None;
                }
                if self.queue(&reply).is_some()
                    && outcome.subscribe.is_some()
                    && let ReplyFrame::Reply(message) = &reply
                    && matches!(message.as_ref(), wire::Reply::List { .. })
                {
                    self.missed_list = None;
                }
            }
            None => {
                if !self.channel.is_tool
                    && value["op"] == "search-history"
                    && let Some(request) = value["request"].as_u64()
                {
                    self.pending_search = Some(request);
                } else {
                    self.waiting_reply = true;
                    self.refusal_key = refusal_key;
                }
            }
        }
        if let Some(thread_id) = outcome.subscribe {
            self.subscriptions.insert(thread_id);
        }
        broadcasts.extend(outcome.broadcasts);
    }
}

fn refusal_key(request: &Value) -> Option<String> {
    let field = match request["op"].as_str()? {
        "send" | "recheck" => "request",
        "resume" => "thread",
        _ => return None,
    };
    request[field].as_str().map(str::to_owned)
}

#[cfg(test)]
mod tests {
    mod search;

    use super::*;
    use serde_json::json;
    use std::path::PathBuf;

    struct FakeDispatcher {
        seen: Vec<Value>,
        reply_payload: ReplyFrame,
        answers_later: bool,
    }

    impl RequestDispatcher for FakeDispatcher {
        type Broadcast = String;

        fn dispatch_request(
            &mut self,
            _peer_id: u64,
            _channel: Channel,
            _peer: Option<PeerProcess>,
            request: &Value,
            _log: &mut Log,
        ) -> DispatchResult<String> {
            self.seen.push(request.clone());
            DispatchResult {
                reply: match request["op"].as_str() {
                    Some("search-history" | "models") => None,
                    _ if self.answers_later => None,
                    _ => Some(self.reply_payload.clone()),
                },
                subscribe: None,
                broadcasts: Vec::new(),
            }
        }
    }

    fn test_channel() -> Channel {
        Channel {
            peer: "person",
            whose: "person",
            uid: 1000,
            is_person: true,
            is_tool: false,
        }
    }

    fn test_log(name: &str) -> (Log, PathBuf) {
        let dir = PathBuf::from("/tmp").join(format!("crowbar-lever-channel-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let log = Log::open(dir.join("lever.log")).unwrap();
        (log, dir)
    }

    #[test]
    fn peer_handshakes_dispatches_and_rejects_oversized_frame_without_service() {
        let (server, mut client) = UnixStream::pair().unwrap();
        server.set_nonblocking(true).unwrap();
        let mut peer = Peer::new(1, server, test_channel());
        let mut dispatcher = FakeDispatcher {
            seen: Vec::new(),
            reply_payload: wire::Reply::Ok.into(),
            answers_later: false,
        };
        let (mut log, dir) = test_log("handshake");

        client
            .write_all(&frames::encode_frame(&json!({ "version": PROTOCOL_VERSION })))
            .unwrap();
        client
            .write_all(&frames::encode_frame(&json!({ "op": "status" })))
            .unwrap();

        let (alive, broadcasts) = peer.on_readable(&mut dispatcher, &mut log);
        assert!(alive);
        assert!(broadcasts.is_empty());
        assert_eq!(dispatcher.seen, vec![json!({ "op": "status" })]);

        let hello: Value = frames::read_frame(&mut client, SURFACE_MAX_FRAME).unwrap();
        assert_eq!(hello, json!({ "version": PROTOCOL_VERSION }));
        let reply: Value = frames::read_frame(&mut client, SURFACE_MAX_FRAME).unwrap();
        assert_eq!(reply, json!({ "reply": "ok" }));

        let big_send = json!({
            "op": "send",
            "text": "two large images",
            "images": [
                { "mime_type": "image/png", "data_base64": "A".repeat(2_500_000) },
                { "mime_type": "image/png", "data_base64": "B".repeat(2_500_000) }
            ]
        });
        let big_frame = frames::encode_frame(&big_send);
        let mut writer = client.try_clone().unwrap();
        let write_thread = std::thread::spawn(move || {
            writer.write_all(&big_frame).unwrap();
        });
        while dispatcher.seen.len() < 2 {
            let (alive, _) = peer.on_readable(&mut dispatcher, &mut log);
            assert!(alive, "multi-image send over 4 MiB must stay connected");
            if dispatcher.seen.len() < 2 {
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
        }
        write_thread.join().unwrap();
        assert!(peer.on_writable());
        let reply: Value = frames::read_frame(&mut client, SURFACE_MAX_FRAME).unwrap();
        assert_eq!(reply, json!({ "reply": "ok" }));

        let oversized = ((SURFACE_MAX_FRAME as u32) + 1).to_be_bytes();
        client.write_all(&oversized).unwrap();
        let (alive, _) = peer.on_readable(&mut dispatcher, &mut log);
        assert!(!alive);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn peer_holds_back_requests_past_waiting_mark_and_drops_slow_event_reader() {
        let (server, _client) = UnixStream::pair().unwrap();
        server.set_nonblocking(true).unwrap();
        let mut peer = Peer::new(2, server, test_channel());
        let (mut log, dir) = test_log("backpressure");

        let big = json!({ "reply": "ok", "pad": "x".repeat(WAITING_MARK) });
        peer.queue(&big);
        assert!(
            !peer.wants_read(),
            "peer should pause reads once WAITING_MARK is reached"
        );

        let event = EventFrame::from(wire::Event::Text {
            thread: "t-1".to_string(),
            turn: 1,
            text: "y".repeat(WAITING_MARK),
        });
        for _ in 0..6 {
            peer.queue_event(&event, 1);
        }
        assert!(!peer.keeps_up(&mut log), "peer past EVENT_BACKLOG should be dropped");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_peer_that_fell_behind_and_broke_the_protocol_is_told_nothing() {
        let (server, mut client) = UnixStream::pair().unwrap();
        server.set_nonblocking(true).unwrap();
        let mut peer = Peer::new(5, server, test_channel());
        let (mut log, dir) = test_log("broke");
        let event = EventFrame::from(wire::Event::Text {
            thread: "t-1".to_string(),
            turn: 1,
            text: "y".repeat(WAITING_MARK),
        });
        while peer.keeps_up(&mut log) {
            peer.queue_event(&event, 1);
        }
        client
            .write_all(&frames::encode_frame(&json!({ "op": "status" })))
            .unwrap();
        let mut dispatcher = FakeDispatcher {
            seen: Vec::new(),
            reply_payload: wire::Reply::Ok.into(),
            answers_later: false,
        };
        peer.finish_requests(&mut dispatcher, &mut log);
        let closed = EventFrame::from(wire::Event::Closed {
            why: wire::ClosedWhy::FellBehind,
            threads: Vec::new(),
        });
        assert!(!peer.part(&closed, 2));
        assert!(!peer.is_parting());
        drop(peer);
        assert!(
            frames::read_frame::<Value>(&mut client, SURFACE_MAX_FRAME).is_err(),
            "a peer that broke the protocol reads no closed frame"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_peer_that_fell_behind_reads_the_frame_it_was_partway_through_then_why_it_was_closed() {
        let (server, mut client) = UnixStream::pair().unwrap();
        server.set_nonblocking(true).unwrap();
        let mut peer = Peer::new(3, server, test_channel());
        peer.subscriptions.insert("t-1".to_string());
        let (mut log, dir) = test_log("parting");

        let event = EventFrame::from(wire::Event::Text {
            thread: "t-1".to_string(),
            turn: 1,
            text: "y".repeat(WAITING_MARK),
        });
        let mut sent = 0;
        while peer.keeps_up(&mut log) {
            assert!(sent < 64, "the peer never fell behind");
            peer.queue_event(&event, 1);
            sent += 1;
            assert!(peer.on_writable());
        }
        assert!(
            peer.taken > 0 && peer.frame_end > peer.taken,
            "the peer is partway through a frame"
        );

        let (keeping_up, _keeping_up_client) = UnixStream::pair().unwrap();
        let mut keeping_up = Peer::new(4, keeping_up, test_channel());
        assert!(
            !keeping_up.part(&event, 2),
            "a peer that did not fall behind is not parted"
        );

        let closed = EventFrame::from(wire::Event::Closed {
            why: wire::ClosedWhy::FellBehind,
            threads: vec!["t-1".to_string()],
        });
        assert!(peer.part(&closed, 2), "the peer has the closing frame still to take");
        assert_eq!(
            client.write(b"more").map_err(|error| error.kind()).err(),
            Some(io::ErrorKind::BrokenPipe),
            "a peer writing to Lever is not left blocked"
        );
        assert!(!peer.wants_read());
        assert!(!peer.is_subscribed("t-1"));
        assert!(!peer.part(&closed, 2), "a peer is parted once");

        let reader = std::thread::spawn(move || {
            let mut frames = Vec::new();
            while let Ok(frame) = frames::read_frame::<Value>(&mut client, SURFACE_MAX_FRAME) {
                frames.push(frame);
            }
            frames
        });
        while peer.on_writable() {
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        drop(peer);
        let frames = reader.join().unwrap();

        let (last, before) = frames.split_last().unwrap();
        assert_eq!(
            last,
            &json!({ "event": "closed", "why": "fell-behind", "threads": ["t-1"], "seq": 2 })
        );
        assert!(before.len() < sent, "frames the peer had not begun were dropped");
        assert!(before.iter().all(|frame| frame["event"] == "text"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn log_lines(dir: &std::path::Path) -> Vec<String> {
        std::fs::read_to_string(dir.join("lever.log"))
            .unwrap()
            .lines()
            .map(str::to_string)
            .collect()
    }

    #[test]
    fn a_refusal_says_which_message_or_thread_it_refuses_whenever_it_comes() {
        let refused = |thread: Option<&str>| -> ReplyFrame {
            wire::Reply::Error {
                code: wire::ErrorCode::StorageError,
                message: "The disk is full.".into(),
                request: None,
                thread: thread.map(str::to_owned),
            }
            .into()
        };
        for (request, key) in [
            (
                json!({"op":"send","thread":"t-1","text":"go","request":"send-1"}),
                json!("send-1"),
            ),
            (
                json!({"op":"recheck","thread":"t-1","request":"send-2"}),
                json!("send-2"),
            ),
            (json!({"op":"send","thread":"t-1","text":"go"}), Value::Null),
            (json!({"op":"resume","thread":"t-1"}), json!("t-1")),
            (json!({"op":"set-model","thread":"t-1","model":"m"}), Value::Null),
        ] {
            for later in [false, true] {
                let (mut peer, mut client, mut dispatcher) = versioned_peer(40);
                let (mut log, dir) = test_log("refusal-key");
                dispatcher.reply_payload = refused(None);
                dispatcher.answers_later = later;
                client.write_all(&frames::encode_frame(&request)).unwrap();
                assert!(peer.on_readable(&mut dispatcher, &mut log).0);
                if later {
                    peer.deliver_reply(&refused(None), None);
                }
                assert!(peer.on_writable());
                let reply: Value = frames::read_frame(&mut client, SURFACE_MAX_FRAME).unwrap();
                assert_eq!(reply["request"], key, "{request} later: {later}");

                dispatcher.answers_later = false;
                dispatcher.reply_payload = refused(None);
                client
                    .write_all(&frames::encode_frame(&json!({"op":"status"})))
                    .unwrap();
                peer.dispatch(&mut dispatcher, &mut log);
                assert!(peer.on_readable(&mut dispatcher, &mut log).0);
                assert!(peer.on_writable());
                let next: Value = frames::read_frame(&mut client, SURFACE_MAX_FRAME).unwrap();
                assert_eq!(next["request"], Value::Null, "the next refusal is about something else");
                let _ = std::fs::remove_dir_all(&dir);
            }
        }
        let named = refused(Some("t-2"));
        assert!(!named.names_no_request());
    }

    fn versioned_peer(id: u64) -> (Peer, UnixStream, FakeDispatcher) {
        let (server, mut client) = UnixStream::pair().unwrap();
        server.set_nonblocking(true).unwrap();
        let mut peer = Peer::new(id, server, test_channel());
        let mut dispatcher = FakeDispatcher {
            seen: Vec::new(),
            reply_payload: wire::Reply::Ok.into(),
            answers_later: false,
        };
        client
            .write_all(&frames::encode_frame(&json!({ "version": PROTOCOL_VERSION })))
            .unwrap();
        let (mut log, dir) = test_log(&format!("versioned-{id}"));
        assert!(peer.on_readable(&mut dispatcher, &mut log).0);
        let hello: Value = frames::read_frame(&mut client, SURFACE_MAX_FRAME).unwrap();
        assert_eq!(hello, json!({ "version": PROTOCOL_VERSION }));
        let _ = std::fs::remove_dir_all(&dir);
        (peer, client, dispatcher)
    }

    #[test]
    fn a_peer_that_states_no_version_in_time_is_closed_with_one_line_saying_why() {
        let (server, _client) = UnixStream::pair().unwrap();
        let mut peer = Peer::new(6, server, test_channel());
        let (mut log, dir) = test_log("no-version");
        let deadlines = Deadlines::DEFAULT;

        let due = peer.clock(peer.connected, deadlines, &mut log);
        assert_eq!(due, Some(peer.connected + deadlines.version));
        assert!(!peer.is_lost());

        assert_eq!(
            peer.clock(peer.connected + deadlines.version, deadlines, &mut log),
            None
        );
        assert!(peer.is_lost());
        assert_eq!(
            peer.clock(peer.connected + deadlines.version, deadlines, &mut log),
            None
        );
        peer.on_gone(&mut log);

        let lines = log_lines(&dir);
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(
            lines[0].ends_with("connection: closed, person stated no version within 10 s"),
            "{lines:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_peer_that_stated_its_version_and_owes_nothing_has_no_deadline() {
        let (mut peer, _client, _dispatcher) = versioned_peer(7);
        let (mut log, dir) = test_log("idle");
        let later = peer.connected + Duration::from_secs(24 * 60 * 60);
        assert_eq!(peer.clock(later, Deadlines::DEFAULT, &mut log), None);
        assert!(!peer.is_lost());
        assert!(log_lines(&dir).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_peer_that_stops_partway_through_a_frame_is_closed_once_the_stall_deadline_passes() {
        let (mut peer, mut client, mut dispatcher) = versioned_peer(8);
        let (mut log, dir) = test_log("partial");
        let deadlines = Deadlines::DEFAULT;

        let frame = frames::encode_frame(&json!({ "op": "status" }));
        client.write_all(&frame[..frame.len() - 1]).unwrap();
        assert!(peer.on_readable(&mut dispatcher, &mut log).0);
        assert!(dispatcher.seen.is_empty());

        let begun = Instant::now();
        assert_eq!(peer.clock(begun, deadlines, &mut log), Some(begun + deadlines.stall));
        let nearly = begun + Duration::from_millis(29_999);
        assert_eq!(peer.clock(nearly, deadlines, &mut log), Some(begun + deadlines.stall));
        assert_eq!(peer.clock(begun + deadlines.stall, deadlines, &mut log), None);
        assert!(peer.is_lost());

        let lines = log_lines(&dir);
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(
            lines[0].ends_with("connection: closed, person left a frame unfinished for 30 s"),
            "{lines:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_peer_that_finishes_its_frame_stops_the_clock() {
        let (mut peer, mut client, mut dispatcher) = versioned_peer(9);
        let (mut log, dir) = test_log("finished");
        let deadlines = Deadlines::DEFAULT;

        let frame = frames::encode_frame(&json!({ "op": "status" }));
        client.write_all(&frame[..2]).unwrap();
        assert!(peer.on_readable(&mut dispatcher, &mut log).0);
        let begun = Instant::now();
        assert!(peer.clock(begun, deadlines, &mut log).is_some());

        client.write_all(&frame[2..]).unwrap();
        assert!(peer.on_readable(&mut dispatcher, &mut log).0);
        assert_eq!(dispatcher.seen, vec![json!({ "op": "status" })]);
        assert_eq!(peer.clock(begun + deadlines.stall, deadlines, &mut log), None);
        assert!(!peer.is_lost());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_peer_that_takes_none_of_its_waiting_replies_is_closed_and_one_that_takes_some_is_not() {
        let (mut peer, mut client, _dispatcher) = versioned_peer(10);
        let (mut log, dir) = test_log("stalled");
        let deadlines = Deadlines::DEFAULT;

        let big = json!({ "reply": "ok", "pad": "x".repeat(WAITING_MARK) });
        for _ in 0..4 {
            peer.queue(&big);
        }
        assert!(peer.on_writable());
        assert!(!peer.wants_read());

        let full = Instant::now();
        assert_eq!(peer.clock(full, deadlines, &mut log), Some(full + deadlines.stall));

        client.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let mut taken = vec![0u8; 64 * 1024];
        client.read_exact(&mut taken).unwrap();
        assert!(peer.on_writable());
        let later = full + Duration::from_millis(29_999);
        assert_eq!(
            peer.clock(later, deadlines, &mut log),
            Some(later + deadlines.stall),
            "taking a byte starts the clock again"
        );
        assert!(!peer.is_lost());

        assert_eq!(peer.clock(later + deadlines.stall, deadlines, &mut log), None);
        assert!(peer.is_lost());
        let lines = log_lines(&dir);
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(
            lines[0].ends_with("connection: closed, person took nothing of what waits for it for 30 s"),
            "{lines:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_peer_that_reads_without_the_socket_reporting_room_is_not_closed_for_a_stall() {
        let (mut peer, mut client, _dispatcher) = versioned_peer(11);
        let (mut log, dir) = test_log("reads-unseen");
        let deadlines = Deadlines::DEFAULT;

        let big = json!({ "reply": "ok", "pad": "x".repeat(WAITING_MARK) });
        for _ in 0..4 {
            peer.queue(&big);
        }
        assert!(peer.on_writable());
        let full = Instant::now();
        assert!(peer.clock(full, deadlines, &mut log).is_some());

        client.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let mut taken = vec![0u8; 64 * 1024];
        client.read_exact(&mut taken).unwrap();
        let due = full + deadlines.stall;
        assert_eq!(
            peer.clock(due, deadlines, &mut log),
            Some(due + deadlines.stall),
            "Lever tries the peer once more before it gives up on it"
        );
        assert!(!peer.is_lost());
        assert!(log_lines(&dir).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_frame_begun_in_the_read_that_finished_the_one_before_it_has_its_own_clock() {
        let (mut peer, mut client, mut dispatcher) = versioned_peer(12);
        let (mut log, dir) = test_log("next-frame");
        let deadlines = Deadlines::DEFAULT;

        let frame = frames::encode_frame(&json!({ "op": "status" }));
        client.write_all(&frame[..2]).unwrap();
        assert!(peer.on_readable(&mut dispatcher, &mut log).0);
        let first = Instant::now();
        assert_eq!(peer.clock(first, deadlines, &mut log), Some(first + deadlines.stall));

        let mut rest = frame[2..].to_vec();
        rest.extend_from_slice(&frame[..2]);
        client.write_all(&rest).unwrap();
        assert!(peer.on_readable(&mut dispatcher, &mut log).0);
        assert_eq!(dispatcher.seen.len(), 1);

        let second = first + Duration::from_secs(29);
        assert_eq!(peer.clock(second, deadlines, &mut log), Some(second + deadlines.stall));
        assert_eq!(
            peer.clock(first + deadlines.stall, deadlines, &mut log),
            Some(second + deadlines.stall)
        );
        assert!(!peer.is_lost());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_peer_that_fell_behind_and_takes_nothing_more_is_given_up_after_the_stall_deadline() {
        let (server, _client) = UnixStream::pair().unwrap();
        server.set_nonblocking(true).unwrap();
        let mut peer = Peer::new(13, server, test_channel());
        peer.handshaked = true;
        let (mut log, dir) = test_log("parting-stall");
        let deadlines = Deadlines::DEFAULT;

        let event = EventFrame::from(wire::Event::Text {
            thread: "t-1".to_string(),
            turn: 1,
            text: "y".repeat(WAITING_MARK),
        });
        while peer.keeps_up(&mut log) {
            peer.queue_event(&event, 1);
            assert!(peer.on_writable());
        }
        let behind = Instant::now();
        assert_eq!(peer.clock(behind, deadlines, &mut log), Some(behind + deadlines.stall));
        let closed = EventFrame::from(wire::Event::Closed {
            why: wire::ClosedWhy::FellBehind,
            threads: Vec::new(),
        });
        assert!(peer.part(&closed, 2));

        let parted = behind + Duration::from_secs(29);
        assert_eq!(peer.clock(parted, deadlines, &mut log), Some(parted + deadlines.stall));
        assert_eq!(
            peer.clock(behind + deadlines.stall, deadlines, &mut log),
            Some(parted + deadlines.stall)
        );
        assert!(!peer.gave_way(), "parting starts a fresh window");
        assert_eq!(peer.clock(parted + deadlines.stall, deadlines, &mut log), None);
        assert!(peer.gave_way());
        let lines = log_lines(&dir);
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(lines[0].contains("left more than"), "{lines:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_peer_that_closed_its_sending_side_and_reads_nothing_is_closed_after_the_stall_deadline() {
        let (mut peer, client, mut dispatcher) = versioned_peer(14);
        let (mut log, dir) = test_log("half-closed");
        let deadlines = Deadlines::DEFAULT;

        let chunk = json!({ "reply": "ok", "pad": "x".repeat(64 * 1024) });
        while peer.write_buf.is_empty() {
            peer.queue(&chunk);
            assert!(peer.on_writable());
        }
        assert!(peer.write_buf.len() < WAITING_MARK);
        client.shutdown(std::net::Shutdown::Write).unwrap();
        assert!(peer.on_readable(&mut dispatcher, &mut log).0);
        assert!(peer.closing && !peer.write_buf.is_empty());

        let ended = Instant::now();
        assert_eq!(peer.clock(ended, deadlines, &mut log), Some(ended + deadlines.stall));
        assert_eq!(peer.clock(ended + deadlines.stall, deadlines, &mut log), None);
        assert!(peer.is_lost());
        let lines = log_lines(&dir);
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert!(lines[0].ends_with("connection: person left"), "{lines:?}");
        assert!(
            lines[1].ends_with("connection: closed, person took nothing of what waits for it for 30 s"),
            "{lines:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
        drop(client);
    }

    #[test]
    fn an_event_longer_than_a_frame_goes_in_parts_and_a_peer_parted_partway_through_it_reads_it_whole() {
        let (server, mut client) = UnixStream::pair().unwrap();
        server.set_nonblocking(true).unwrap();
        let mut peer = Peer::new(3, server, test_channel());
        peer.subscriptions.insert("t-1".to_string());
        let (mut log, dir) = test_log("parting-in-parts");

        let text = "y".repeat(SENT_MAX_FRAME + SENT_MAX_FRAME / 2);
        let event = EventFrame::from(wire::Event::Text {
            thread: "t-1".to_string(),
            turn: 1,
            text: text.clone(),
        });
        let mut sent = 0;
        while peer.keeps_up(&mut log) {
            assert!(sent < 64, "the peer never fell behind");
            sent += 1;
            peer.queue_event(&event, sent);
            assert!(peer.on_writable());
        }
        let closed = EventFrame::from(wire::Event::Closed {
            why: wire::ClosedWhy::FellBehind,
            threads: vec!["t-1".to_string()],
        });
        assert!(peer.part(&closed, sent + 1));

        let reader = std::thread::spawn(move || {
            let mut frames = Vec::new();
            loop {
                let mut header = [0u8; 4];
                if client.read_exact(&mut header).is_err() {
                    break;
                }
                let mut body = vec![0u8; u32::from_be_bytes(header) as usize];
                client.read_exact(&mut body).unwrap();
                frames.push(body);
            }
            frames
        });
        while peer.on_writable() {
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        drop(peer);
        let frames = reader.join().unwrap();

        assert!(frames.iter().all(|frame| frame.len() <= SENT_MAX_FRAME));
        let mut decoder = FrameDecoder::new(usize::MAX);
        for frame in &frames {
            decoder.push(&(frame.len() as u32).to_be_bytes());
            decoder.push(frame);
        }
        let mut messages = Vec::new();
        while let Some(message) = decoder.next_frame().unwrap() {
            messages.push(serde_json::from_slice::<Value>(&message).unwrap());
        }
        assert!(frames.len() > messages.len(), "the events went in parts");
        let (last, before) = messages.split_last().unwrap();
        assert_eq!(last["event"], "closed");
        assert_eq!(last["seq"], sent + 1);
        assert!(!before.is_empty() && (before.len() as u64) < sent);
        for (number, message) in before.iter().enumerate() {
            assert_eq!(message["text"].as_str(), Some(text.as_str()));
            assert_eq!(message["seq"], number as u64 + 1);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sequenced_timeline_events_emit_distinct_order_and_stream_seq_keys() {
        use crowbar_protocol::lever::{
            ActState, ActWire, CompactionState, CompactionWire, Event as WireEvent, SubagentEventWire, SubagentState,
        };

        let events = [
            WireEvent::Act {
                thread: "t-1".into(),
                turn: 1,
                act: ActWire {
                    id: "act-1".into(),
                    kind: "command".into(),
                    title: "cargo test".into(),
                    state: ActState::Done,
                    generated_image: None,
                    viewed_images: Vec::new(),
                    detail: None,
                    at: Some(0),
                    seq: Some(5),
                },
            },
            WireEvent::Thought {
                thread: "t-1".into(),
                turn: 1,
                thought: "th-1".into(),
                text: "Planning".into(),
                at: Some(0),
                seq: Some(6),
            },
            WireEvent::Compaction {
                thread: "t-1".into(),
                turn: 1,
                compaction: CompactionWire {
                    id: "cmp-1".into(),
                    state: CompactionState::Completed,
                    started: Some(10),
                    ended: Some(11),
                    at: Some(0),
                    seq: Some(7),
                },
            },
            WireEvent::Subagent {
                thread: "t-1".into(),
                turn: 1,
                subagent: SubagentEventWire {
                    parent: None,
                    controls: None,
                    id: "sub-1".into(),
                    title: "Helper".into(),
                    state: SubagentState::Working,
                    error: None,
                    started: Some(10),
                    ended: None,
                    at: Some(0),
                    seq: Some(8),
                    messages: Vec::new(),
                    acts: Vec::new(),
                },
            },
            WireEvent::Steered {
                thread: "t-1".into(),
                turn: 1,
                queued: None,
                steer: crowbar_protocol::lever::SteerWire {
                    text: "Switch approach".into(),
                    at: None,
                    seq: Some(9),
                    created_at: None,
                    shares: Vec::new(),
                    images: Vec::new(),
                    documents: Vec::new(),
                    sender: None,
                },
            },
        ];

        for (offset, event) in events.iter().enumerate() {
            let expected_order = 5 + offset as u64;
            let raw = serde_json::to_string(&Sequenced { event, seq: 99 }).unwrap();
            assert_eq!(raw.matches("\"seq\":").count(), 1, "duplicate seq in {raw}");
            assert_eq!(raw.matches("\"order\":").count(), 1, "missing order in {raw}");
            let value: Value = serde_json::from_str(&raw).unwrap();
            assert_eq!(value["seq"], 99);
            assert_eq!(value["order"], expected_order);
        }
    }
}
