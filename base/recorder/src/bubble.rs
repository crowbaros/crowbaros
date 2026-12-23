// SPDX-License-Identifier: MIT
//! The camera's round picture in a frame of the video: where it goes, and
//! drawing it into a frame in memory.

use crate::picture::{Place, Size, chroma_of, luma_of};
use crowbar_protocol::recorder::Bubble;
use std::sync::Arc;

/// A camera's frame is a square with this many pixels each way.
pub(crate) const SIDE: u32 = 720;
const BYTES_PER_PIXEL: usize = 4;
pub(crate) const FACE_BYTES: usize = SIDE as usize * SIDE as usize * BYTES_PER_PIXEL;
/// The least a bubble measures in the video.
const LEAST: u32 = 2;
/// What the weights of one pixel come to.
const WHOLE: u32 = 1 << 12;

/// One frame of the camera: rows of blue, green, red and one byte unused.
pub(crate) struct Face {
    /// Counts the frames, so that one is not drawn twice.
    pub serial: u64,
    pub pixels: Vec<u8>,
}

/// The bubble to be in the frames from here on.
#[derive(Clone)]
pub(crate) struct Worn {
    pub face: Arc<Face>,
    pub bubble: Bubble,
}

impl Worn {
    /// Whether one is drawn otherwise than the other.
    pub(crate) fn differs(one: Option<&Self>, other: Option<&Self>) -> bool {
        let looks = |worn: &Self| (worn.face.serial, worn.bubble);
        one.map(looks) != other.map(looks)
    }
}

/// The square around a bubble, in pixels of the video. Each number is even, as
/// the video's color is kept for pairs of pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Disc {
    pub x: u32,
    pub y: u32,
    pub side: u32,
}

/// Where a bubble goes in the video, whose picture of the recorded area is at
/// `place`. All of it is inside the picture.
pub(crate) fn disc(bubble: Bubble, place: Place) -> Disc {
    let [across, down] = bubble.of.map(|length| f64::from(length.max(1)));
    let Size { width, height } = place.size;
    let scale = (f64::from(width) / across).min(f64::from(height) / down);
    let even = |length: f64, most: u32| (length / 2.0).round().clamp(0.0, f64::from(most / 2)) as u32 * 2;
    let side = even(f64::from(bubble.side) * scale, width.min(height)).max(LEAST);
    let along = |from: i32, of: f64, length: u32| {
        let middle = (f64::from(from) + f64::from(bubble.side) / 2.0) / of * f64::from(length);
        even(middle - f64::from(side) / 2.0, length - side)
    };
    Disc {
        x: place.x + along(bubble.x, across, width),
        y: place.y + along(bubble.y, down, height),
        side,
    }
}

/// The pixels of a line that make one of a shorter or longer line, and how
/// much each counts.
struct Taps {
    first: usize,
    weights: Vec<u32>,
}

fn taps(from: u32, to: u32) -> Vec<Taps> {
    let step = f64::from(from) / f64::from(to);
    let reach = step.max(1.0);
    let last = f64::from(from);
    (0..to)
        .map(|at| {
            let middle = (f64::from(at) + 0.5) * step;
            let (start, end) = if step >= 1.0 {
                (middle - reach / 2.0, middle + reach / 2.0)
            } else {
                (middle - 0.5, middle + 0.5)
            };
            let (start, end) = (start.max(0.0), end.min(last));
            let first = start.floor() as usize;
            let covered = |pixel: usize| {
                let covered = (pixel as f64).clamp(start, end) - start;
                (covered / (end - start) * f64::from(WHOLE)).round() as u32
            };
            let weights = (first..end.ceil() as usize)
                .map(|pixel| covered(pixel + 1) - covered(pixel))
                .collect();
            Taps { first, weights }
        })
        .collect()
}

/// A frame of the camera at `side` pixels each way, and mirrored if asked.
pub(crate) fn scaled(face: &[u8], side: u32, mirrored: bool) -> Vec<u8> {
    let taps = taps(SIDE, side.max(1));
    let width = side.max(1) as usize;
    let stride = SIDE as usize * BYTES_PER_PIXEL;
    let mut out = vec![0; width * width * BYTES_PER_PIXEL];
    let mut sums = vec![0_u32; stride];
    for (down, row) in taps.iter().zip(out.chunks_exact_mut(width * BYTES_PER_PIXEL)) {
        sums.fill(0);
        let lines = face.chunks_exact(stride).skip(down.first);
        for (line, weight) in lines.zip(&down.weights) {
            for (sum, value) in sums.iter_mut().zip(line) {
                *sum += u32::from(*value) * weight;
            }
        }
        let (columns, _) = sums.as_chunks::<BYTES_PER_PIXEL>();
        let (pixels, _) = row.as_chunks_mut::<BYTES_PER_PIXEL>();
        for (at, across) in taps.iter().enumerate() {
            let mut mixed = [0_u64; BYTES_PER_PIXEL];
            for (column, weight) in columns.iter().skip(across.first).zip(&across.weights) {
                for (mixed, sum) in mixed.iter_mut().zip(column) {
                    *mixed += u64::from(*sum) * u64::from(*weight);
                }
            }
            let at = if mirrored { width - 1 - at } else { at };
            let half = u64::from(WHOLE) * u64::from(WHOLE) / 2;
            pixels[at] = mixed.map(|mixed| ((mixed + half) / (u64::from(WHOLE) * u64::from(WHOLE))) as u8);
        }
    }
    out
}

/// How much of a pixel a disc of this side covers, of 255.
fn covered(side: u32, x: f32, y: f32) -> u8 {
    let radius = side as f32 / 2.0;
    let away = (x - radius).hypot(y - radius);
    ((radius - away + 0.5).clamp(0.0, 1.0) * 255.0).round() as u8
}

/// A camera's frame as the video has it, ready to be laid over a picture.
struct Patch {
    serial: u64,
    side: u32,
    luma: Vec<u8>,
    luma_cover: Vec<u8>,
    chroma: Vec<u8>,
    chroma_cover: Vec<u8>,
}

impl Patch {
    fn new(face: &Face, side: u32) -> Self {
        let pixels = scaled(&face.pixels, side, false);
        let (pixels, _) = pixels.as_chunks::<BYTES_PER_PIXEL>();
        let width = side as usize;
        let squares = |step: u32| (0..side / step).flat_map(move |y| (0..side / step).map(move |x| (x, y)));
        let chroma = squares(2).flat_map(|(x, y)| {
            let at = 2 * (y as usize * width + x as usize);
            chroma_of([at, at + 1, at + width, at + width + 1].map(|at| pixels[at]))
        });
        Self {
            serial: face.serial,
            side,
            luma: pixels.iter().map(|pixel| luma_of(*pixel)).collect(),
            luma_cover: squares(1)
                .map(|(x, y)| covered(side, x as f32 + 0.5, y as f32 + 0.5))
                .collect(),
            chroma: chroma.collect(),
            chroma_cover: squares(2)
                .flat_map(|(x, y)| [covered(side, 2.0 * x as f32 + 1.0, 2.0 * y as f32 + 1.0); 2])
                .collect(),
        }
    }
}

fn mixed(below: u8, above: u8, cover: u8) -> u8 {
    let cover = u32::from(cover);
    ((u32::from(below) * (255 - cover) + u32::from(above) * cover + 127) / 255) as u8
}

/// The bubble in a frame of NV12 in memory, and what of the picture it covers.
#[derive(Default)]
pub(crate) struct Overlay {
    patch: Option<Patch>,
    /// Where it is drawn now, and the frame's bytes from before.
    drawn: Option<(Disc, Vec<u8>)>,
}

/// The rows of a frame that a disc is in, luma and then chroma.
fn rows(frame: Size, disc: Disc) -> impl Iterator<Item = std::ops::Range<usize>> {
    let (width, side) = (frame.width as usize, disc.side as usize);
    let (x, y) = (disc.x as usize, disc.y as usize);
    let chroma = width * frame.height as usize;
    (y..y + side)
        .map(move |row| row * width + x)
        .chain((y / 2..y / 2 + side / 2).map(move |row| chroma + row * width + x))
        .map(move |from| from..from + side)
}

impl Overlay {
    /// Forget where it is drawn, as a new picture took the frame's place.
    pub(crate) fn covered(&mut self) {
        self.drawn = None;
    }

    /// Take the bubble out of the frame.
    pub(crate) fn lift(&mut self, frame: Size, out: &mut [u8]) {
        if let Some((disc, below)) = self.drawn.take() {
            for (row, kept) in rows(frame, disc).zip(below.chunks_exact(disc.side as usize)) {
                out[row].copy_from_slice(kept);
            }
        }
    }

    /// Draw the bubble at `disc`, in place of where it was.
    pub(crate) fn lay(&mut self, face: &Face, disc: Disc, frame: Size, out: &mut [u8]) {
        self.lift(frame, out);
        let stale = |patch: &Patch| (patch.serial, patch.side) != (face.serial, disc.side);
        if self.patch.as_ref().is_none_or(stale) {
            self.patch = Some(Patch::new(face, disc.side));
        }
        let Some(patch) = &self.patch else { return };
        let side = disc.side as usize;
        let mut below = Vec::with_capacity(side * side * 3 / 2);
        let planes = [(&patch.luma, &patch.luma_cover), (&patch.chroma, &patch.chroma_cover)];
        let lines = planes
            .into_iter()
            .flat_map(|(values, cover)| values.chunks_exact(side).zip(cover.chunks_exact(side)));
        for (row, (values, cover)) in rows(frame, disc).zip(lines) {
            let line = &mut out[row];
            below.extend_from_slice(line);
            for ((pixel, value), cover) in line.iter_mut().zip(values).zip(cover) {
                *pixel = mixed(*pixel, *value, *cover);
            }
        }
        self.drawn = Some((disc, below));
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use proptest::prelude::*;

    /// A face whose left half is one color and right half another.
    pub(crate) fn halves(serial: u64, left: [u8; 3], right: [u8; 3]) -> Arc<Face> {
        let mut pixels = vec![0; FACE_BYTES];
        for (at, pixel) in pixels.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let color = if at as u32 % SIDE < SIDE / 2 { left } else { right };
            pixel[..3].copy_from_slice(&color);
        }
        Arc::new(Face { serial, pixels })
    }

    fn sizes(most: u32) -> impl Strategy<Value = Size> {
        (2..=most, 2..=most).prop_map(|(width, height)| Size { width, height })
    }

    proptest! {
        #[test]
        fn a_bubble_is_inside_the_picture_whatever_the_shell_says(
            area in sizes(9000), video in sizes(4000), x in any::<i32>(), y in any::<i32>(), side in any::<i32>(),
            wide in any::<i32>(), high in any::<i32>(),
        ) {
            let place = area.placed_in(video.of_video());
            let found = disc(Bubble { x, y, side, of: [wide, high] }, place);
            prop_assert!([found.x, found.y, found.side].iter().all(|length| length % 2 == 0));
            prop_assert!(found.side >= 2);
            prop_assert!(found.x >= place.x && found.x + found.side <= place.x + place.size.width);
            prop_assert!(found.y >= place.y && found.y + found.side <= place.y + place.size.height);
        }

        #[test]
        fn a_bubble_is_in_the_video_where_it_is_in_what_is_recorded(
            [wide, high] in [200..4000_i32, 200..4000_i32], share in 0.05..0.9_f64, along in 0.0..1.0_f64, down in 0.0..1.0_f64,
            scale in 1.0..2.0_f64, video in sizes(4000),
        ) {
            let side = (f64::from(wide.min(high)) * share) as i32;
            let (x, y) = ((f64::from(wide - side) * along) as i32, (f64::from(high - side) * down) as i32);
            let pixels = |length: i32| (f64::from(length) * scale).round() as u32;
            let picture = Size { width: pixels(wide), height: pixels(high) };
            let place = picture.placed_in(video.of_video());
            let found = disc(Bubble { x, y, side, of: [wide, high] }, place);
            for (from, at, of, start, length) in [
                (x, found.x, wide, place.x, place.size.width),
                (y, found.y, high, place.y, place.size.height),
            ] {
                let middle = (f64::from(from) + f64::from(side) / 2.0) / f64::from(of) * f64::from(length);
                let seen = f64::from(at - start) + f64::from(found.side) / 2.0;
                prop_assert!((middle - seen).abs() <= 2.0, "{middle} and {seen}");
            }
            let shrunk = f64::from(place.size.width) / f64::from(wide);
            prop_assert!((f64::from(found.side) - f64::from(side) * shrunk).abs() <= 1.0 + f64::from(side) * 0.02 + 2.0);
        }

        #[test]
        fn a_line_is_made_of_all_of_another_and_no_brighter(from in 1..900_u32, to in 1..900_u32) {
            let taps = taps(from, to);
            for tap in &taps {
                prop_assert_eq!(tap.weights.iter().sum::<u32>(), WHOLE);
                prop_assert!(tap.first + tap.weights.len() <= from as usize);
            }
            prop_assert_eq!(taps[0].first, 0);
            prop_assert_eq!(taps.last().map(|tap| tap.first + tap.weights.len()), Some(from as usize));
        }
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(24))]

        #[test]
        fn a_bubble_that_moves_leaves_the_picture_as_it_was(
            frame in sizes(300).prop_map(Size::of_video), places in prop::collection::vec((0..300_u32, 0..300_u32, 1..200_u32), 1..6),
            seed in any::<u32>(),
        ) {
            let picture: Vec<u8> = (0..frame.frame_len() as u32).map(|at| (at.wrapping_mul(2_654_435_761) ^ seed) as u8).collect();
            let mut out = picture.clone();
            let mut overlay = Overlay::default();
            let mut last = None;
            for (serial, (x, y, side)) in (0..).zip(places) {
                let side = (side & !1).max(2).min(frame.width).min(frame.height);
                let spot = Disc { x: x.min(frame.width - side) & !1, y: y.min(frame.height - side) & !1, side };
                overlay.lay(&halves(serial, [255; 3], [255; 3]), spot, frame, &mut out);
                last = Some(spot);
            }
            let spot = last.unwrap();
            let inside: std::collections::HashSet<usize> = rows(frame, spot).flatten().collect();
            for (at, (now, before)) in out.iter().zip(&picture).enumerate() {
                prop_assert!(inside.contains(&at) || now == before);
            }
            let middle = (spot.y + spot.side / 2) * frame.width + spot.x + spot.side / 2;
            prop_assert!(spot.side < 4 || out[middle as usize] == 235);
            overlay.lift(frame, &mut out);
            prop_assert_eq!(out, picture);
        }
    }

    #[test]
    fn the_shells_frame_is_mirrored_and_the_videos_is_not() {
        let face = halves(1, [255, 0, 0], [0, 0, 255]);
        for side in [2, 100, 240, 720, 900] {
            for (mirrored, left, right) in [(false, 0, 2), (true, 2, 0)] {
                let out = scaled(&face.pixels, side, mirrored);
                let row = &out[(side * side / 2 * 4 - side * 2 * (side % 2)) as usize..][..side as usize * 4];
                assert_eq!(row[left], 255, "{side} {mirrored}");
                assert_eq!(row[row.len() - 4 + right], 255, "{side} {mirrored}");
            }
        }
    }

    #[test]
    fn a_bubble_is_round() {
        let frame = Size {
            width: 200,
            height: 100,
        };
        let mut out = vec![128; frame.frame_len()];
        let spot = Disc { x: 60, y: 10, side: 80 };
        Overlay::default().lay(&halves(1, [255; 3], [255; 3]), spot, frame, &mut out);
        let at = |x: u32, y: u32| out[(y * frame.width + x) as usize];
        for (x, y) in [(61, 11), (138, 11), (61, 88), (138, 88), (59, 50), (141, 50)] {
            assert_eq!(at(x, y), 128, "{x},{y}");
        }
        for (x, y) in [(100, 50), (100, 12), (100, 87), (62, 50), (137, 50)] {
            assert_eq!(at(x, y), 235, "{x},{y}");
        }
    }
}
