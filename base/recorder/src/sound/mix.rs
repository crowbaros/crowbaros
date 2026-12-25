// SPDX-License-Identifier: MIT
//! Mixes the sources and writes as much sound as the recording is long.

use super::feed::{Feed, LEAD};
use super::{Frame, RATE, Sound};
use crate::clock::Timing;
use crate::pace::{RATE as PICTURE_RATE, due_at};
use std::time::{Duration, Instant};

/// How far the sound is written behind the clock, for the sources to deliver
/// it, and how far it may be for one that is late. FFmpeg holds the picture
/// back meanwhile. Version 6 holds eight frames and then takes no more, so past
/// 130 ms pictures are lost, and that is better than a gap in the sound.
const LAG: Duration = Duration::from_millis(60);
const MOST_LAG: Duration = Duration::from_millis(250);
/// How far the sound may be ahead of the picture. When an encoder falls behind,
/// the sound waits with it, so that frames left out take their own sound along.
/// [`SOUND_AHEAD`](crate::encode::SOUND_AHEAD) is as many frames.
const MOST_AHEAD: Duration = Duration::from_millis(100);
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
/// until it ends.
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
            frame,
            end,
            failed,
        } = timing();
        let now = Instant::now();
        let heard = heard_by(now, sound.reaches(now)).unwrap_or(started);
        let to = end.map_or(heard, |end| heard.min(end));
        while upto < to {
            let next = (upto + BLOCK).min(to);
            if clock.elapsed(next) > due_at(frame) + MOST_AHEAD {
                break;
            }
            upto = next;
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
        if let Err(error) = writer.pump() {
            eprintln!("The sound ends here: {error}");
            return;
        }
        std::thread::sleep(TICK);
    }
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

    /// Plays a source that counts the time, to a picture that is written up to
    /// where `picture` says, in frames written and cut after each step of 50 ms.
    /// Gives the moment heard in each sample of the file, in seconds.
    fn played(steps: &[(u64, u64)]) -> Vec<f32> {
        let origin = Instant::now();
        let feed = Feed::default();
        let plug = feed.plug().unwrap();
        let state = std::sync::Mutex::new((0_u64, 0_u64, None));
        let mut clock = crate::clock::Clock::default();
        clock.start(origin);
        let sound = Sound::counting(origin);
        let bytes = std::thread::scope(|scope| {
            let reads = scope.spawn(|| {
                let mut bytes = Vec::new();
                let mut file = std::fs::File::open(plug.name().trim_start_matches("file:")).unwrap();
                std::io::Read::read_to_end(&mut file, &mut bytes).unwrap();
                bytes
            });
            scope.spawn(|| {
                let timing = || {
                    let (frames, cut, end) = *state.lock().unwrap();
                    Timing {
                        clock: clock.clone(),
                        cut,
                        frame: frames + cut,
                        end,
                        failed: false,
                    }
                };
                play(origin, timing, &sound, &feed);
            });
            for (frames, cut) in steps {
                std::thread::sleep(Duration::from_millis(50));
                let mut now = state.lock().unwrap();
                (now.0, now.1) = (*frames, *cut);
            }
            let mut now = state.lock().unwrap();
            now.0 += 1000;
            now.2 = Some(Instant::now());
            drop(now);
            reads.join().unwrap()
        });
        bytes
            .as_chunks::<8>()
            .0
            .iter()
            .map(|&[a, b, c, d, ..]| f32::from_le_bytes([a, b, c, d]))
            .collect()
    }

    #[test]
    fn frames_left_out_of_the_picture_take_their_own_sound_along() {
        let keeps_up = (1..=20).map(|step| (3 * step, 0));
        let stuck = std::iter::repeat_n((60, 0), 24);
        let goes_on = (0..=16).map(|step| (66 + 4 * step, 60));
        let steps: Vec<_> = keeps_up.chain(stuck).chain(goes_on).collect();
        let heard = played(&steps);
        for (place, moment) in heard.iter().enumerate().skip(LEAD + PRIMING as usize).step_by(480) {
            let place = (place as f32 + PRIMING as f32) / RATE as f32;
            let moment = moment * 10.0;
            if place < 0.1 || (1.07..1.13).contains(&place) {
                continue;
            }
            let wanted = if place < 1.1 { place } else { place + 1.0 };
            assert!((moment - wanted).abs() < 0.03, "{moment} is heard at {place}");
        }
        let least = 2 * RATE as usize - PRIMING as usize - RATE as usize / 100;
        assert!(heard.len() >= least, "{}", heard.len());
    }

    #[test]
    fn sound_that_waits_for_room_goes_on_though_the_picture_stands_still() {
        let origin = Instant::now();
        let feed = Feed::default();
        let plug = feed.plug_of(4096).unwrap();
        let mut clock = crate::clock::Clock::default();
        clock.start(origin);
        let ends = std::sync::Mutex::new(None);
        let sound = Sound::default();
        std::thread::scope(|scope| {
            scope.spawn(|| {
                let timing = || Timing {
                    clock: clock.clone(),
                    cut: 0,
                    frame: 12,
                    end: *ends.lock().unwrap(),
                    failed: false,
                };
                play(origin, timing, &sound, &feed);
            });
            std::thread::sleep(Duration::from_millis(600));
            let mut file = std::fs::File::open(plug.name().trim_start_matches("file:")).unwrap();
            let due = samples_by(due_at(12) + MOST_AHEAD) as usize - LEAD - PRIMING as usize - RATE as usize / 50;
            let (told, came) = std::sync::mpsc::channel();
            let reads = scope.spawn(move || {
                let mut part = [0; 4096];
                while let Ok(count @ 1..) = std::io::Read::read(&mut file, &mut part) {
                    let _ = told.send(count);
                }
            });
            let mut bytes = 0;
            while bytes < due * size_of::<Frame>() {
                let more = came.recv_timeout(Duration::from_secs(5));
                if more.is_err() {
                    *ends.lock().unwrap() = Some(origin);
                }
                bytes += more.expect("the sound that waited never comes");
            }
            *ends.lock().unwrap() = Some(origin);
            reads.join().unwrap();
        });
    }
}
