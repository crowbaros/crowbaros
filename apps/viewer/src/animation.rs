// SPDX-License-Identifier: MIT

use image::{AnimationDecoder, ImageDecoder};
use std::io::Cursor;
use std::time::Duration;

pub(crate) const MAX_ANIMATION_PIXELS: u64 = 40_000_000;
pub(crate) const MAX_FRAMES: usize = 2_000;
const FASTEST: Duration = Duration::from_millis(20);
const ZERO_DELAY: Duration = Duration::from_millis(100);

#[derive(Debug)]
pub(crate) struct Frame {
    pub(crate) rgba: Vec<u8>,
    pub(crate) delay: Duration,
}

#[derive(Debug)]
pub(crate) struct Animation {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) frames: Vec<Frame>,
    pub(crate) repeats: Option<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Gif,
    WebP,
}

pub(crate) fn decode(bytes: &[u8], kind: Kind, limits: image::Limits) -> Result<Option<Animation>, String> {
    match kind {
        Kind::Gif => {
            let Some(repeat) = gif_repetition(bytes).map_err(decode_error)? else {
                return Ok(None);
            };
            let repeats = match repeat {
                gif::Repeat::Finite(n) => Some(u32::from(n)),
                gif::Repeat::Infinite => None,
            };
            let mut decoder = image::codecs::gif::GifDecoder::new(Cursor::new(bytes)).map_err(decode_error)?;
            decoder.set_limits(limits).map_err(decode_error)?;
            let (width, height) = decoder.dimensions();
            collect(width, height, repeats, decoder.into_frames())
        }
        Kind::WebP => {
            let mut decoder = image::codecs::webp::WebPDecoder::new(Cursor::new(bytes)).map_err(decode_error)?;
            if !decoder.has_animation() {
                return Ok(None);
            }
            decoder.set_limits(limits).map_err(decode_error)?;
            let (width, height) = decoder.dimensions();
            let repeats = match decoder.loop_count() {
                image::metadata::LoopCount::Finite(plays) => Some(plays.get() - 1),
                image::metadata::LoopCount::Infinite => None,
            };
            collect(width, height, repeats, decoder.into_frames())
        }
    }
}

fn gif_repetition(bytes: &[u8]) -> Result<Option<gif::Repeat>, gif::DecodingError> {
    let mut options = gif::DecodeOptions::new();
    options.skip_frame_decoding(true);
    let mut reader = options.read_info(bytes)?;
    if reader.next_frame_info()?.is_none() || reader.next_frame_info()?.is_none() {
        return Ok(None);
    }
    Ok(Some(reader.repeat()))
}

fn decode_error(error: impl std::fmt::Display) -> String {
    format!("Cannot decode this animation: {error}")
}

fn collect(
    width: u32,
    height: u32,
    repeats: Option<u32>,
    frames: image::Frames<'_>,
) -> Result<Option<Animation>, String> {
    let budget = frame_budget(width, height)?;
    let mut out = Vec::new();
    for frame in frames {
        if out.len() == budget {
            return Err(format!(
                "This animation has more frames than Viewer plays at {width} × {height} (at most {budget})."
            ));
        }
        let frame = frame.map_err(decode_error)?;
        let delay = frame_delay(frame.delay().numer_denom_ms());
        let buffer = frame.into_buffer();
        if buffer.dimensions() != (width, height) {
            return Err("An animation frame does not match the canvas size.".into());
        }
        out.push(Frame {
            rgba: buffer.into_raw(),
            delay,
        });
    }
    match out.len() {
        0 => Err("This animation has no frames.".into()),
        1 => Ok(None),
        _ => Ok(Some(Animation {
            width,
            height,
            frames: out,
            repeats,
        })),
    }
}

pub(crate) fn motion_allowed(saved: Option<crowbar_theme::preferences::AppearancePreferences>) -> bool {
    !saved.unwrap_or_default().skip_transitions()
}

pub(crate) fn saved_motion() -> bool {
    motion_allowed(
        crowbar_theme::ThemeStore::for_user()
            .ok()
            .and_then(|store| store.saved_appearance().ok().flatten())
            .map(|saved| saved.preferences()),
    )
}

pub(crate) fn frame_budget(width: u32, height: u32) -> Result<usize, String> {
    let pixels = u64::from(width) * u64::from(height);
    if pixels == 0 {
        return Err("This animation has no pixels.".into());
    }
    let budget = usize::try_from(MAX_ANIMATION_PIXELS / pixels)
        .unwrap_or(usize::MAX)
        .min(MAX_FRAMES);
    if budget < 2 {
        return Err("This animation is too large to play. Its frames exceed the 40 megapixel budget.".into());
    }
    Ok(budget)
}

pub(crate) fn frame_delay((numerator, denominator): (u32, u32)) -> Duration {
    if denominator == 0 {
        return ZERO_DELAY;
    }
    let delay = Duration::from_secs_f64(f64::from(numerator) / f64::from(denominator) / 1000.0);
    if delay < FASTEST {
        ZERO_DELAY
    } else {
        delay.min(Duration::from_secs(60))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Playback {
    frame: usize,
    displayed: usize,
    frame_revision: u64,
    count: usize,
    repeats: Option<u32>,
    completed_repeats: u32,
    playing: bool,
    serial: u64,
}

impl Playback {
    pub(crate) fn new(count: usize, motion: bool, repeats: Option<u32>) -> Self {
        Self {
            frame: 0,
            displayed: 0,
            frame_revision: 0,
            count: count.max(1),
            repeats,
            completed_repeats: 0,
            playing: count > 1 && motion,
            serial: 0,
        }
    }

    pub(crate) fn frame(self) -> usize {
        self.frame
    }

    pub(crate) fn displayed(self) -> usize {
        self.displayed
    }

    pub(crate) fn frame_revision(self) -> u64 {
        self.frame_revision
    }

    pub(crate) fn count(self) -> usize {
        self.count
    }

    pub(crate) fn playing(self) -> bool {
        self.playing
    }

    pub(crate) fn serial(self) -> u64 {
        self.serial
    }

    pub(crate) fn presented(&mut self) {
        self.displayed = self.frame;
    }

    pub(crate) fn freeze(&mut self) {
        self.playing = false;
        self.request(self.displayed);
    }

    pub(crate) fn toggle(&mut self) {
        self.playing = !self.playing && self.count > 1;
        if self.playing && self.at_end() {
            self.completed_repeats = 0;
            self.request(0);
        } else {
            self.bump();
        }
    }

    pub(crate) fn step(&mut self, forward: bool) {
        self.playing = false;
        self.completed_repeats = 0;
        self.request(if forward {
            (self.frame + 1) % self.count
        } else {
            (self.frame + self.count - 1) % self.count
        });
    }

    pub(crate) fn tick(&mut self, serial: u64) -> bool {
        if serial != self.serial || !self.playing {
            return false;
        }
        if self.at_end() {
            self.playing = false;
            self.bump();
            return false;
        }
        if self.frame + 1 == self.count && self.repeats.is_some() {
            self.completed_repeats += 1;
        }
        self.request((self.frame + 1) % self.count);
        true
    }

    fn at_end(self) -> bool {
        self.frame + 1 == self.count && self.repeats == Some(self.completed_repeats)
    }

    fn request(&mut self, frame: usize) {
        self.frame = frame;
        self.bump();
        self.frame_revision = self.serial;
    }

    fn bump(&mut self) {
        self.serial = self.serial.wrapping_add(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::codecs::gif::{GifEncoder, Repeat};
    use proptest::prelude::*;

    fn gif(frames: &[([u8; 4], u32)], width: u32, height: u32) -> Vec<u8> {
        let mut bytes = Vec::new();
        {
            let mut encoder = GifEncoder::new(&mut bytes);
            encoder.set_repeat(Repeat::Infinite).unwrap();
            for (color, delay) in frames {
                let buffer = image::RgbaImage::from_pixel(width, height, image::Rgba(*color));
                let delay = image::Delay::from_numer_denom_ms(*delay, 1);
                encoder
                    .encode_frame(image::Frame::from_parts(buffer, 0, 0, delay))
                    .unwrap();
            }
        }
        bytes
    }

    fn limits() -> image::Limits {
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(16_384);
        limits.max_image_height = Some(16_384);
        limits.max_alloc = Some(160 << 20);
        limits
    }

    #[test]
    fn a_gif_decodes_every_frame_with_its_delay() {
        let bytes = gif(
            &[([255, 0, 0, 255], 80), ([0, 0, 255, 255], 0), ([0, 255, 0, 255], 500)],
            4,
            3,
        );
        let animation = decode(&bytes, Kind::Gif, limits()).unwrap().unwrap();
        assert_eq!((animation.width, animation.height), (4, 3));
        assert_eq!(animation.frames.len(), 3);
        assert_eq!(&animation.frames[0].rgba[..4], &[255, 0, 0, 255]);
        assert_eq!(&animation.frames[1].rgba[..4], &[0, 0, 255, 255]);
        let delays = animation.frames.iter().map(|f| f.delay).collect::<Vec<_>>();
        assert_eq!(
            delays,
            [Duration::from_millis(80), ZERO_DELAY, Duration::from_millis(500)]
        );
        assert!(animation.frames.iter().all(|f| f.rgba.len() == 4 * 3 * 4));
    }

    #[test]
    fn a_single_frame_gif_and_a_still_webp_open_as_pictures() {
        assert!(
            decode(&gif(&[([1, 2, 3, 255], 10)], 2, 2), Kind::Gif, limits())
                .unwrap()
                .is_none()
        );
        let mut webp = Vec::new();
        image::RgbImage::from_pixel(3, 2, image::Rgb([9, 9, 9]))
            .write_to(&mut Cursor::new(&mut webp), image::ImageFormat::WebP)
            .unwrap();
        assert!(decode(&webp, Kind::WebP, limits()).unwrap().is_none());
    }

    #[test]
    fn both_webp_frames_keep_their_distinct_pixels() {
        let bytes = include_bytes!("testdata/two-frames.webp");
        let animation = decode(bytes, Kind::WebP, limits()).unwrap().unwrap();
        assert_eq!(
            (animation.width, animation.height, animation.frames.len()),
            (320, 180, 2)
        );
        let first = &animation.frames[0];
        let second = &animation.frames[1];
        assert!(first.rgba[0] > 200 && first.rgba[2] < 100);
        assert!(second.rgba[0] < 100 && second.rgba[2] > 200);
    }

    #[test]
    fn a_gif_with_room_for_one_frame_accepts_only_a_still_picture() {
        for count in 1..=2 {
            let mut bytes = gif(&vec![([1, 2, 3, 255], 10); count], 1, 1);
            bytes[6..8].copy_from_slice(&8000u16.to_le_bytes());
            bytes[8..10].copy_from_slice(&5000u16.to_le_bytes());
            let picture = decode(&bytes, Kind::Gif, limits());
            if count == 1 {
                assert!(picture.unwrap().is_none());
            } else {
                assert!(picture.is_err());
            }
        }
    }

    #[test]
    fn a_damaged_or_oversized_animation_is_refused() {
        let bytes = gif(&[([1, 2, 3, 255], 10), ([3, 2, 1, 255], 10)], 4, 4);
        assert!(decode(&bytes[..bytes.len() / 2], Kind::Gif, limits()).is_err());
        assert!(decode(b"GIF89a", Kind::Gif, limits()).is_err());
        let mut small = limits();
        small.max_image_width = Some(2);
        assert!(decode(&bytes, Kind::Gif, small).is_err());
        assert!(frame_budget(8_000, 5_000).is_err(), "one 40 MP frame cannot animate");
        assert!(frame_budget(0, 10).is_err());
        assert_eq!(frame_budget(1, 1).unwrap(), MAX_FRAMES);
        assert_eq!(frame_budget(4_000, 2_500).unwrap(), 4);
    }

    #[test]
    fn frames_beyond_the_budget_are_refused_not_dropped() {
        let width = 2_000;
        let height = 2_000;
        let budget = frame_budget(width, height).unwrap();
        let frames = vec![([5, 5, 5, 255], 40); budget + 1];
        let bytes = gif(&frames, width, height);
        assert!(decode(&bytes, Kind::Gif, limits()).unwrap_err().contains("more frames"));
    }

    #[test]
    fn motion_follows_the_saved_preference_and_defaults_to_reduced() {
        use crowbar_theme::preferences::AppearancePreferences;
        assert!(!motion_allowed(None), "reduced motion starts on");
        let base = AppearancePreferences::default();
        let allowed = AppearancePreferences {
            reduced_motion: false,
            ..base.clone()
        };
        assert!(motion_allowed(Some(allowed.clone())));
        assert!(!motion_allowed(Some(AppearancePreferences {
            high_contrast: true,
            ..allowed
        })));
        assert!(!motion_allowed(Some(base)));
        assert!(!Playback::new(3, false, None).playing() && Playback::new(3, true, None).playing());
    }

    proptest! {
        #[test]
        fn finite_playback_stops_after_the_initial_play_and_all_repeats(count in 2usize..50, repeats in 0u32..20) {
            let mut playback = Playback::new(count, true, Some(repeats));
            for index in 1..count * (repeats as usize + 1) {
                prop_assert!(playback.tick(playback.serial()));
                prop_assert_eq!(playback.frame(), index % count);
                playback.presented();
            }
            prop_assert!(!playback.tick(playback.serial()));
            prop_assert!(!playback.playing());
            prop_assert_eq!(playback.displayed(), count - 1);
            playback.toggle();
            prop_assert_eq!((playback.frame(), playback.playing()), (0, true));
        }

        #[test]
        fn playback_stays_in_range_and_ignores_stale_ticks(
            count in 1usize..50,
            motion in any::<bool>(),
            repeats in proptest::option::of(0u32..8),
            steps in proptest::collection::vec(0u8..4, 0..60),
        ) {
            let mut playback = Playback::new(count, motion, repeats);
            prop_assert_eq!(playback.playing(), count > 1 && motion);
            for step in steps {
                let before = playback;
                match step {
                    0 => playback.toggle(),
                    1 => playback.step(true),
                    2 => playback.step(false),
                    _ => {
                        let stale = before.serial().wrapping_sub(1);
                        prop_assert!(!playback.tick(stale), "a stale timer must not advance");
                        prop_assert_eq!(playback, before);
                        let advanced = playback.tick(before.serial());
                        let last = before.frame() == count - 1 && repeats == Some(before.completed_repeats);
                        prop_assert_eq!(advanced, before.playing() && !last);
                        if advanced {
                            prop_assert_eq!(playback.frame(), (before.frame() + 1) % count);
                        } else {
                            prop_assert!(!playback.playing());
                            prop_assert_eq!(playback.frame(), before.frame());
                        }
                    }
                }
                prop_assert!(playback.frame() < playback.count());
                if step == 1 || step == 2 {
                    prop_assert!(!playback.playing(), "stepping pauses");
                }
                if count == 1 {
                    prop_assert!(!playback.playing() && playback.frame() == 0);
                }
            }
        }

        #[test]
        fn stepping_forward_then_back_returns_to_the_same_frame(count in 1usize..200, start in 0usize..400) {
            let mut playback = Playback::new(count, false, None);
            for _ in 0..start % count {
                playback.step(true);
            }
            let frame = playback.frame();
            playback.step(true);
            playback.step(false);
            prop_assert_eq!(playback.frame(), frame);
            for _ in 0..count {
                playback.step(false);
            }
            prop_assert_eq!(playback.frame(), frame, "count steps wrap around once");
        }

        #[test]
        fn delays_are_bounded(numerator in any::<u32>(), denominator in any::<u32>()) {
            let delay = frame_delay((numerator, denominator));
            prop_assert!(delay >= FASTEST && delay <= Duration::from_secs(60));
        }
    }
}
