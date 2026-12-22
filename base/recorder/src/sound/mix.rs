// SPDX-License-Identifier: MIT
//! Mixes the sources and writes as much sound as the recording is long.

use super::feed::{Feed, LEAD};
use super::{Frame, RATE, Sound};
use crate::clock::Timing;
use crate::pace::RATE as PICTURE_RATE;
use std::time::{Duration, Instant};

/// How far the sound is written behind the clock, for the sources to deliver
/// it, and how far it may be for one that is late. FFmpeg holds the picture
/// back meanwhile. Version 6 holds eight frames and then takes no more, so past
/// 130 ms pictures are lost, and that is better than a gap in the sound.
const LAG: Duration = Duration::from_millis(60);
const MOST_LAG: Duration = Duration::from_millis(250);
const BLOCK: Duration = Duration::from_millis(10);
const TICK: Duration = Duration::from_millis(5);
/// Samples FFmpeg's AAC encoder puts before the first. A file that is written
/// as it goes cannot say to skip them, so they take the place of sound.
pub(crate) const PRIMING: u32 = 1024;
/// The loudest a mix is passed on unchanged.
const KNEE: f32 = 0.8;

/// `sample`, bent so that it never reaches past full scale.
fn soft(sample: f32) -> f32 {
    let loud = sample.abs();
    if loud <= KNEE {
        return sample;
    }
    let room = 1.0 - KNEE;
    (KNEE + room * ((loud - KNEE) / room).tanh()).copysign(sample)
}

/// Until when to write the sound at `now`, for sources that have given it until
/// `reaches`.
fn heard_by(now: Instant, reaches: Option<Instant>) -> Option<Instant> {
    let usual = now.checked_sub(LAG)?;
    let latest = now.checked_sub(MOST_LAG)?;
    Some(reaches.map_or(usual, |reaches| reaches.min(usual).max(latest)))
}

/// How many samples a recording of this length has.
fn samples_by(length: Duration) -> u64 {
    u64::try_from(length.as_nanos() * u128::from(RATE) / 1_000_000_000).unwrap_or(u64::MAX)
}

/// The length of the frames left out of the picture, and so of the sound.
fn length_of(frames: u64) -> Duration {
    Duration::from_secs(frames) / PICTURE_RATE
}

/// Write the sound of a recording that `started`, by the time `timing` tells,
/// until it ends, and let go of the sources.
pub(crate) fn play(started: Instant, timing: impl Fn() -> Timing, sound: &Sound, feed: &Feed) {
    let Some(mut writer) = feed.take() else {
        return;
    };
    let mut written = LEAD as u64 + u64::from(PRIMING);
    let mut upto = started;
    let mut frames = Vec::new();
    loop {
        let Timing {
            clock,
            cut,
            end,
            failed,
        } = timing();
        let now = Instant::now();
        let heard = heard_by(now, sound.reaches(now)).unwrap_or(started);
        let to = end.map_or(heard, |end| heard.min(end));
        while upto < to {
            upto = (upto + BLOCK).min(to);
            let wanted = samples_by(clock.elapsed(upto).saturating_sub(length_of(cut)));
            let owed = usize::try_from(wanted.saturating_sub(written)).unwrap_or_default();
            frames.clear();
            frames.resize(owed, Frame::default());
            sound.mix_into(&mut frames, upto);
            for sample in frames.iter_mut().flatten() {
                *sample = soft(*sample);
            }
            written += owed as u64;
            if let Err(error) = writer.write(&frames) {
                eprintln!("The sound ends here: {error}");
                return;
            }
        }
        if failed || end.is_some_and(|end| upto >= end) {
            break;
        }
        std::thread::sleep(TICK);
    }
    sound.rest();
    let _ = writer.finish();
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn a_late_source_is_waited_for_and_not_for_long(behind in prop::option::of(0..2000_u64)) {
            let now = Instant::now() + Duration::from_secs(10);
            let reaches = behind.map(|millis| now.checked_sub(Duration::from_millis(millis)).unwrap());
            let lag = now - heard_by(now, reaches).unwrap();
            let wanted = Duration::from_millis(behind.unwrap_or_default()).clamp(LAG, MOST_LAG);
            prop_assert_eq!(lag, wanted);
        }

        #[test]
        fn a_mix_never_passes_full_scale_and_keeps_its_order(a in -8.0..8.0_f32, b in -8.0..8.0_f32) {
            prop_assert!(soft(a).abs() <= 1.0);
            prop_assert_eq!(soft(-a).to_bits(), (-soft(a)).to_bits());
            prop_assert!(a > b || soft(a) <= soft(b));
            if a.abs() <= KNEE {
                prop_assert_eq!(soft(a).to_bits(), a.to_bits());
            }
        }
    }
}
