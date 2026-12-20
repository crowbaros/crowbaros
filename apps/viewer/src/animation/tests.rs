// SPDX-License-Identifier: MIT

mod lazy;
mod regions;

use super::*;
use image::codecs::gif::{GifEncoder, Repeat};
use proptest::prelude::*;
use std::io::{Cursor, Write};

fn from_bytes(bytes: &[u8], kind: Kind, limits: image::Limits) -> Result<Option<(Animation, Vec<u8>)>, String> {
    let mut file = tempfile::tempfile().unwrap();
    file.write_all(bytes).unwrap();
    decode(&file, kind, limits, Arc::default())
}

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
fn long_animations_keep_their_full_frame_count_and_duration() {
    let gif = gif(&[([255, 0, 0, 255], 50), ([0, 0, 255, 255], 50)].repeat(1_001), 1, 1);
    let pair = include_bytes!("../testdata/two-frames.webp");
    let start = pair.windows(4).position(|chunk| chunk == b"ANMF").unwrap();
    let mut webp = pair[..start].to_vec();
    webp.extend_from_slice(&pair[start..].repeat(1_001));
    let size = u32::try_from(webp.len() - 8).unwrap();
    webp[4..8].copy_from_slice(&size.to_le_bytes());
    for (bytes, duration) in [(gif, "100.10 s"), (webp, "1301.30 s")] {
        let mut file = tempfile::NamedTempFile::new().unwrap();
        file.write_all(&bytes).unwrap();
        let image = crate::image_document::load_image(file.path()).unwrap();
        assert!(image.animation.is_some());
        assert!(image.metadata.contains(&("Frames".into(), "2002".into())));
        assert!(image.metadata.contains(&("Duration".into(), duration.into())));
        let animation = image.animation.unwrap();
        assert_eq!(animation.stream.lock().unwrap().next, Some(1));
        assert!(image.rgba[0] > 200 && image.rgba[2] < 100);
        let (last, pixels) = animation.frame(2_001, Arc::default()).unwrap();
        assert!(pixels[2] > 200 && pixels[0] < 100);
        let stream = last.stream.lock().unwrap();
        assert_eq!(stream.next, Some(2_002));
        assert_eq!(stream.history.len(), HISTORY_FRAMES);
        assert!(
            stream
                .history
                .iter()
                .map(|(_, frame)| frame.rgba.capacity())
                .sum::<usize>()
                <= HISTORY_BYTES
        );
        drop(stream);
        assert_eq!(last.frame(2_000, Arc::default()).unwrap().1, image.rgba);
        assert_eq!(last.frame(0, Arc::default()).unwrap().1, image.rgba);
        assert!(last.frame(2_002, Arc::default()).is_err());
        assert_eq!(std::fs::read(file.path()).unwrap(), bytes);
    }
}

#[test]
fn the_first_frames_open_before_unreadable_animation_tails() {
    let mut gif = gif(&[([255, 0, 0, 255], 50), ([0, 0, 255, 255], 50)].repeat(1200), 1, 1);
    gif.pop();
    gif.extend_from_slice(b"\x2c\0");
    let pair = include_bytes!("../testdata/two-frames.webp");
    let start = pair.windows(4).position(|chunk| chunk == b"ANMF").unwrap();
    let mut webp = pair[..start].to_vec();
    webp.extend_from_slice(&pair[start..].repeat(1200));
    webp.extend_from_slice(b"ANMF\0\0\0\0");
    let size = u32::try_from(webp.len() - 8).unwrap();
    webp[4..8].copy_from_slice(&size.to_le_bytes());
    for (kind, bytes) in [(Kind::Gif, gif), (Kind::WebP, webp)] {
        let (animation, first) = from_bytes(&bytes, kind, limits()).unwrap().unwrap();
        assert!(first[0] > 200);
        let (_, second) = animation.frame(1, Arc::default()).unwrap();
        assert!(second[2] > 200);
        let (last, pixels) = animation.frame(2399, Arc::default()).unwrap();
        assert!(pixels[2] > 200);
        let mut playback = Playback::start(last.summary, true);
        playback.show(&last);
        assert!(playback.tick(playback.serial()));
        assert!(last.frame(playback.target(), Arc::default()).is_err());
        assert!(animation.frame(2400, Arc::default()).is_err());
        assert_eq!(animation.frame(0, Arc::default()).unwrap().1, first);
    }
}

#[test]
fn a_gif_decodes_one_frame_at_a_time_with_its_delay() {
    let bytes = gif(
        &[([255, 0, 0, 255], 80), ([0, 0, 255, 255], 0), ([0, 255, 0, 255], 500)],
        4,
        3,
    );
    let (animation, first) = from_bytes(&bytes, Kind::Gif, limits()).unwrap().unwrap();
    assert_eq!(animation.summary.dimensions, (4, 3));
    assert_eq!(animation.summary.count, 3);
    assert_eq!(animation.stream.lock().unwrap().next, Some(1));
    assert_eq!(first, [255, 0, 0, 255].repeat(12));
    assert_eq!(animation.delay, Duration::from_millis(80));
    let (second, pixels) = animation.frame(1, Arc::default()).unwrap();
    assert_eq!(pixels, [0, 0, 255, 255].repeat(12));
    assert_eq!(second.delay, ZERO_DELAY);
    let (last, pixels) = second.frame(2, Arc::default()).unwrap();
    assert_eq!(pixels, [0, 255, 0, 255].repeat(12));
    assert_eq!(last.delay, Duration::from_millis(500));
    assert_eq!(last.frame(0, Arc::default()).unwrap().1, first);
}

#[test]
fn a_single_frame_gif_and_a_still_webp_open_as_pictures() {
    assert!(
        from_bytes(&gif(&[([1, 2, 3, 255], 10)], 2, 2), Kind::Gif, limits())
            .unwrap()
            .is_none()
    );
    let mut webp = Vec::new();
    image::RgbImage::from_pixel(3, 2, image::Rgb([9, 9, 9]))
        .write_to(&mut Cursor::new(&mut webp), image::ImageFormat::WebP)
        .unwrap();
    assert!(from_bytes(&webp, Kind::WebP, limits()).unwrap().is_none());
}

#[test]
fn both_webp_frames_keep_their_distinct_pixels() {
    let bytes = include_bytes!("../testdata/two-frames.webp");
    let (animation, first) = from_bytes(bytes, Kind::WebP, limits()).unwrap().unwrap();
    assert_eq!(animation.summary.dimensions, (320, 180));
    assert_eq!(animation.summary.count, 2);
    assert_eq!(animation.stream.lock().unwrap().next, Some(1));
    let (next, second) = animation.frame(1, Arc::default()).unwrap();
    assert!(first[0] > 200 && first[2] < 100);
    assert!(second[0] < 100 && second[2] > 200);
    assert_eq!(next.frame(0, Arc::default()).unwrap().1, first);
}

#[test]
fn one_gif_frame_can_reach_the_large_still_reader() {
    let mut bytes = gif(&[([1, 2, 3, 255], 10)], 1, 1);
    bytes[6..8].copy_from_slice(&10_000u16.to_le_bytes());
    bytes[8..10].copy_from_slice(&10_000u16.to_le_bytes());
    assert!(from_bytes(&bytes, Kind::Gif, limits()).unwrap().is_none());
}

#[test]
fn a_damaged_or_oversized_animation_is_refused() {
    let bytes = gif(&[([1, 2, 3, 255], 10), ([3, 2, 1, 255], 10)], 4, 4);
    assert!(from_bytes(&bytes[..bytes.len() / 2], Kind::Gif, limits()).is_err());
    assert!(from_bytes(b"GIF89a", Kind::Gif, limits()).is_err());
    let mut small = limits();
    small.max_image_width = Some(2);
    assert!(from_bytes(&bytes, Kind::Gif, small).is_err());
    let mut small = limits();
    small.max_alloc = Some(127);
    assert!(from_bytes(&bytes, Kind::Gif, small).is_err());
    assert!(frame_bytes((8_000, 5_000), limits()).is_err());
    assert!(frame_bytes((0, 10), limits()).is_err());
    assert!(frame_bytes((u32::MAX, u32::MAX), image::Limits::no_limits()).is_err());
    assert_eq!(frame_bytes((4_000, 5_000), limits()).unwrap(), MAX_FRAME_BYTES);
}

#[test]
fn frames_larger_than_the_history_budget_replay_without_retaining_old_pixels() {
    let mut bytes = gif(&[([5, 5, 5, 255], 40); 11], 1, 1);
    bytes[6..8].copy_from_slice(&2000u16.to_le_bytes());
    bytes[8..10].copy_from_slice(&2000u16.to_le_bytes());
    let (animation, first) = from_bytes(&bytes, Kind::Gif, limits()).unwrap().unwrap();
    assert_eq!(animation.summary.count, 11);
    let (last, pixels) = animation.frame(10, Arc::default()).unwrap();
    assert_eq!(pixels, first);
    assert!(last.stream.lock().unwrap().history.is_empty());
    assert_eq!(last.frame(0, Arc::default()).unwrap().1, first);
}

#[test]
fn an_animation_follows_its_descriptor_and_detects_in_place_changes() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("animated.gif");
    let original = dir.path().join("original.gif");
    let bytes = gif(&[([255, 0, 0, 255], 40), ([0, 0, 255, 255], 40)], 2, 2);
    std::fs::write(&path, &bytes).unwrap();
    let first = Arc::new(crate::image_document::load_image(&path).unwrap());
    std::fs::rename(&path, &original).unwrap();
    std::fs::write(&path, b"replacement").unwrap();
    let second = first.clone().at_frame(1, Arc::default()).unwrap();
    assert_eq!(second.rgba, [0, 0, 255, 255].repeat(4));
    assert_eq!(first.rgba, [255, 0, 0, 255].repeat(4));
    assert_eq!(std::fs::read(&original).unwrap(), bytes);
    std::fs::write(&original, b"truncated").unwrap();
    assert!(
        second
            .clone()
            .at_frame(0, Arc::default())
            .unwrap_err()
            .contains("changed")
    );
    assert_eq!(second.rgba, [0, 0, 255, 255].repeat(4));
}

#[test]
fn cancelling_an_open_or_a_seek_leaves_the_reader_reusable() {
    let bytes = gif(&[([1, 2, 3, 255], 40); 20], 2, 2);
    let mut file = tempfile::tempfile().unwrap();
    file.write_all(&bytes).unwrap();
    let job = Job::default();
    let token = job.token();
    drop(job);
    assert!(
        decode(&file, Kind::Gif, limits(), token.clone())
            .unwrap_err()
            .contains("cancelled")
    );
    let (animation, first) = decode(&file, Kind::Gif, limits(), Arc::default()).unwrap().unwrap();
    assert!(animation.frame(19, token).unwrap_err().contains("cancelled"));
    assert_eq!(animation.stream.lock().unwrap().next, Some(1));
    assert_eq!(animation.frame(19, Arc::default()).unwrap().1, first);
}

#[test]
fn backwards_steps_wrap_at_the_largest_representable_count() {
    let mut playback = Playback::new(usize::MAX, false, None);
    playback.step(false);
    assert_eq!(playback.frame(), usize::MAX - 1);
    playback.step(false);
    assert_eq!(playback.frame(), usize::MAX - 2);
}

#[test]
fn pause_holds_the_displayed_frame_during_a_pending_tick() {
    let mut playback = Playback::new(3, true, None);
    assert!(playback.tick(playback.serial()));
    assert_ne!(playback.frame(), playback.displayed());
    playback.toggle();
    assert!(!playback.playing());
    assert_eq!(playback.frame(), playback.displayed());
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
    fn transparent_gif_patches_and_disposal_survive_eviction_and_seeking(
        patches in proptest::collection::vec((0u16..4, 0u16..11, 0u8..4, 0u8..4, any::<bool>()), 2..18),
        order in proptest::collection::vec(any::<usize>(), 0..12),
    ) {
        use image::AnimationDecoder;
        let mut bytes = Vec::new();
        {
            let palette = [0, 0, 0, 255, 0, 0, 0, 255, 0, 0, 0, 255];
            let mut encoder = ::gif::Encoder::new(&mut bytes, 4, 11, &palette).unwrap();
            for &(left, top, disposal, index, interlaced) in &patches {
                let width = 4 - left;
                let height = 11 - top;
                let buffer = (0..width * height).map(|n| (n as u8 + index) % 4).collect::<Vec<_>>();
                let patch = ::gif::Frame {
                    left, top, width, height, interlaced, transparent: Some(0),
                    dispose: ::gif::DisposalMethod::from_u8(disposal).unwrap(),
                    buffer: buffer.into(),
                    ..Default::default()
                };
                encoder.write_frame(&patch).unwrap();
            }
        }
        let expected = image::codecs::gif::GifDecoder::new(Cursor::new(&bytes)).unwrap()
            .into_frames().collect_frames().unwrap();
        let (animation, first) = from_bytes(&bytes, Kind::Gif, limits()).unwrap().unwrap();
        prop_assert_eq!(animation.summary.count, patches.len());
        prop_assert_eq!(&first, expected[0].buffer().as_raw());
        for index in (1..patches.len()).chain(order.into_iter().map(|n| n % patches.len())) {
            let (frame, pixels) = animation.frame(index, Arc::default()).unwrap();
            prop_assert_eq!(frame.index, index);
            prop_assert_eq!(&pixels, expected[index].buffer().as_raw());
        }
    }

    #[test]
    fn frame_memory_is_checked_before_allocation(
        width in prop_oneof![0..=20_000u32, any::<u32>()],
        height in prop_oneof![0..=20_000u32, any::<u32>()],
        budget in 0u64..=200_000_000,
    ) {
        let mut limits = limits();
        limits.max_alloc = Some(budget);
        let bytes = u128::from(width) * u128::from(height) * 4;
        let fits = (1..=16_384).contains(&width) && (1..=16_384).contains(&height)
            && bytes <= MAX_FRAME_BYTES as u128 && bytes * 2 <= u128::from(budget);
        let result = frame_bytes((width, height), limits);
        prop_assert_eq!(result.is_ok(), fits);
        if let Ok(accepted) = result {
            prop_assert_eq!(accepted as u128, bytes);
        }
    }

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
            prop_assert!(playback.frame() < playback.count);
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
