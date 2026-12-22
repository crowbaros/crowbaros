// SPDX-License-Identifier: MIT
//! The recording's clock: which frame is due when, whatever arrives.

use std::time::Duration;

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
}

impl Tally {
    /// Frames to write for a recording to be `elapsed` long, once `picture`
    /// says whether a new one is shown from the first of them.
    pub(crate) fn advance(&mut self, elapsed: Duration, picture: bool) -> u64 {
        let due = frames_by(elapsed).saturating_sub(self.frames);
        if due > 0 {
            self.frames += due;
            self.shown += u64::from(picture);
        }
        due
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
        fn a_recording_has_sixty_frames_a_second_whatever_arrives(
            steps in vec((0..200_000_u64, any::<bool>()), 1..200),
        ) {
            let mut tally = Tally::default();
            let mut elapsed = Duration::ZERO;
            let mut written = 0;
            for (micros, picture) in steps {
                elapsed += Duration::from_micros(micros);
                tally.captured += u64::from(picture);
                written += tally.advance(elapsed, picture);
                prop_assert_eq!(written, tally.frames);
                prop_assert_eq!(written, frames_by(elapsed));
                let length = u128::from(written) * NANOS;
                let wanted = elapsed.as_nanos() * u128::from(RATE);
                prop_assert!(length >= wanted && length < wanted.max(1) + NANOS);
                prop_assert_eq!(tally.repeated() + tally.shown, tally.frames);
                prop_assert_eq!(tally.dropped() + tally.shown, tally.captured);
            }
        }

        #[test]
        fn a_frame_is_due_from_its_own_moment_and_no_sooner(frame in 1..100_000_000_u64) {
            prop_assert_eq!(frames_by(due_at(frame)), frame + 1);
            prop_assert_eq!(frames_by(due_at(frame).saturating_sub(Duration::from_nanos(1))), frame);
        }
    }
}
