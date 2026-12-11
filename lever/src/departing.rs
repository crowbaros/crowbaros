//! A harness Lever has stopped, seen to its end without holding up Lever's
//! loop: its input is closed, then it is sent `SIGTERM`, then killed, each
//! once the time for the step before has passed.

use crate::sys;
use std::io::Read;
use std::process::{Child, ChildStdout};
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
        }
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
            Ok(Some(_)) => return Some(self.ending_so_far()),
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

    /// Kills the harness and reaps it.
    pub(crate) fn kill(mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }

    /// Waits for the harness to end, as Lever does on its own way out.
    pub(crate) fn finish(mut self) -> Ending {
        loop {
            let now = Instant::now();
            if let Some(ending) = self.advance(now) {
                return ending;
            }
            std::thread::sleep(
                self.deadline
                    .saturating_duration_since(now)
                    .min(Duration::from_millis(10)),
            );
        }
    }

    fn ending_so_far(&self) -> Ending {
        match self.stage {
            Stage::Closed => Ending::Closed,
            Stage::Terminated => Ending::Terminated,
            Stage::Killed => Ending::Killed,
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
        let child = Command::new("sh")
            .args(["-c", script])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        HarnessProcess::from_child("test", child)
            .ok()
            .unwrap()
            .stop()
            .expect("the harness is still running")
    }

    fn run_out(mut departing: Departing) -> (Ending, Duration) {
        let started = Instant::now();
        loop {
            if let Some(ending) = departing.advance(Instant::now()) {
                return (ending, started.elapsed());
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn a_harness_that_ends_when_its_input_closes_is_told_so() {
        let (ending, _) = run_out(stopped("cat >/dev/null"));
        assert_eq!(ending, Ending::Closed);
    }

    #[test]
    fn stopping_returns_before_a_harness_that_lingers_has_ended() {
        let mut departing = stopped("trap '' TERM; while :; do sleep 0.05; done");
        let now = Instant::now();
        assert_eq!(departing.advance(now), None);
        assert!(departing.deadline() > now);
        let (ending, took) = run_out(departing);
        assert_eq!(ending, Ending::Killed);
        assert!(took >= CLOSE_PATIENCE + TERM_PATIENCE, "took {took:?}");
        assert!(took < Duration::from_secs(2), "took {took:?}");
    }

    #[test]
    fn a_harness_that_ignores_its_input_closing_is_sent_sigterm() {
        let (ending, took) = run_out(stopped("while :; do sleep 0.05; done"));
        assert_eq!(ending, Ending::Terminated);
        assert!(took >= CLOSE_PATIENCE, "took {took:?}");
    }

    #[test]
    fn what_a_harness_writes_as_it_ends_is_read_and_thrown_away() {
        let (ending, _) = run_out(stopped("cat >/dev/null; head -c 1000000 /dev/zero"));
        assert_eq!(ending, Ending::Closed);
    }

    #[test]
    fn finishing_waits_for_the_harness_to_be_gone() {
        let departing = stopped("while :; do sleep 0.05; done");
        let pid = departing.pid();
        assert_eq!(departing.finish(), Ending::Terminated);
        assert!(!std::path::Path::new(&format!("/proc/{pid}")).exists());
    }
}
