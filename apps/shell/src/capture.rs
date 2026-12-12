// SPDX-License-Identifier: MIT
//! Select pixels from the same frozen output the screenshot overlay shows.

use image::{ExtendedColorType, GenericImageView, ImageEncoder, ImageResult, RgbaImage, codecs::png::PngEncoder};
use std::sync::Arc;

/// Positions are in logical pixels relative to this output's top-left corner.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Selection {
    Region {
        start: (f64, f64),
        end: (f64, f64),
    },
    Window {
        top_left: (f64, f64),
        bottom_right: (f64, f64),
    },
    Display,
}

pub(crate) struct LastRegion {
    pub(crate) output: String,
    pub(crate) size: (i32, i32),
    pub(crate) selection: Selection,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PixelRect {
    pub(crate) x: u32,
    pub(crate) y: u32,
    pub(crate) width: u32,
    pub(crate) height: u32,
}

/// A single capture in display orientation, taken before opening the overlay.
pub(crate) struct FrozenOutput {
    frame: Arc<RgbaImage>,
    logical_size: (f64, f64),
}

impl FrozenOutput {
    pub(crate) fn new(frame: RgbaImage, logical_size: (f64, f64)) -> Option<Self> {
        let (w, h) = logical_size;
        (w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0 && frame.width() > 0 && frame.height() > 0).then_some(
            Self {
                frame: Arc::new(frame),
                logical_size,
            },
        )
    }

    /// Shared by the live dimension label and final crop. Include partially
    /// selected edge pixels, but a click alone selects no region.
    pub(crate) fn pixel_rect(&self, selection: Selection) -> Option<PixelRect> {
        let (w, h) = self.frame.dimensions();
        let (start, end) = match selection {
            Selection::Region { start, end } => (start, end),
            Selection::Window { top_left, bottom_right } => (top_left, bottom_right),
            Selection::Display => {
                return Some(PixelRect {
                    x: 0,
                    y: 0,
                    width: w,
                    height: h,
                });
            }
        };
        let (x, width) = pixel_span(start.0, end.0, self.logical_size.0, w)?;
        let (y, height) = pixel_span(start.1, end.1, self.logical_size.1, h)?;
        Some(PixelRect { x, y, width, height })
    }

    pub(crate) fn pixels(&self, selection: Selection) -> Option<Arc<RgbaImage>> {
        let rect = self.pixel_rect(selection)?;
        if (rect.width, rect.height) == self.frame.dimensions() {
            Some(self.frame.clone())
        } else {
            Some(Arc::new(
                self.frame.view(rect.x, rect.y, rect.width, rect.height).to_image(),
            ))
        }
    }
}

pub(crate) fn png(image: &RgbaImage) -> ImageResult<Vec<u8>> {
    let mut png = Vec::new();
    PngEncoder::new(&mut png).write_image(image.as_raw(), image.width(), image.height(), ExtendedColorType::Rgba8)?;
    Ok(png)
}

fn pixel_span(a: f64, b: f64, logical_extent: f64, pixels: u32) -> Option<(u32, u32)> {
    if !a.is_finite() || !b.is_finite() {
        return None;
    }
    let lo = a.min(b).clamp(0.0, logical_extent);
    let hi = a.max(b).clamp(0.0, logical_extent);
    if lo >= hi {
        return None;
    }
    let scale = f64::from(pixels) / logical_extent;
    let start = (lo * scale).floor() as u32;
    let end = ((hi * scale).ceil() as u32).min(pixels);
    (start < end).then(|| (start, end - start))
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ImageFormat, Rgba};

    fn output() -> FrozenOutput {
        let frame = RgbaImage::from_fn(12, 8, |x, y| Rgba([x as u8, y as u8, 42, 255]));
        FrozenOutput::new(frame, (8.0, 4.0)).unwrap()
    }

    fn decoded(selection: Selection) -> RgbaImage {
        let png = png(&output().pixels(selection).unwrap()).unwrap();
        image::load_from_memory_with_format(&png, ImageFormat::Png)
            .unwrap()
            .into_rgba8()
    }

    #[test]
    fn reversed_region_is_clipped_and_rounded_outward_at_fractional_scale() {
        let selection = Selection::Region {
            start: (4.25, 3.1),
            end: (-2.0, 1.25),
        };
        assert_eq!(
            output().pixel_rect(selection),
            Some(PixelRect {
                x: 0,
                y: 2,
                width: 7,
                height: 5
            })
        );
        let crop = decoded(selection);
        assert_eq!(crop.dimensions(), (7, 5));
        assert_eq!(crop.get_pixel(6, 4).0, [6, 6, 42, 255]);
    }

    #[test]
    fn window_at_display_edge_only_includes_visible_pixels() {
        let crop = decoded(Selection::Window {
            top_left: (6.0, -1.0),
            bottom_right: (12.0, 2.0),
        });
        assert_eq!(crop.dimensions(), (3, 4));
        assert_eq!(crop.get_pixel(0, 0).0, [9, 0, 42, 255]);
        assert_eq!(crop.get_pixel(2, 3).0, [11, 3, 42, 255]);
    }

    #[test]
    fn display_preserves_every_pixel() {
        assert_eq!(decoded(Selection::Display), *output().frame);
    }

    #[test]
    fn empty_offscreen_and_invalid_regions_produce_no_png() {
        for (start, end) in [
            ((1.1, 1.0), (1.1, 2.0)),
            ((9.0, 4.0), (12.0, 5.0)),
            ((f64::NAN, 0.0), (1.0, 1.0)),
        ] {
            assert!(output().pixels(Selection::Region { start, end }).is_none());
        }
    }
}
