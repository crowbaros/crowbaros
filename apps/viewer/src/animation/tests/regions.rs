// SPDX-License-Identifier: MIT

use super::*;

fn large_gif() -> Vec<u8> {
    let mut bytes = gif(&[([255, 0, 0, 255], 50), ([0, 0, 255, 255], 50)], 16, 12);
    bytes[6..8].copy_from_slice(&10_000u16.to_le_bytes());
    bytes[8..10].copy_from_slice(&10_000u16.to_le_bytes());
    bytes
}

fn large_webp() -> Vec<u8> {
    let mut bytes = include_bytes!("../../testdata/two-frames.webp").to_vec();
    let size = 9_999u32.to_le_bytes();
    bytes[24..27].copy_from_slice(&size[..3]);
    bytes[27..30].copy_from_slice(&size[..3]);
    bytes
}

#[test]
fn large_canvases_keep_their_native_size_and_open_on_a_bounded_raster() {
    for (kind, bytes) in [(Kind::Gif, large_gif()), (Kind::WebP, large_webp())] {
        let (animation, pixels) = from_bytes(&bytes, kind, limits()).unwrap().unwrap();
        assert_eq!(animation.summary.dimensions, (10_000, 10_000));
        assert_eq!(animation.dimensions(), (2048, 2048));
        assert_eq!(pixels.len(), 2048 * 2048 * 4);
        assert!(pixels[0] > 200);
        let (second, pixels) = animation.frame(1, Arc::default()).unwrap();
        assert_eq!(second.dimensions(), (2048, 2048));
        assert!(pixels[2] > 200);
        assert!(second.frame(0, Arc::default()).unwrap().1[0] > 200);
    }
}

const CORNER: PixelRect = PixelRect {
    x: 9998,
    y: 9998,
    width: 1,
    height: 1,
};

fn corner_gif() -> Vec<u8> {
    let mut bytes = Vec::new();
    {
        let mut encoder = ::gif::Encoder::new(&mut bytes, 10_000, 10_000, &[255, 0, 0, 0, 0, 255]).unwrap();
        for index in [0, 1] {
            encoder
                .write_frame(&::gif::Frame {
                    left: CORNER.x as u16,
                    top: CORNER.y as u16,
                    width: 1,
                    height: 1,
                    buffer: vec![index].into(),
                    ..Default::default()
                })
                .unwrap();
        }
    }
    bytes
}

fn solid_lossless(width: u32, height: u32, [r, g, b, a]: [u8; 4]) -> Vec<u8> {
    let mut encoded = b"VP8L\x0d\0\0\0\x2f".to_vec();
    let dimensions = (width - 1) | ((height - 1) << 14) | (u32::from(a != 255) << 28);
    encoded.extend_from_slice(&dimensions.to_le_bytes());
    let mut single_symbol_codes = 0u64;
    for (channel, value) in [g, r, b, a, 0].into_iter().enumerate() {
        single_symbol_codes |= (5 | (u64::from(value) << 3)) << (3 + channel * 11);
    }
    encoded.extend_from_slice(&single_symbol_codes.to_le_bytes());
    encoded.push(0);
    encoded
}

pub(super) fn animated_webp((width, height): (u32, u32), patches: &[(PixelRect, [u8; 4], u8)]) -> Vec<u8> {
    let mut bytes = b"RIFF\0\0\0\0WEBPVP8X\x0a\0\0\0\x12\0\0\0".to_vec();
    for side in [width, height] {
        bytes.extend_from_slice(&(side - 1).to_le_bytes()[..3]);
    }
    bytes.extend_from_slice(b"ANIM\x06\0\0\0\0\0\0\0\0\0");
    for &(rect, color, flags) in patches {
        let pixels = solid_lossless(rect.width, rect.height, color);
        bytes.extend_from_slice(b"ANMF");
        bytes.extend_from_slice(&(16 + pixels.len() as u32).to_le_bytes());
        for value in [rect.x / 2, rect.y / 2, rect.width - 1, rect.height - 1, 100] {
            bytes.extend_from_slice(&value.to_le_bytes()[..3]);
        }
        bytes.push(flags);
        bytes.extend_from_slice(&pixels);
    }
    let size = bytes.len() as u32 - 8;
    bytes[4..8].copy_from_slice(&size.to_le_bytes());
    bytes
}

#[test]
fn the_displayed_frame_retains_its_own_native_detail_across_playback_and_rotation() {
    for bytes in [
        corner_gif(),
        animated_webp((10_000, 10_000), &[(CORNER, RED, 2), (CORNER, BLUE, 2)]),
    ] {
        let file = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(file.path(), bytes).unwrap();
        let held = Arc::new(crate::image_document::load_image(file.path()).unwrap());
        let next = held.clone().at_frame(1, Arc::default()).unwrap();
        for (frame, expected) in [(held, RED), (next, BLUE)] {
            let original = frame.original.as_ref().unwrap().rotated(1);
            let turned = PixelRect {
                x: 1,
                y: CORNER.x,
                ..CORNER
            };
            assert_eq!(original.dimensions(), (10_000, 10_000));
            assert_eq!(original.source_bounds(turned), Some(CORNER));
            assert_eq!(
                original.region(turned, (1, 1), &Default::default()).unwrap().into_raw(),
                expected
            );
        }
    }
}

#[test]
fn native_regions_keep_the_held_frame_even_when_the_overview_misses_the_pixel() {
    let webp = animated_webp((10_000, 10_000), &[(CORNER, RED, 2), (CORNER, BLUE, 2)]);
    for (kind, bytes) in [(Kind::Gif, corner_gif()), (Kind::WebP, webp)] {
        let (held, first) = from_bytes(&bytes, kind, limits()).unwrap().unwrap();
        let (playing, second) = held.frame(1, Arc::default()).unwrap();
        assert_eq!(first, second);
        assert_eq!(held.region(CORNER, (1, 1), Arc::default()).unwrap().into_raw(), RED);
        assert_eq!(playing.region(CORNER, (1, 1), Arc::default()).unwrap().into_raw(), BLUE);
        let stream = held.stream.lock().unwrap();
        assert_eq!(stream.next, Some(2));
        assert!(stream.history.is_empty());
    }
}

#[test]
fn native_regions_reject_invalid_outputs_and_cancel_without_displacing_playback() {
    let (held, _) = from_bytes(&corner_gif(), Kind::Gif, limits()).unwrap().unwrap();
    let full = PixelRect {
        x: 0,
        y: 0,
        width: 10_000,
        height: 10_000,
    };
    for output in [(0, 1), (10_001, 1), (10_000, 1201)] {
        assert!(held.region(full, output, Arc::default()).is_err());
    }
    let outside = PixelRect { x: u32::MAX, ..CORNER };
    assert!(held.region(outside, (1, 1), Arc::default()).is_err());
    let cancelled = Arc::new(AtomicBool::new(true));
    assert!(
        held.region(CORNER, (1, 1), cancelled)
            .unwrap_err()
            .contains("cancelled")
    );
    assert_eq!(held.stream.lock().unwrap().next, Some(1));
    assert_eq!(held.region(CORNER, (1, 1), Arc::default()).unwrap().into_raw(), RED);
}

#[test]
fn webp_opens_and_keeps_native_detail_between_the_region_and_frame_budgets() {
    let size = (4000, 3001);
    let whole = crate::large_image::full(size);
    let corner = PixelRect {
        x: 3998,
        y: 3000,
        width: 2,
        height: 1,
    };
    let bytes = animated_webp(size, &[(whole, RED, 2), (corner, BLUE, 2)]);
    let (first, pixels) = from_bytes(&bytes, Kind::WebP, limits()).unwrap().unwrap();
    assert_eq!(first.summary.dimensions, size);
    assert!(crate::vips::validate(size, whole, first.dimensions()).is_ok());
    assert_eq!(&pixels[pixels.len() - 4..], &RED);
    let (second, _) = first.frame(1, Arc::default()).unwrap();
    for (frame, color) in [(first, RED), (second, BLUE)] {
        let detail = frame.region(corner, (2, 1), Arc::default()).unwrap();
        assert_eq!(detail.into_raw(), color.repeat(2));
    }
}

#[test]
fn a_lossless_webp_patch_must_match_its_header_even_for_the_external_reader() {
    let patch = crate::large_image::full((4000, 3001));
    let mut bytes = animated_webp((10_000, 10_000), &[(patch, RED, 2), (CORNER, BLUE, 2)]);
    let at = bytes.windows(4).position(|s| s == b"VP8L").unwrap() + 9;
    bytes[at..at + 4].copy_from_slice(&(4000u32 | (3000 << 14)).to_le_bytes());
    assert!(from_bytes(&bytes, Kind::WebP, limits()).is_err());
}

#[test]
fn a_large_encoded_patch_uses_the_bounded_picture_reader_for_an_overview_and_a_native_crop() {
    let patch = PixelRect {
        x: 6000,
        y: 6998,
        width: 4000,
        height: 3001,
    };
    let webp = animated_webp((10_000, 10_000), &[(patch, RED, 2), (CORNER, BLUE, 2)]);
    let (held, first) = from_bytes(&webp, Kind::WebP, limits()).unwrap().unwrap();
    assert_eq!(&first[..4], &[0; 4]);
    assert_eq!(&first[first.len() - 4..], &RED);
    let detail = PixelRect {
        x: 9998,
        y: 9998,
        width: 2,
        height: 2,
    };
    let crop = held.region(detail, (2, 2), Arc::default()).unwrap();
    assert_eq!(&crop[(1, 0)].0, &RED);
    assert_eq!(&crop[(1, 1)].0, &[0; 4]);
    let (playing, _) = held.frame(1, Arc::default()).unwrap();
    let crop = playing.region(detail, (2, 2), Arc::default()).unwrap();
    assert_eq!(&crop[(0, 0)].0, &BLUE);
    assert_eq!(&crop[(1, 0)].0, &RED);
}

fn over(foreground: [u8; 4], background: [u8; 4]) -> [u8; 4] {
    let front = f64::from(foreground[3]);
    if front == 0.0 {
        return background;
    }
    let back = (f64::from(background[3]) * (1.0 - front / 255.0)).round();
    let mut result = [0; 4];
    for i in 0..3 {
        let light = front * f64::from(foreground[i]) + back * f64::from(background[i]);
        result[i] = (light / (front + back)) as u8;
    }
    result[3] = (front + back) as u8;
    result
}

fn check_compositing(frames: &[([u8; 4], u8, bool)]) {
    let region = crate::large_image::full((4, 2));
    let patches = frames
        .iter()
        .map(|&(color, flags, right)| {
            (
                PixelRect {
                    x: if right { 2 } else { 0 },
                    width: 2,
                    ..region
                },
                color,
                flags,
            )
        })
        .collect::<Vec<_>>();
    let bytes = animated_webp((4, 2), &patches);
    let (animation, _) = from_bytes(&bytes, Kind::WebP, limits()).unwrap().unwrap();
    let mut halves = [[0; 4]; 2];
    let mut reference = patches.clone();
    for (index, &(color, flags, right)) in frames.iter().enumerate() {
        let side = usize::from(right);
        if halves[side][3] == 0 && color[3] != 0 {
            reference[index].2 |= 2;
        }
        halves[side] = if flags & 2 == 0 {
            over(color, halves[side])
        } else {
            color
        };
        let expected = image::RgbaImage::from_fn(4, 2, |x, _| image::Rgba(halves[(x / 2) as usize]));
        let (frame, pixels) = animation.frame(index, Arc::default()).unwrap();
        assert_eq!(&pixels, expected.as_raw());
        assert_eq!(frame.region(region, (4, 2), Arc::default()).unwrap(), expected);
        if flags & 1 != 0 {
            halves[side] = [0; 4];
        }
    }
    use image::AnimationDecoder;
    let native = image::codecs::webp::WebPDecoder::new(Cursor::new(animated_webp((4, 2), &reference)))
        .unwrap()
        .into_frames()
        .collect_frames()
        .unwrap();
    assert_eq!(native.len(), frames.len());
    for (index, expected) in native.iter().enumerate() {
        let (_, pixels) = animation.frame(index, Arc::default()).unwrap();
        assert_eq!(&pixels, expected.buffer().as_raw());
    }
}

#[test]
fn the_faintest_visible_pixel_over_transparency_keeps_its_color() {
    check_compositing(&[([0, 255, 0, 1], 0, false), ([0; 4], 0, false)]);
}

proptest! {
    #[test]
    fn webp_regions_match_native_compositing_with_offsets_blending_and_disposal(
        frames in proptest::collection::vec((any::<[u8; 4]>(), 0u8..4, any::<bool>()), 2..8),
    ) {
        check_compositing(&frames);
    }

    #[test]
    fn sampled_canvases_preserve_native_bounds_and_use_a_bounded_raster(
        width in prop_oneof![1..=20_000u32, 1..=u32::MAX],
        height in prop_oneof![1..=20_000u32, 1..=u32::MAX],
    ) {
        let size = (width, height);
        for kind in [Kind::Gif, Kind::WebP] {
            let view = View::whole(kind, size);
            prop_assert_eq!(view.rect, crate::large_image::full(size));
            prop_assert!(frame_bytes(view.output, limits()).is_ok());
            let (w, h) = view.output;
            prop_assert!(w <= width && h <= height);
            let fits = match kind {
                Kind::Gif => frame_bytes(size, limits()).is_ok(),
                Kind::WebP => {
                    prop_assert!(crate::vips::validate(size, view.rect, view.output).is_ok());
                    crate::vips::validate(size, view.rect, size).is_ok()
                }
            };
            if fits {
                prop_assert_eq!(view.output, size);
            } else {
                prop_assert_eq!(w.max(h), 2048);
            }
        }
    }
}
