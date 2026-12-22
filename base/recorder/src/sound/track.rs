// SPDX-License-Identifier: MIT
//! One source's samples, read by the recording's clock instead of the source's
//! own.
//!
//! A sound card's clock and this machine's run apart, by tens of milliseconds
//! in half an hour. A track learns when each sample was heard from when the
//! samples arrive, and stretches them by less than can be heard to keep step.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

pub(crate) const RATE: u32 = 48_000;
const HERTZ: f64 = RATE as f64;

/// A left and a right sample.
pub(crate) type Frame = [f32; 2];

/// Arrivals this far from when they were due begin a new line.
const LOST_STEP: f64 = 0.1;
/// How fast the line follows arrivals, in hertz: quickly at first, then slowly,
/// so that one late arrival moves it by next to nothing.
const SETTLING: f64 = 1.0;
const SETTLED: f64 = 0.03;
/// The furthest a source's clock may be from ours.
const MOST_DRIFT: f64 = 0.01;
/// The share of a reading's distance from where it should be that is made up in
/// each block, and the most of a block that is stretched for it.
const CATCH_UP: f64 = 0.02;
const MOST_STRETCH: f64 = 0.004;
/// A reading further off than this, in frames, is moved at once.
const MOST_OFF: f64 = 0.04 * HERTZ;
/// The same in a source's first seconds, when its first arrivals may have
/// misled the line and a jump is heard less than a long glide.
const MOST_OFF_AT_FIRST: f64 = 0.004 * HERTZ;
const AT_FIRST: f64 = 2.0;
/// Samples kept behind the reading, which the next one is drawn through.
const BEHIND: u64 = 4;
/// Samples nobody read yet: more than the picture may be behind, since the
/// sound waits for it.
const MOST_KEPT: usize = 4 * RATE as usize;

/// When samples were heard, by their place in the source.
#[derive(Clone, Copy, Debug)]
struct Line {
    /// When the last sample arrived, in seconds from the track's beginning.
    end: f64,
    /// Seconds between two samples.
    period: f64,
    /// Seconds of samples the line has followed.
    age: f64,
}

pub(crate) struct Track {
    origin: Instant,
    frames: VecDeque<Frame>,
    /// The place of the first frame kept.
    first: u64,
    line: Option<Line>,
    /// The place the next frame is read from.
    at: Option<f64>,
}

impl Track {
    pub(crate) fn new() -> Self {
        Self {
            origin: Instant::now(),
            frames: VecDeque::new(),
            first: 0,
            line: None,
            at: None,
        }
    }

    /// Seconds from the track's beginning, which `at` may be before.
    fn seconds(&self, at: Instant) -> f64 {
        at.checked_duration_since(self.origin).map_or_else(
            || -self.origin.saturating_duration_since(at).as_secs_f64(),
            |since| since.as_secs_f64(),
        )
    }

    fn end(&self) -> u64 {
        self.first + self.frames.len() as u64
    }

    /// Take in frames whose last was heard at `at`.
    pub(crate) fn push(&mut self, frames: impl IntoIterator<Item = Frame>, at: Instant) {
        let before = self.frames.len();
        self.frames.extend(frames);
        let count = (self.frames.len() - before) as f64;
        if count == 0.0 {
            return;
        }
        let now = self.seconds(at);
        self.line = Some(match self.line {
            Some(Line { end, period, age }) if (now - end - count * period).abs() < LOST_STEP => {
                let due = end + count * period;
                let late = now - due;
                let bandwidth = (SETTLING / (1.0 + age)).max(SETTLED);
                let turn = std::f64::consts::TAU * bandwidth * count / HERTZ;
                let usual = 1.0 / HERTZ;
                Line {
                    end: due + std::f64::consts::SQRT_2 * turn * late,
                    period: (period + turn * turn * late / count)
                        .clamp(usual * (1.0 - MOST_DRIFT), usual * (1.0 + MOST_DRIFT)),
                    age: age + count / HERTZ,
                }
            }
            _ => Line {
                end: now,
                period: 1.0 / HERTZ,
                age: 0.0,
            },
        });
        let surplus = self.frames.len().saturating_sub(MOST_KEPT);
        self.drop_first(surplus);
    }

    /// Until when what was heard is known.
    pub(crate) fn reaches(&self) -> Option<Instant> {
        self.line
            .map(|line| self.origin + Duration::from_secs_f64(line.end.max(0.0)))
    }

    fn drop_first(&mut self, count: usize) {
        self.frames.drain(..count);
        self.first += count as u64;
    }

    /// Add to `out` what was heard in the time that ends at `upto`, and silence
    /// where nothing is known of it.
    pub(crate) fn mix_into(&mut self, out: &mut [Frame], upto: Instant) {
        let Some(line) = self.line else {
            return;
        };
        let count = out.len() as f64;
        let wanted = self.end() as f64 - (line.end - self.seconds(upto)) / line.period;
        let speed = 1.0 / (HERTZ * line.period);
        let most = if line.age < AT_FIRST {
            MOST_OFF_AT_FIRST
        } else {
            MOST_OFF
        };
        let from = self
            .at
            .filter(|at| count > 0.0 && (wanted - at - count * speed).abs() < most)
            .unwrap_or(wanted - count * speed);
        let off = wanted - from - count * speed;
        let stretch = (off * CATCH_UP).clamp(-MOST_STRETCH * count, MOST_STRETCH * count);
        let step = speed + if count > 0.0 { stretch / count } else { 0.0 };
        for (index, out) in out.iter_mut().enumerate() {
            let frame = self.at_place(from + step * index as f64);
            out[0] += frame[0];
            out[1] += frame[1];
        }
        let next = from + step * count;
        self.at = Some(next);
        let passed = (next.max(0.0) as u64).saturating_sub(self.first + BEHIND);
        self.drop_first(self.frames.len().min(usize::try_from(passed).unwrap_or(usize::MAX)));
    }

    fn kept(&self, place: i64) -> Frame {
        u64::try_from(place)
            .ok()
            .and_then(|place| place.checked_sub(self.first))
            .and_then(|index| self.frames.get(usize::try_from(index).ok()?))
            .copied()
            .unwrap_or_default()
    }

    /// The sound between two samples, on a cubic through the four around it.
    fn at_place(&self, place: f64) -> Frame {
        let whole = place.floor();
        let part = (place - whole) as f32;
        let whole = whole as i64;
        let around = [-1, 0, 1, 2].map(|step| self.kept(whole + step));
        std::array::from_fn(|side| {
            let [before, here, next, after] = around.map(|frame| frame[side]);
            let slope = (next - before) / 2.0;
            let next_slope = (after - here) / 2.0;
            let bend = 3.0 * (next - here) - 2.0 * slope - next_slope;
            let twist = 2.0 * (here - next) + slope + next_slope;
            ((twist * part + bend) * part + slope) * part + here
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    const BLOCK: usize = 480;
    const LAG: f64 = 0.06;

    /// Plays a source whose clock is `drift` off for `minutes`, in chunks that
    /// come up to `jitter` seconds late, and gives how far the sound read is
    /// from the moment it was heard, in seconds, at worst once settled. Each
    /// sample says when it was heard.
    fn furthest(drift: f64, chunk: usize, jitter: f64, minutes: f64, mut late: impl FnMut() -> f64) -> f64 {
        let origin = Instant::now();
        let mut track = Track { origin, ..Track::new() };
        let period = 1.0 / (HERTZ * (1.0 + drift));
        let (mut heard, mut arrival) = (0_u64, 0.0);
        let mut worst: f64 = 0.0;
        let mut now = 0.0;
        while now < minutes * 60.0 {
            now += BLOCK as f64 / HERTZ;
            while arrival <= now {
                if heard > 0 {
                    let from = heard - chunk as u64;
                    let frames = (from..heard).map(|index| [(index as f64 * period % 1.0) as f32, 0.0]);
                    track.push(frames, origin + Duration::from_secs_f64(arrival));
                }
                heard += chunk as u64;
                arrival = heard as f64 * period + jitter * late();
            }
            let mut out = [[0.0; 2]; BLOCK];
            let upto = now - LAG;
            if upto <= 0.0 {
                continue;
            }
            track.mix_into(&mut out, origin + Duration::from_secs_f64(upto));
            let said = f64::from(out[BLOCK / 2][0]);
            let true_time = (upto - (BLOCK / 2) as f64 / HERTZ).rem_euclid(1.0);
            if now > 30.0 && (0.1..0.9).contains(&true_time) {
                worst = worst.max((said - true_time).abs());
            }
        }
        worst
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(8))]

        #[test]
        fn a_source_whose_clock_runs_apart_stays_in_step(
            drift in -0.0005..0.0005_f64, chunk in prop::sample::select(vec![256_usize, 1024, 1536]),
            jitter in 0.0..0.008_f64, seed in any::<u64>(),
        ) {
            let mut state = seed | 1;
            let worst = furthest(drift, chunk, jitter, 1.5, || {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                (state % 1000) as f64 / 1000.0
            });
            prop_assert!(worst < 0.012, "{worst}");
        }
    }

    #[test]
    fn a_clock_that_runs_a_third_of_a_second_apart_ends_in_step() {
        let worst = furthest(0.0006, 1024, 0.0, 10.0, || 0.0);
        assert!(worst < 0.002, "{worst}");
    }

    #[test]
    fn a_track_adds_to_what_is_there_and_is_silent_where_nothing_was_heard() {
        let mut track = Track::new();
        let origin = track.origin;
        let mut out = [[0.25; 2]; 4];
        track.mix_into(&mut out, origin);
        assert_eq!(out, [[0.25; 2]; 4]);
        track.push(vec![[0.5, -0.5]; 4800], origin + Duration::from_millis(100));
        let mut out = [[0.25; 2]; BLOCK];
        track.mix_into(&mut out, origin + Duration::from_millis(50));
        assert_eq!(out, [[0.75, -0.25]; BLOCK]);
        let mut out = [[0.25; 2]; BLOCK];
        track.mix_into(&mut out, origin + Duration::from_secs(3));
        assert_eq!(out, [[0.25; 2]; BLOCK]);
    }

    #[test]
    fn samples_nobody_reads_are_let_go() {
        let mut track = Track::new();
        for second in 1..10 {
            track.push(
                vec![[0.0; 2]; RATE as usize],
                track.origin + Duration::from_secs(second),
            );
        }
        assert_eq!(track.frames.len(), MOST_KEPT);
    }

    #[test]
    fn a_track_that_begins_later_than_the_mix_is_silent_until_then_and_plays_once() {
        let mut track = Track::new();
        track.origin += Duration::from_millis(500);
        let origin = track.origin;
        let counted = (1..=1024).map(|index| [index as f32, 0.0]);
        track.push(counted, origin + Duration::from_millis(5));
        let mut heard = Vec::new();
        for block in 0..12_u64 {
            let mut out = [[0.0; 2]; BLOCK];
            let upto = origin.checked_sub(Duration::from_millis(100)).unwrap() + Duration::from_millis(10 * block);
            track.mix_into(&mut out, upto);
            heard.extend(out.map(|frame| frame[0]));
        }
        let most = heard.iter().copied().fold(0.0, f32::max);
        assert!(most <= 1024.5);
        let spoken: Vec<_> = heard.iter().copied().filter(|sample| *sample > 0.5).collect();
        assert!(spoken.is_sorted(), "a sample is heard again");
        assert!(spoken.len() <= 1030, "{}", spoken.len());
    }

    #[test]
    fn a_track_is_in_step_at_once_after_time_that_was_left_out() {
        let origin = Instant::now();
        let mut track = Track { origin, ..Track::new() };
        let period = 1.0 / HERTZ;
        let mut heard = 0_u64;
        for block in 0..600_u64 {
            let now = (block + 1) as f64 * BLOCK as f64 * period;
            while heard as f64 * period <= now {
                let frames = (heard..heard + 960).map(|index| [(index as f64 * period) as f32, 0.0]);
                heard += 960;
                track.push(frames, origin + Duration::from_secs_f64(heard as f64 * period));
            }
            let upto = now - LAG;
            if upto <= 0.1 {
                continue;
            }
            let left_out = (300..417).contains(&block);
            let mut out = vec![[0.0; 2]; if left_out { 0 } else { BLOCK }];
            track.mix_into(&mut out, origin + Duration::from_secs_f64(upto));
            if let Some(last) = out.last() {
                let off = f64::from(last[0]) - upto;
                assert!(off.abs() < 0.002, "{off} at {upto}");
            }
        }
    }
}
