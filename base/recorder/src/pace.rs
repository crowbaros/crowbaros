// SPDX-License-Identifier: MIT
//! The recording's clock: which frame is due when, whatever arrives.

use std::time::{Duration, Instant};

/// A moment by which something is given up. It may come nearer while it is
/// waited for.
pub(crate) type By<'a> = &'a (dyn Fn() -> Instant + Sync);

pub(crate) const RATE: u32 = 60;
const NANOS: u128 = 1_000_000_000;

/// How many frames a recording of this length has. Frame `n` is shown from
/// `n / RATE` seconds on, and a recording has one frame at the least.
pub(crate) fn frames_by(elapsed: Duration) -> u64 {
    let frames = (elapsed.as_nanos() * u128::from(RATE)).div_ceil(NANOS).max(1);
    u64::try_from(frames).unwrap_or(u64::MAX)
}

/// The first moment at which [`frames_by`] counts frame `frame`, from zero.
pub(crate) fn due_at(frame: u64) -> Duration {
    let nanos = u128::from(frame) * NANOS / u128::from(RATE) + 1;
    Duration::from_nanos(u64::try_from(nanos).unwrap_or(u64::MAX))
}

/// The frames written so far, and where they came from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Tally {
    /// Pictures Fulcrum captured.
    pub captured: u64,
    /// Of those, the ones that are in the recording.
    pub shown: u64,
    /// Frames of the recording.
    pub frames: u64,
    /// Frames left out, for an encoder too slow to write every one.
    pub cut: u64,
}

impl Tally {
    /// The first frame neither written nor cut.
    pub(crate) fn next_frame(&self) -> u64 {
        self.frames + self.cut
    }

    /// Frames still to write for a recording to be `elapsed` long.
    pub(crate) fn owed(&self, elapsed: Duration) -> u64 {
        frames_by(elapsed).saturating_sub(self.next_frame())
    }

    /// Leave out all but `kept` of the frames owed.
    pub(crate) fn cut_to(&mut self, elapsed: Duration, kept: u64) {
        self.cut += self.owed(elapsed).saturating_sub(kept);
    }

    /// One frame is written, which shows a new picture or the last again.
    pub(crate) fn wrote(&mut self, new_picture: bool) {
        self.frames += 1;
        self.shown += u64::from(new_picture);
    }

    /// Frames that show the picture before them again.
    pub(crate) fn repeated(&self) -> u64 {
        self.frames.saturating_sub(self.shown)
    }

    /// Pictures that came and went between two frames.
    pub(crate) fn dropped(&self) -> u64 {
        self.captured.saturating_sub(self.shown)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::{collection::vec, prelude::*};

    proptest! {
        #[test]
        fn a_recording_has_sixty_frames_a_second_less_those_cut(
            steps in vec((0..200_000_u64, any::<bool>(), 0..20_u64, 0..20_u64), 1..200),
        ) {
            let mut tally = Tally::default();
            let mut elapsed = Duration::ZERO;
            for (micros, picture, kept, most) in steps {
                elapsed += Duration::from_micros(micros);
                tally.captured += u64::from(picture);
                let mut fresh = picture;
                tally.cut_to(elapsed, kept);
                prop_assert!(tally.owed(elapsed) <= kept);
                for _ in 0..tally.owed(elapsed).min(most) {
                    tally.wrote(std::mem::take(&mut fresh));
                }
                prop_assert_eq!(tally.next_frame() + tally.owed(elapsed), frames_by(elapsed));
                prop_assert_eq!(tally.repeated() + tally.shown, tally.frames);
                prop_assert_eq!(tally.dropped() + tally.shown, tally.captured);
            }
            tally.cut_to(elapsed, 0);
            let length = u128::from(tally.next_frame()) * NANOS;
            let wanted = elapsed.as_nanos() * u128::from(RATE);
            prop_assert!(length >= wanted && length < wanted.max(1) + NANOS);
        }

        #[test]
        fn a_frame_is_due_from_its_own_moment_and_no_sooner(frame in 1..100_000_000_u64) {
            prop_assert_eq!(frames_by(due_at(frame)), frame + 1);
            prop_assert_eq!(frames_by(due_at(frame).saturating_sub(Duration::from_nanos(1))), frame);
        }
    }
}
