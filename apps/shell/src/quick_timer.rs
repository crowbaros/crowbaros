// SPDX-License-Identifier: MIT
//! The quick timer the calendar popover counts down.

use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Phase {
    Ready,
    Running(Instant),
    Paused,
    Finished,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct QuickTimer {
    pub(crate) preset_secs: u32,
    pub(crate) phase: Phase,
    remaining: Duration,
}

impl Default for QuickTimer {
    fn default() -> Self {
        Self::with_preset(300)
    }
}

impl QuickTimer {
    pub(crate) fn with_preset(secs: u32) -> Self {
        Self {
            preset_secs: secs,
            phase: Phase::Ready,
            remaining: Duration::from_secs(u64::from(secs)),
        }
    }

    pub(crate) fn toggle(&mut self, now: Instant) {
        match self.phase {
            Phase::Running(_) => {
                self.tick(now);
                if !self.remaining.is_zero() {
                    self.phase = Phase::Paused;
                }
            }
            Phase::Ready | Phase::Paused | Phase::Finished => {
                if self.phase == Phase::Finished {
                    self.reset();
                }
                self.phase = Phase::Running(now + self.remaining);
            }
        }
    }

    pub(crate) fn reset(&mut self) {
        *self = Self::with_preset(self.preset_secs);
    }

    pub(crate) fn tick(&mut self, now: Instant) -> bool {
        let Phase::Running(deadline) = self.phase else {
            return false;
        };
        let before = self.seconds();
        self.remaining = deadline.saturating_duration_since(now);
        if self.remaining.is_zero() {
            self.phase = Phase::Finished;
        }
        self.seconds() != before
    }

    fn seconds(self) -> u64 {
        self.remaining.as_secs() + u64::from(self.remaining.subsec_nanos() != 0)
    }

    pub(crate) fn formatted(self) -> String {
        let secs = self.seconds();
        format!("{:02}:{:02}", secs / 60, secs % 60)
    }

    pub(crate) fn progress(self) -> f32 {
        1. - self.seconds() as f32 / self.preset_secs.max(1) as f32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quick_timer_counts_down_and_stops_at_zero() {
        let now = Instant::now();
        let mut timer = QuickTimer::with_preset(2);
        assert_eq!(timer.formatted(), "00:02");
        assert!(!timer.tick(now));
        timer.toggle(now);
        assert!(!timer.tick(now + Duration::from_millis(999)));
        assert!(timer.tick(now + Duration::from_secs(1)));
        assert_eq!(timer.formatted(), "00:01");
        assert_eq!(timer.progress(), 0.5);
        assert!(timer.tick(now + Duration::from_secs(2)));
        assert_eq!(timer.formatted(), "00:00");
        assert_eq!(timer.phase, Phase::Finished);
        assert!(!timer.tick(now + Duration::from_secs(3)));
        timer.toggle(now + Duration::from_secs(4));
        assert_eq!(timer.formatted(), "00:02");
        assert!(matches!(timer.phase, Phase::Running(_)));
        timer.reset();
        assert_eq!(timer.formatted(), "00:02");
        assert_eq!(timer.phase, Phase::Ready);
    }

    #[test]
    fn pause_keeps_the_subsecond_remainder_and_a_late_pause_does_not_restart() {
        let now = Instant::now();
        let mut timer = QuickTimer::with_preset(5);
        timer.toggle(now);
        timer.toggle(now + Duration::from_millis(3750));
        assert_eq!(timer.phase, Phase::Paused);
        assert_eq!(timer.formatted(), "00:02");
        let resume = now + Duration::from_secs(100);
        assert!(!timer.tick(resume));
        timer.toggle(resume);
        assert!(timer.tick(resume + Duration::from_millis(250)));
        assert_eq!(timer.formatted(), "00:01");
        timer.toggle(resume + Duration::from_millis(1300));
        assert_eq!(timer.phase, Phase::Finished);
        assert_eq!(timer.formatted(), "00:00");
    }
}
