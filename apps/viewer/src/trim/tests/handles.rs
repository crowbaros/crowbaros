// SPDX-License-Identifier: MIT
use super::*;
use crowbar_actions::ffmpeg::trim::Frame;
use proptest::prelude::*;
use range::Reading;
use std::path::PathBuf;

/// A video of frames that last as long as given, each fourth or so a key frame.
fn video(lasts: &[(u64, bool)]) -> Vec<Frame> {
    let (mut at, mut previous, mut enter) = (0, 0, 0);
    lasts
        .iter()
        .enumerate()
        .map(|(n, &(lasts, key))| {
            let start = at;
            at += lasts;
            let before = std::mem::replace(&mut previous, start);
            Frame {
                before,
                start,
                end: at,
                key: key || n == 0,
                enter: {
                    if key {
                        enter = start;
                    }
                    enter
                },
            }
        })
        .collect()
}

/// What Viewer reads of it: from the key frame before the reach to the end of the reach.
fn read(video: &[Frame], reading: Reading) -> Vec<Frame> {
    let from = reading.at.saturating_sub(reading.reach);
    let first = video
        .iter()
        .rposition(|frame| frame.key && frame.start <= from)
        .unwrap_or(0);
    let to = reading.at + reading.reach;
    video[first..]
        .iter()
        .copied()
        .take_while(|frame| frame.start <= to)
        .collect()
}

/// The frame shown at a time that may be rounded down.
fn shown(video: &[Frame], at: u64) -> usize {
    let now = video.partition_point(|frame| frame.start <= at) - 1;
    match video.get(now + 1) {
        Some(next) if next.start - at <= ((next.start - next.before) / 2).min(500) => now + 1,
        _ => now,
    }
}

fn settle(range: &mut Range, video: &[Frame]) {
    for _ in 0..20 {
        let Some(reading) = range.reading() else { break };
        assert!(range.take(reading, read(video, reading)), "{reading:?}");
    }
    assert!(range.is_settled() && range.is_known());
}

fn opened(video: &[Frame]) -> Range {
    let mut range = Range::new(video.last().unwrap().end);
    settle(&mut range, video);
    range
}

fn timings() -> impl Strategy<Value = Vec<(u64, bool)>> {
    let lasts = prop_oneof![2 => 100..=900_u64, 8 => 4_000..=60_000_u64, 1 => 1_000_000..9_000_000_u64];
    proptest::collection::vec((lasts, proptest::bool::weighted(0.1)), 2..400)
}

#[derive(Clone, Copy, Debug)]
enum Hand {
    To(f64),
    Steps(i64),
}

proptest! {
    #[test]
    fn a_handle_stands_on_the_frame_it_was_sent_to_and_never_past_the_other(
        timings in timings(),
        moves in proptest::collection::vec(
            (any::<bool>(), prop_oneof![(0_f64..=1.).prop_map(Hand::To), (-40..40_i64).prop_map(Hand::Steps)], any::<bool>()),
            1..12,
        ),
    ) {
        let video = video(&timings);
        let length = video.last().unwrap().end;
        let mut range = opened(&video);
        prop_assert_eq!((range.frame(Edge::Start), range.frame(Edge::End)), (video[0], *video.last().unwrap()));
        prop_assert!(!range.cuts());
        let (mut start, mut end) = (0, video.len() - 1);
        for (is_start, hand, at_once) in moves {
            let edge = if is_start { Edge::Start } else { Edge::End };
            let place = if is_start { &mut start } else { &mut end };
            let to = match hand {
                Hand::To(share) => {
                    let at = (length as f64 * share) as u64;
                    *place = shown(&video, at);
                    Move::To(at)
                }
                Hand::Steps(by) => {
                    *place = place.saturating_add_signed(by as isize).min(video.len() - 1);
                    Move::Steps(by)
                }
            };
            if is_start { start = start.min(end) } else { end = end.max(start) }
            let done = range.go(edge, to);
            prop_assert!(done || range.reading().is_some());
            if at_once || !done {
                settle(&mut range, &video);
            }
            prop_assert_eq!((range.frame(Edge::Start), range.frame(Edge::End)), (video[start], video[end]));
            prop_assert_eq!(range.cuts(), start > 0 || end < video.len() - 1);
            prop_assert!(range.place(Edge::Start) < range.place(Edge::End));
        }
    }

    /// A handle's place, given back to it, is the frame it stands on.
    #[test]
    fn taking_hold_of_a_handle_moves_nothing(
        lasts in prop_oneof![Just(41_667_u64), Just(33_367), Just(16_667), Just(8_333), Just(4_167), 100..60_000_u64],
        start in 0..300_usize, end in 0..300_usize, times in 1..5_usize,
    ) {
        let video = video(&vec![(lasts, false); 300]);
        let mut range = opened(&video);
        let (start, end) = (start.min(end), start.max(end));
        range.go(Edge::Start, Move::To(video[start].start));
        settle(&mut range, &video);
        range.go(Edge::End, Move::To(video[end].start));
        settle(&mut range, &video);
        for _ in 0..times {
            range.go(Edge::Start, Move::To(range.place(Edge::Start)));
            settle(&mut range, &video);
            range.go(Edge::End, Move::Until(range.place(Edge::End)));
            settle(&mut range, &video);
            prop_assert_eq!((range.frame(Edge::Start), range.frame(Edge::End)), (video[start], video[end]));
        }
    }

    /// Keys pressed faster than frames are read all count.
    #[test]
    fn steps_taken_while_frames_are_read_add_up(steps in proptest::collection::vec(-3..=3_i64, 1..20), share in 0.3..0.7_f64) {
        let video = video(&vec![(16_667, false); 1200]);
        let mut range = opened(&video);
        let at = (video.last().unwrap().end as f64 * share) as u64;
        prop_assert!(!range.go(Edge::Start, Move::To(at)));
        for step in &steps {
            range.go(Edge::Start, Move::Steps(*step));
        }
        settle(&mut range, &video);
        let expected = shown(&video, at).saturating_add_signed(steps.iter().sum::<i64>() as isize);
        prop_assert_eq!(range.frame(Edge::Start), video[expected]);
    }

    #[test]
    fn what_is_left_is_told_once_it_is_known_and_never_grows_with_the_work_done(
        spent in 3..10_000_u64, whole in 1_000_000..7_200_000_000_u64, share in 0.02..1_f64,
    ) {
        let written = (whole as f64 * share) as u64;
        let left = view::remaining(Duration::from_secs(spent), written, whole).unwrap();
        let more = view::remaining(Duration::from_secs(spent), whole.min(written + whole / 100), whole).unwrap();
        prop_assert!(more <= left);
        prop_assert!((left.as_secs_f64() - spent as f64 * (1. - share) / share).abs() < 1. + left.as_secs_f64() / 100.);
        prop_assert_eq!(view::remaining(Duration::from_secs(1), written, whole), None);
        prop_assert_eq!(view::remaining(Duration::from_secs(spent), 0, whole), None);
    }
}

#[test]
fn times_and_what_is_left_read_plainly() {
    for (micros, text) in [
        (0, "0:00.000"),
        (2_416_667, "0:02.417"),
        (59_999_600, "1:00.000"),
        (3_723_004_000, "1:02:03.004"),
    ] {
        assert_eq!(view::precise(micros), text);
    }
    for (seconds, text) in [
        (4, "a few seconds left"),
        (31, "about 40 seconds left"),
        (50, "about 50 seconds left"),
        (51, "about a minute left"),
        (58, "about a minute left"),
        (61, "about 2 minutes left"),
        (5399, "about 90 minutes left"),
        (9000, "about 2.5 hours left"),
    ] {
        assert_eq!(view::left(Duration::from_secs(seconds)), text);
    }
}

/// Frames that were read from a key frame on say nothing of the one before it.
#[test]
fn a_handle_never_stands_on_a_frame_whose_neighbour_was_not_read() {
    let mut frames = video(&vec![(16_667, false); 1200]);
    for at in [0, 450, 600, 750] {
        frames[at].key = true;
    }
    let mut enter = 0;
    for frame in &mut frames {
        if frame.key {
            enter = frame.start;
        }
        frame.enter = enter;
    }
    let mut range = opened(&frames);
    let late = |reading: Reading| {
        let mut found = read(&frames, reading);
        if reading.reach == range::REACH && reading.at > range::REACH {
            found.retain(|frame| frame.start >= frames[600].start);
        }
        if let Some(first) = found.first_mut() {
            first.before = 0;
        }
        found
    };
    range.go(Edge::Start, Move::To(frames[600].start));
    while let Some(reading) = range.reading() {
        assert!(range.take(reading, late(reading)));
    }
    assert_eq!(range.frame(Edge::Start), frames[600]);
}

#[test]
fn a_video_whose_frames_cannot_be_found_is_given_up_after_wider_looks() {
    let mut range = Range::new(10_000_000);
    let mut looks = 0;
    while let Some(reading) = range.reading() {
        looks += 1;
        if !range.take(reading, Vec::new()) {
            break;
        }
    }
    assert!((2..10).contains(&looks) && !range.is_known());
}

/// The footer beside its buttons holds two lines of about 50 letters in a 1000 px window.
#[test]
fn what_became_of_a_save_fits_the_footer() {
    let path = PathBuf::from("/home/alex/Videos/Recordings/recording-20261222-141215-trimmed.mp4");
    for original in [
        Original::Kept,
        Original::Replaced,
        Original::NameTaken,
        Original::Gone,
        Original::KeptAlone,
        Original::InTrashAlone,
        Original::NotMoved("A reason of any length. ".repeat(20)),
    ] {
        let saved = Saved {
            path: path.clone(),
            original,
            way: save::Way::Encoded,
        };
        let words = said(&saved);
        assert!(words.chars().count() <= 110, "{words}");
    }
}
