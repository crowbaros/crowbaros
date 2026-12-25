//! A harness Lever has stopped, seen to its end without holding up Lever's
//! loop: its input is closed, then it is sent `SIGTERM`, then killed, each
//! once the time for the step before has passed.

use crate::sys;
use std::any::Any;
use std::io::Read;
use std::os::unix::process::ExitStatusExt;
use std::process::{Child, ChildStdout, ExitStatus};
use std::time::{Duration, Instant};

/// How long a stopped harness has to end once its input closes, before Lever
/// sends it `SIGTERM`.
const CLOSE_PATIENCE: Duration = Duration::from_millis(200);
/// How long a stopped harness has to end after `SIGTERM`, before Lever kills it.
const TERM_PATIENCE: Duration = Duration::from_millis(500);
/// How often Lever looks again for a killed harness that has yet to be reaped.
const KILL_RECHECK: Duration = Duration::from_millis(50);
/// Most bytes Lever reads and throws away from a stopped harness in one wake.
const DISCARD_BUDGET: usize = 256 * 1024;

/// How a harness Lever stopped came to its end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Ending {
    /// It ended once its input closed.
    Closed,
    /// It ended once sent `SIGTERM`.
    Terminated,
    /// It was killed, having not ended after `SIGTERM`.
    Killed,
    /// Something else waited for it, so how it ended is not known.
    Unknown,
}

impl Ending {
    /// How the harness ended, as Lever's log tells it.
    pub(crate) fn describe(self) -> &'static str {
        match self {
            Self::Closed => "ended once its input closed",
            Self::Terminated => "ended once sent SIGTERM",
            Self::Killed => "was killed, having not ended after SIGTERM",
            Self::Unknown => "is gone",
        }
    }
}

/// A harness whose input Lever has closed, and that Lever sees to its end
/// without waiting on it: each [`Departing::advance`] sends `SIGTERM` or
/// kills it once its time is up, and reaps it once it has ended.
pub struct Departing {
    child: Child,
    /// Read and thrown away each time Lever moves the harness on, so a
    /// harness that writes as it ends is not ended early by a closed pipe.
    stdout: ChildStdout,
    stage: Stage,
    deadline: Instant,
    held: Option<Box<dyn Any>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Stage {
    Closed,
    Terminated,
    Killed,
}

impl Departing {
    /// Takes on a harness whose input has just closed.
    pub(crate) fn new(child: Child, stdout: ChildStdout) -> Self {
        Self {
            child,
            stdout,
            stage: Stage::Closed,
            deadline: Instant::now() + CLOSE_PATIENCE,
            held: None,
        }
    }

    /// Keeps `held` until this harness is seen to its end, as the reader of
    /// its standard error.
    pub(crate) fn holding(mut self, held: Box<dyn Any>) -> Self {
        self.held = Some(held);
        self
    }

    pub(crate) fn pid(&self) -> u32 {
        self.child.id()
    }

    /// When Lever next has to act on this harness if it has not ended.
    pub(crate) fn deadline(&self) -> Instant {
        self.deadline
    }

    /// Reaps the harness if it has ended, or signals it if its time is up.
    /// Returns how it ended once it has.
    pub(crate) fn advance(&mut self, now: Instant) -> Option<Ending> {
        self.discard_output();
        match self.child.try_wait() {
            Ok(Some(status)) => return Some(self.ending_of(status)),
            Err(_) => return Some(Ending::Unknown),
            Ok(None) => {}
        }
        if now < self.deadline {
            return None;
        }
        match self.stage {
            Stage::Closed => {
                sys::signal_pid(self.child.id(), libc::SIGTERM);
                self.stage = Stage::Terminated;
                self.deadline = now + TERM_PATIENCE;
            }
            Stage::Terminated | Stage::Killed => {
                let _ = self.child.kill();
                self.stage = Stage::Killed;
                self.deadline = now + KILL_RECHECK;
            }
        }
        None
    }

    /// Kills the harness and reaps it. Returns how it ended when it had
    /// already ended before it could be killed.
    pub(crate) fn kill(mut self) -> Option<Ending> {
        match self.child.try_wait() {
            Ok(Some(status)) => return Some(self.ending_of(status)),
            Err(_) => return Some(Ending::Unknown),
            Ok(None) => {}
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
        None
    }

    fn ending_of(&self, status: ExitStatus) -> Ending {
        match status.signal() {
            Some(libc::SIGKILL) => Ending::Killed,
            Some(libc::SIGTERM) => Ending::Terminated,
            _ if self.stage == Stage::Closed => Ending::Closed,
            _ => Ending::Terminated,
        }
    }

    fn discard_output(&mut self) {
        let mut buf = [0u8; 16384];
        for _ in 0..DISCARD_BUDGET / buf.len() {
            match self.stdout.read(&mut buf) {
                Ok(0) | Err(_) => return,
                Ok(_) => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::harness_process::HarnessProcess;
    use std::process::{Command, Stdio};

    fn stopped(script: &str) -> Departing {
        let mut child = Command::new("sh")
            .args(["-c", script])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut ready = [0u8; 6];
        child.stdout.as_mut().unwrap().read_exact(&mut ready).unwrap();
        assert_eq!(&ready, b"ready\n");
        let process = HarnessProcess::from_child("test", child).ok().unwrap();
        let asked = Instant::now();
        let departing = process.stop().expect("the harness is still running");
        assert!(departing.deadline() >= asked + CLOSE_PATIENCE);
        departing
    }

    fn just_before(deadline: Instant) -> Instant {
        deadline.checked_sub(Duration::from_millis(1)).unwrap()
    }

    fn ended_at(departing: &mut Departing, now: Instant) -> Ending {
        let limit = Instant::now() + Duration::from_secs(20);
        loop {
            if let Some(ending) = departing.advance(now) {
                return ending;
            }
            assert!(Instant::now() < limit, "the harness never ended");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn a_harness_that_ends_when_its_input_closes_is_told_so() {
        let mut departing = stopped("echo ready; cat >/dev/null");
        let before = just_before(departing.deadline());
        assert_eq!(ended_at(&mut departing, before), Ending::Closed);
    }

    #[test]
    fn stopping_returns_before_a_harness_that_lingers_has_ended() {
        let mut departing = stopped("trap '' TERM; echo ready; while :; do sleep 0.05; done");
        let pid = departing.pid();
        let due = departing.deadline();
        assert_eq!(departing.advance(just_before(due)), None);
        assert_eq!(departing.deadline(), due);
        assert_eq!(departing.advance(due), None);
        assert_eq!(departing.deadline(), due + TERM_PATIENCE);
        let due = departing.deadline();
        assert_eq!(departing.advance(just_before(due)), None);
        assert_eq!(departing.deadline(), due);
        assert_eq!(departing.advance(due), None);
        assert_eq!(departing.deadline(), due + KILL_RECHECK);
        assert_eq!(ended_at(&mut departing, due), Ending::Killed);
        assert!(!std::path::Path::new(&format!("/proc/{pid}")).exists());
    }

    #[test]
    fn a_harness_that_ignores_its_input_closing_is_sent_sigterm() {
        let mut departing = stopped("echo ready; while :; do sleep 0.05; done");
        let due = departing.deadline();
        assert_eq!(departing.advance(just_before(due)), None);
        assert_eq!(departing.advance(due), None);
        assert_eq!(ended_at(&mut departing, due), Ending::Terminated);
    }

    #[test]
    fn what_a_harness_writes_as_it_ends_is_read_and_thrown_away() {
        let mut departing = stopped("echo ready; cat >/dev/null; head -c 1000000 /dev/zero");
        let before = just_before(departing.deadline());
        assert_eq!(ended_at(&mut departing, before), Ending::Closed);
    }
}
