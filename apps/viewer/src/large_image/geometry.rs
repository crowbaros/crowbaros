// SPDX-License-Identifier: MIT
use Orientation::*;
use crowbar_markup::PixelRect;
use image::metadata::Orientation;

pub(super) fn rotate(mut orientation: Orientation, turns: u8) -> Orientation {
    for _ in 0..turns % 4 {
        orientation = match orientation {
            NoTransforms => Rotate90,
            Rotate90 => Rotate180,
            Rotate180 => Rotate270,
            Rotate270 => NoTransforms,
            FlipHorizontal => Rotate270FlipH,
            Rotate270FlipH => FlipVertical,
            FlipVertical => Rotate90FlipH,
            Rotate90FlipH => FlipHorizontal,
        };
    }
    orientation
}

pub(super) fn oriented((w, h): (u32, u32), orientation: Orientation) -> (u32, u32) {
    match orientation {
        Rotate90 | Rotate270 | Rotate90FlipH | Rotate270FlipH => (h, w),
        _ => (w, h),
    }
}

pub(super) fn original(selection: PixelRect, size: (u32, u32), orientation: Orientation) -> Option<PixelRect> {
    let (w, h) = oriented(size, orientation);
    if !selection.fits_inside(w, h) {
        return None;
    }
    let PixelRect { x, y, width, height } = selection;
    let right = w - width - x;
    let bottom = h - height - y;
    let (x, y) = match orientation {
        NoTransforms => (x, y),
        Rotate90 => (y, right),
        Rotate180 => (right, bottom),
        Rotate270 => (bottom, x),
        FlipHorizontal => (right, y),
        FlipVertical => (x, bottom),
        Rotate90FlipH => (y, x),
        Rotate270FlipH => (bottom, right),
    };
    let (width, height) = oriented((width, height), orientation);
    Some(PixelRect { x, y, width, height })
}

pub(crate) fn project(selection: PixelRect, preview: (u32, u32), native: (u32, u32)) -> Option<PixelRect> {
    if !selection.fits_inside(preview.0, preview.1) || native.0 == 0 || native.1 == 0 {
        return None;
    }
    let (x, width) = span(selection.x, selection.width, preview.0, native.0)?;
    let (y, height) = span(selection.y, selection.height, preview.1, native.1)?;
    Some(PixelRect { x, y, width, height })
}

pub(super) fn span(start: u32, length: u32, from: u32, to: u32) -> Option<(u32, u32)> {
    let first = u64::from(start) * u64::from(to) / u64::from(from);
    let end = (u64::from(start.checked_add(length)?) * u64::from(to)).div_ceil(u64::from(from));
    Some((first.try_into().ok()?, (end - first).try_into().ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{DynamicImage, Rgba, RgbaImage};
    use proptest::prelude::*;

    #[test]
    fn every_displayed_pixel_maps_back_through_exif_and_manual_rotation() {
        let source = RgbaImage::from_fn(9, 6, |x, y| Rgba([x as u8, y as u8, 0, 255]));
        for value in 1..=8 {
            let exif = Orientation::from_exif(value).unwrap();
            let mut displayed = DynamicImage::ImageRgba8(source.clone());
            displayed.apply_orientation(exif);
            for turns in 0..4 {
                let orientation = rotate(exif, turns);
                let image = displayed.as_rgba8().unwrap();
                assert_eq!(oriented(source.dimensions(), orientation), image.dimensions());
                for (x, y, pixel) in image.enumerate_pixels() {
                    let rect = PixelRect {
                        x,
                        y,
                        width: 1,
                        height: 1,
                    };
                    let raw = original(rect, source.dimensions(), orientation).unwrap();
                    assert_eq!(pixel, &source[(raw.x, raw.y)]);
                }
                displayed.apply_orientation(Rotate90);
            }
        }
    }

    proptest! {
        #[test]
        fn the_projected_crop_is_the_smallest_enclosing_native_rectangle(
            from in 1u32..=u32::MAX, to in 1u32..=u32::MAX, x in any::<u32>(), len in any::<u32>(),
        ) {
            let x = x % from;
            let width = 1 + len % (from - x);
            let crop = PixelRect { x, y: x, width, height: width };
            let result = project(crop, (from,from), (to,to)).unwrap();
            prop_assert!(result.fits_inside(to, to));
            prop_assert_eq!((result.x, result.width), (result.y, result.height));
            let left = u64::from(result.x) * u64::from(from);
            let right = u64::from(result.x + result.width) * u64::from(from);
            let start = u64::from(x) * u64::from(to);
            let end = u64::from(x + width) * u64::from(to);
            prop_assert!(left <= start && start - left < u64::from(from));
            prop_assert!(right >= end && right - end < u64::from(from));
        }
    }
}
