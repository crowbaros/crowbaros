//! The root helper's link to Fulcrum for YOLO mode (ADR 0073).
//!
//! The root helper holds one connection open to Fulcrum's ask socket. It
//! sends the record as a `yolo` request when it connects, and once in answer
//! to each `yolo` event, in order, and at no other time. When the person
//! turns YOLO mode on or off, or a timed YOLO mode's deadline comes, Fulcrum
//! sends a `yolo` event: the root helper records it and sends what the record
//! now says. At a timed rule's deadline the root helper removes it and sends
//! nothing, since Fulcrum ends the mode itself and says so in an event. When
//! Fulcrum is away or goes away, it connects again about once a second, for
//! as long as it runs, and removes a timed rule past its deadline each time.

use super::yolo::YoloRecord;
use crowbar_ipc::frames::{FrameError, FramedStream};
use crowbar_ipc::root_helper::{
    FULCRUM_ASK_VERSION, FulcrumAskReply, FulcrumAskRequest, FulcrumEvent, MAX_REPLY_FRAME, YoloMode,
};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);
const WRITE_TIMEOUT: Duration = Duration::from_secs(5);

/// The clock the link reads deadlines by, in Unix seconds.
pub(super) type Clock = Box<dyn Fn() -> u64 + Send + Sync>;

/// Where the link connects, what it keeps, and how often it looks again.
pub(super) struct YoloLink {
    pub(super) fulcrum_socket: PathBuf,
    pub(super) record: Arc<YoloRecord>,
    pub(super) now: Clock,
    /// The longest the link waits on Fulcrum before it looks at the clock.
    pub(super) poll: Duration,
    /// The wait before it connects again.
    pub(super) retry: Duration,
    pub(super) log: Box<dyn Fn(&str) + Send + Sync>,
}

impl YoloLink {
    /// Keeps the link up until `stop` is set: connects, serves the
    /// connection, and connects again after [`YoloLink::retry`] whenever it
    /// ends. A reason the link went down is logged when it differs from the
    /// last one, so a long wait for Fulcrum leaves one line.
    pub(super) fn keep(&self, stop: &AtomicBool) {
        let mut last_down = String::new();
        while !stop.load(Ordering::Acquire) {
            let (down, was_up) = self.serve_once(stop);
            if was_up || down != last_down {
                (self.log)(&format!("op=yolo.link outcome=down detail={down}"));
                last_down = down;
            }
            let until = Instant::now() + self.retry;
            while Instant::now() < until && !stop.load(Ordering::Acquire) {
                std::thread::sleep(self.retry.min(Duration::from_millis(50)));
            }
            self.record.end_if_past((self.now)());
        }
    }

    /// Connects to Fulcrum once and serves the connection until it ends or
    /// `stop` is set, returning why it ended and whether it came up.
    fn serve_once(&self, stop: &AtomicBool) -> (String, bool) {
        let deadline = Instant::now() + HANDSHAKE_TIMEOUT;
        let mut fulcrum = match FramedStream::connect_before(&self.fulcrum_socket, MAX_REPLY_FRAME, deadline) {
            Ok(stream) => stream,
            Err(err) => return (format!("connect_failed:{err}"), false),
        };
        if let Err(err) = fulcrum.handshake_before(FULCRUM_ASK_VERSION, deadline) {
            return (format!("handshake_failed:{err}"), false);
        }
        (self.log)("op=yolo.link outcome=up");
        (self.serve(&mut fulcrum, stop), true)
    }

    fn serve(&self, fulcrum: &mut FramedStream, stop: &AtomicBool) -> String {
        let mut said = match self.tell(fulcrum) {
            Ok(mode) => mode,
            Err(err) => return format!("write_failed:{err}"),
        };
        loop {
            if stop.load(Ordering::Acquire) {
                return "stopped".into();
            }
            let now = (self.now)();
            let wait = match said {
                YoloMode::Timed { until } if until <= now => {
                    self.record.end_if_past(now);
                    said = YoloMode::Off;
                    continue;
                }
                YoloMode::Timed { until } => self.poll.min(Duration::from_secs(until - now)),
                YoloMode::Off | YoloMode::UntilOff => self.poll,
            };
            let frame = match fulcrum.read_frame_bytes_before(Instant::now() + wait) {
                Ok(frame) => frame,
                Err(FrameError::TimedOut) => continue,
                Err(err) => return format!("read_failed:{err}"),
            };
            if self.take(&frame) {
                said = match self.tell(fulcrum) {
                    Ok(mode) => mode,
                    Err(err) => return format!("write_failed:{err}"),
                };
            }
        }
    }

    /// Sends Fulcrum what the record says now, and returns it.
    fn tell(&self, fulcrum: &mut FramedStream) -> Result<YoloMode, FrameError> {
        let mode = self.record.says((self.now)());
        fulcrum.write_frame_before(&FulcrumAskRequest::yolo(mode), Instant::now() + WRITE_TIMEOUT)?;
        Ok(mode)
    }

    /// Takes one frame from Fulcrum. Returns whether it was a `yolo` event,
    /// after which Fulcrum is told what the record says.
    fn take(&self, frame: &[u8]) -> bool {
        if let Ok(FulcrumEvent::Yolo { state, until }) = serde_json::from_slice::<FulcrumEvent>(frame) {
            let Some(mode) = YoloMode::from_wire(state, until) else {
                (self.log)("op=yolo.set outcome=refused:off_with_a_deadline");
                return true;
            };
            let label = match mode {
                YoloMode::Off => "off".to_string(),
                YoloMode::UntilOff => "on:until_off".to_string(),
                YoloMode::Timed { until } => format!("on:until={until}"),
            };
            match self.record.set(mode, (self.now)()) {
                Ok(()) => (self.log)(&format!("op=yolo.set outcome=ok:{label}")),
                Err(err) => (self.log)(&format!("op=yolo.set outcome=refused:{label} detail={err}")),
            }
            return true;
        }
        match serde_json::from_slice::<FulcrumAskReply>(frame) {
            Ok(FulcrumAskReply::Ok) => {}
            Ok(FulcrumAskReply::Error { message }) => {
                (self.log)(&format!("op=yolo.link outcome=fulcrum_error detail={message}"));
            }
            Ok(FulcrumAskReply::Ask { .. }) => (self.log)("op=yolo.link outcome=unexpected_ask_reply"),
            Err(err) => (self.log)(&format!("op=yolo.link outcome=unreadable_frame detail={err}")),
        }
        false
    }
}
