// SPDX-License-Identifier: MIT
//! A picture's size in the video, and its colors as the encoder takes them.

use std::io;
use std::num::NonZeroUsize;

const BYTES_PER_PIXEL: usize = 4;
const MAX_THREADS: usize = 4;
const ROWS_PER_THREAD: usize = 128;
const BLACK_LUMA: u8 = 16;
const NO_CHROMA: u8 = 128;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Size {
    pub width: u32,
    pub height: u32,
}

/// The largest video. One taller than wide has it turned upright.
pub(crate) const LARGEST: Size = Size {
    width: 3840,
    height: 2160,
};

/// Where a picture goes in a frame of the video.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Place {
    pub x: u32,
    pub y: u32,
    pub size: Size,
}

fn even(length: u64) -> u32 {
    u32::try_from(length & !1).unwrap_or(u32::MAX - 1).max(2)
}

impl Size {
    /// The size of a video that starts with a picture of this size.
    pub(crate) fn of_video(self) -> Self {
        self.within(self.largest_video())
    }

    /// [`LARGEST`], turned upright for a picture that is taller than wide.
    fn largest_video(self) -> Self {
        if self.height > self.width {
            Self {
                width: LARGEST.height,
                height: LARGEST.width,
            }
        } else {
            LARGEST
        }
    }

    /// The largest even size of this shape that is inside `limit` and no
    /// larger than this one. An odd last row or column is left out, and never
    /// a reason to scale.
    fn within(self, limit: Self) -> Self {
        let [width, height] = [self.width, self.height].map(u64::from);
        let [most_width, most_height] = [limit.width, limit.height].map(u64::from);
        if width & !1 <= most_width && height & !1 <= most_height {
            Self {
                width: even(width),
                height: even(height),
            }
        } else if width * most_height >= height * most_width {
            Self {
                width: even(most_width),
                height: even(height * most_width / width),
            }
        } else {
            Self {
                width: even(width * most_height / height),
                height: even(most_height),
            }
        }
    }

    /// Where a picture of this size goes in `frame`: in the middle, scaled
    /// down when it is larger and never up.
    pub(crate) fn placed_in(self, frame: Self) -> Place {
        let size = self.within(frame);
        Place {
            x: (frame.width.saturating_sub(size.width) / 2) & !1,
            y: (frame.height.saturating_sub(size.height) / 2) & !1,
            size,
        }
    }

    fn luma_len(self) -> usize {
        self.width as usize * self.height as usize
    }

    /// The bytes of one NV12 frame of this size.
    pub(crate) fn frame_len(self) -> usize {
        self.luma_len() + self.luma_len() / 2
    }
}

/// Reads row `row` of a picture, four bytes a pixel in the order blue, green,
/// red and one unused.
pub(crate) type ReadRow<'a> = dyn Fn(u32, &mut [u8]) -> io::Result<()> + Sync + 'a;

/// Draws a picture of size `from` into `out`, an NV12 frame of size `frame`
/// in BT.709 with limited range, with black around it where it is smaller.
pub(crate) fn draw(read: &ReadRow<'_>, from: Size, frame: Size, out: &mut [u8]) -> io::Result<()> {
    if from.width == 0 || from.height == 0 || out.len() != frame.frame_len() {
        return Err(io::Error::other("The picture does not match its buffer."));
    }
    let place = from.placed_in(frame);
    let width = frame.width as usize;
    let pairs = frame.height as usize / 2;
    let threads = std::thread::available_parallelism()
        .map_or(1, NonZeroUsize::get)
        .min(MAX_THREADS)
        .min(pairs.div_ceil(ROWS_PER_THREAD / 2));
    let band = pairs.div_ceil(threads);
    let (luma, chroma) = out.split_at_mut(frame.luma_len());
    let bands = luma.chunks_mut(band * 2 * width).zip(chroma.chunks_mut(band * width));
    std::thread::scope(|scope| {
        let workers: Vec<_> = bands
            .enumerate()
            .map(|(index, (luma, chroma))| {
                scope.spawn(move || {
                    draw_band(
                        Rows::new(read, from, place.size),
                        place,
                        width,
                        index * band,
                        luma,
                        chroma,
                    )
                })
            })
            .collect();
        workers.into_iter().try_for_each(|worker| {
            worker
                .join()
                .unwrap_or_else(|_| Err(io::Error::other("Drawing a picture failed.")))
        })
    })
}

fn draw_band(
    mut rows: Rows<'_>,
    place: Place,
    width: usize,
    first_pair: usize,
    luma: &mut [u8],
    chroma: &mut [u8],
) -> io::Result<()> {
    let left = place.x as usize;
    let right = left + place.size.width as usize;
    let inside = place.y as usize / 2..(place.y + place.size.height) as usize / 2;
    let mut upper = vec![0; place.size.width as usize * BYTES_PER_PIXEL];
    let mut lower = upper.clone();
    let pairs = luma.chunks_exact_mut(width * 2).zip(chroma.chunks_exact_mut(width));
    for (pair, (luma, chroma)) in (first_pair..).zip(pairs) {
        if !inside.contains(&pair) {
            luma.fill(BLACK_LUMA);
            chroma.fill(NO_CHROMA);
            continue;
        }
        let row = u32::try_from((pair - inside.start) * 2).unwrap_or(u32::MAX);
        rows.read(row, &mut upper)?;
        rows.read(row + 1, &mut lower)?;
        let (top, bottom) = luma.split_at_mut(width);
        for (line, pixels) in [(top, &upper), (bottom, &lower)] {
            line[..left].fill(BLACK_LUMA);
            line[right..].fill(BLACK_LUMA);
            to_luma(pixels, &mut line[left..right]);
        }
        chroma[..left].fill(NO_CHROMA);
        chroma[right..].fill(NO_CHROMA);
        to_chroma(&upper, &lower, &mut chroma[left..right]);
    }
    Ok(())
}

fn to_luma(pixels: &[u8], out: &mut [u8]) {
    for (pixel, luma) in pixels.as_chunks::<BYTES_PER_PIXEL>().0.iter().zip(out) {
        *luma = luma_of(*pixel);
    }
}

/// How light a pixel is in the video.
pub(crate) fn luma_of(pixel: [u8; BYTES_PER_PIXEL]) -> u8 {
    let [blue, green, red] = [pixel[0], pixel[1], pixel[2]].map(u16::from);
    ((16 * blue + 157 * green + 47 * red + 128) >> 8) as u8 + BLACK_LUMA
}

/// The color of a square of four pixels in the video.
pub(crate) fn chroma_of(pixels: [[u8; BYTES_PER_PIXEL]; 4]) -> [u8; 2] {
    let sum = |channel: usize| pixels.iter().map(|pixel| i32::from(pixel[channel])).sum::<i32>();
    let (blue, green, red) = (sum(0), sum(1), sum(2));
    [
        (((112 * blue - 86 * green - 26 * red + 512) >> 10) + 128) as u8,
        (((112 * red - 102 * green - 10 * blue + 512) >> 10) + 128) as u8,
    ]
}

fn to_chroma(upper: &[u8], lower: &[u8], out: &mut [u8]) {
    let [upper, lower] = [upper, lower].map(|row| row.as_chunks::<{ BYTES_PER_PIXEL * 2 }>().0);
    for ((upper, lower), chroma) in upper.iter().zip(lower).zip(out.as_chunks_mut::<2>().0) {
        let [above, below] = [upper, lower].map(|pair| pair.as_chunks().0);
        *chroma = chroma_of([above[0], above[1], below[0], below[1]]);
    }
}

/// The rows of a picture at the size it is drawn.
struct Rows<'a> {
    read: &'a ReadRow<'a>,
    from: Size,
    to: Size,
    /// The two rows read last, each with its number.
    kept: [(Option<u32>, Vec<u8>); 2],
}

impl<'a> Rows<'a> {
    fn new(read: &'a ReadRow<'a>, from: Size, to: Size) -> Self {
        let row = || (None, vec![0; from.width as usize * BYTES_PER_PIXEL]);
        Self {
            read,
            from,
            to,
            kept: [row(), row()],
        }
    }

    /// Whether the picture is drawn pixel for pixel, less an odd last row or
    /// column.
    fn exact(&self) -> bool {
        self.from.width & !1 == self.to.width && self.from.height & !1 == self.to.height
    }

    fn keep(&mut self, row: u32) -> io::Result<()> {
        let slot = &mut self.kept[(row % 2) as usize];
        if slot.0 != Some(row) {
            slot.0 = None;
            (self.read)(row, &mut slot.1)?;
            slot.0 = Some(row);
        }
        Ok(())
    }

    fn read(&mut self, row: u32, out: &mut [u8]) -> io::Result<()> {
        if self.exact() {
            self.keep(row)?;
            out.copy_from_slice(&self.kept[(row % 2) as usize].1[..out.len()]);
            return Ok(());
        }
        let (above, below, down) = between(row, self.from.height, self.to.height);
        self.keep(above)?;
        self.keep(below)?;
        let [above, below] = [above, below].map(|row| self.kept[(row % 2) as usize].1.as_slice());
        for (column, pixel) in (0..).zip(out.as_chunks_mut::<BYTES_PER_PIXEL>().0) {
            let (left, right, across) = between(column, self.from.width, self.to.width);
            let [left, right] = [left, right].map(|column| column as usize * BYTES_PER_PIXEL);
            for (channel, value) in pixel.iter_mut().enumerate() {
                let mix = |row: &[u8]| {
                    u32::from(row[left + channel]) * (256 - across) + u32::from(row[right + channel]) * across
                };
                *value = ((mix(above) * (256 - down) + mix(below) * down + (1 << 15)) >> 16) as u8;
            }
        }
        Ok(())
    }
}

/// The two neighbors in a line of `from` pixels that pixel `at` of `to` lies
/// between, and how far it is from the first to the second, of 256.
fn between(at: u32, from: u32, to: u32) -> (u32, u32, u32) {
    let last = from - 1;
    let middle = (2 * u64::from(at) + 1) * u64::from(from) * 128 / u64::from(to);
    let position = middle.saturating_sub(128);
    let first = u32::try_from(position >> 8).unwrap_or(last).min(last);
    (first, (first + 1).min(last), (position & 255) as u32)
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn sizes(most: u32) -> impl Strategy<Value = Size> {
        (1..=most, 1..=most).prop_map(|(width, height)| Size { width, height })
    }

    fn videos(most: u32) -> impl Strategy<Value = Size> {
        sizes(most).prop_map(Size::of_video)
    }

    fn solid(color: [u8; 3]) -> impl Fn(u32, &mut [u8]) -> io::Result<()> + Sync {
        move |_, row| {
            for pixel in row.as_chunks_mut::<4>().0 {
                pixel[..3].copy_from_slice(&color);
            }
            Ok(())
        }
    }

    fn bt709([blue, green, red]: [u8; 3]) -> [f64; 3] {
        let [b, g, r] = [blue, green, red].map(|value| f64::from(value) / 255.0);
        let y = 0.2126 * r + 0.7152 * g + 0.0722 * b;
        [
            16.0 + 219.0 * y,
            128.0 + 224.0 * (b - y) / 1.8556,
            128.0 + 224.0 * (r - y) / 1.5748,
        ]
    }

    proptest! {
        #[test]
        fn a_video_is_even_capped_keeps_the_pictures_shape_and_turns_with_it(from in sizes(20_000)) {
            let video = from.of_video();
            let turned = |size: Size| Size { width: size.height, height: size.width };
            prop_assert_eq!(turned(from).of_video(), turned(video));
            let (long, short) = (video.width.max(video.height), video.width.min(video.height));
            prop_assert!(video.width % 2 == 0 && video.height % 2 == 0);
            prop_assert!((2..=LARGEST.width).contains(&long) && (2..=LARGEST.height).contains(&short));
            let (from_long, from_short) = (from.width.max(from.height), from.width.min(from.height));
            if from_long <= LARGEST.width && from_short <= LARGEST.height {
                prop_assert!(video.width.abs_diff(from.width) <= 1 && video.height.abs_diff(from.height) <= 1);
            } else {
                prop_assert!(long == LARGEST.width || short == LARGEST.height);
            }
        }

        #[test]
        fn a_picture_is_inside_the_frame_in_the_middle_and_keeps_its_shape(
            from in sizes(9000), frame in videos(9000),
        ) {
            let Place { x, y, size } = from.placed_in(frame);
            prop_assert!([x, y, size.width, size.height].iter().all(|length| length % 2 == 0));
            prop_assert!(x + size.width <= frame.width && y + size.height <= frame.height);
            prop_assert!((frame.width - size.width - x).abs_diff(x) <= 2);
            prop_assert!((frame.height - size.height - y).abs_diff(y) <= 2);
            if size.width > 2 && size.height > 2 {
                let across = u64::from(size.width) * u64::from(from.height);
                let down = u64::from(size.height) * u64::from(from.width);
                prop_assert!(across.abs_diff(down) <= 3 * u64::from(from.width.max(from.height)));
            }
        }
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(64))]

        #[test]
        fn a_solid_picture_is_its_color_inside_and_black_around(
            from in sizes(700), frame in videos(500), color in any::<[u8; 3]>(),
        ) {
            let mut out = vec![1; frame.frame_len()];
            draw(&solid(color), from, frame, &mut out).unwrap();
            let place = from.placed_in(frame);
            let expected = bt709(color);
            let near = |value: u8, wanted: f64| (f64::from(value) - wanted).abs() <= 2.0;
            let (luma, chroma) = out.split_at(frame.luma_len());
            for (at, value) in luma.iter().enumerate() {
                let (x, y) = (at as u32 % frame.width, at as u32 / frame.width);
                let inside = (place.x..place.x + place.size.width).contains(&x)
                    && (place.y..place.y + place.size.height).contains(&y);
                let luma_fits = if inside { near(*value, expected[0]) } else { *value == BLACK_LUMA };
                prop_assert!(luma_fits, "{value} at {x}, {y}");
                let pair = &chroma[(y / 2 * frame.width + x / 2 * 2) as usize..][..2];
                let chroma_fits = if inside {
                    near(pair[0], expected[1]) && near(pair[1], expected[2])
                } else {
                    pair == [NO_CHROMA; 2]
                };
                prop_assert!(chroma_fits, "{pair:?} at {x}, {y}");
            }
        }

        #[test]
        fn a_picture_of_the_frames_size_is_drawn_pixel_for_pixel(
            frame in videos(300), odd in any::<[bool; 2]>(), seed in any::<u32>(),
        ) {
            let from = Size {
                width: frame.width + u32::from(odd[0]),
                height: frame.height + u32::from(odd[1]),
            };
            let gray = |x: u32, y: u32| (x.wrapping_mul(31) ^ y.wrapping_mul(17)).wrapping_add(seed) as u8;
            let read = |y: u32, row: &mut [u8]| {
                for (x, pixel) in (0..).zip(row.as_chunks_mut::<4>().0) {
                    pixel.fill(gray(x, y));
                }
                Ok(())
            };
            let mut out = vec![0; frame.frame_len()];
            draw(&read, from, frame, &mut out).unwrap();
            for (at, value) in out[..frame.luma_len()].iter().enumerate() {
                let (x, y) = (at as u32 % frame.width, at as u32 / frame.width);
                prop_assert!((f64::from(*value) - bt709([gray(x, y); 3])[0]).abs() <= 1.0);
            }
        }
    }
}
