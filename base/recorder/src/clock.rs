// SPDX-License-Identifier: MIT
//! A recording's time, which the picture, the sound and the mark all go by.

use std::time::{Duration, Instant};

/// The time since a recording's first frame, less its pauses.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Clock {
    started: Option<Instant>,
    /// Each pause, and when it ended. Only the last may still run.
    pauses: Vec<(Instant, Option<Instant>)>,
}

impl Clock {
    /// Count from `at`.
    pub(crate) fn start(&mut self, at: Instant) {
        self.started.get_or_insert(at);
    }

    pub(crate) fn started(&self) -> Option<Instant> {
        self.started
    }

    pub(crate) fn is_paused(&self) -> bool {
        self.pauses.last().is_some_and(|(_, ended)| ended.is_none())
    }

    /// Stand still from `at`, once started.
    pub(crate) fn pause(&mut self, at: Instant) {
        if self.started.is_some() && !self.is_paused() {
            self.pauses.push((at, None));
        }
    }

    /// Go on from `at`.
    pub(crate) fn resume(&mut self, at: Instant) {
        if let Some((from, ended @ None)) = self.pauses.last_mut() {
            *ended = Some(at.max(*from));
        }
    }

    /// The recording's length at a moment, which may be before the last pause.
    pub(crate) fn elapsed(&self, at: Instant) -> Duration {
        let Some(started) = self.started else {
            return Duration::ZERO;
        };
        let paused: Duration = self
            .pauses
            .iter()
            .map(|(from, ended)| ended.map_or(at, |ended| ended.min(at)).saturating_duration_since(*from))
            .sum();
        at.saturating_duration_since(started).saturating_sub(paused)
    }
}

/// How far a recording is, for its sound to keep step.
pub(crate) struct Timing {
    pub clock: Clock,
    /// Frames left out of the picture so far.
    pub cut: u64,
    /// The frame the picture is at, those left out included.
    pub frame: u64,
    pub end: Option<Instant>,
    /// The encoder's side gave up.
    pub failed: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::{collection::vec, prelude::*};

    proptest! {
        #[test]
        fn a_recording_is_as_long_as_the_time_it_was_not_paused(
            steps in vec((0..500_u64, any::<bool>()), 1..40), looked in 0..8000_u64,
        ) {
            let origin = Instant::now();
            let mut clock = Clock::default();
            clock.pause(origin);
            prop_assert_eq!(clock.elapsed(origin), Duration::ZERO);
            clock.start(origin);
            let (mut now, mut paused, mut spans) = (0, false, Vec::new());
            for (millis, press) in steps {
                spans.push((now, now + millis, paused));
                now += millis;
                if press {
                    paused = !paused;
                    let at = origin + Duration::from_millis(now);
                    if paused { clock.pause(at) } else { clock.resume(at) }
                }
                prop_assert_eq!(clock.is_paused(), paused);
            }
            spans.push((now, u64::MAX, paused));
            let ran: u64 = spans
                .iter()
                .filter(|(.., paused)| !paused)
                .map(|(from, to, _)| (*to).min(looked).saturating_sub(*from))
                .sum();
            prop_assert_eq!(clock.elapsed(origin + Duration::from_millis(looked)), Duration::from_millis(ran));
        }
    }
}
