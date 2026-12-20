// SPDX-License-Identifier: MIT
//! Select pixels from the same frozen output the screenshot overlay shows.

pub(crate) use crowbar_markup::PixelRect;
use crowbar_markup::Region;
use gpui::RenderImage;
#[cfg(test)]
use image::GenericImageView;
use image::{ExtendedColorType, ImageEncoder, ImageResult, RgbaImage, codecs::png::PngEncoder};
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

enum FrozenPixels {
    #[cfg(test)]
    Rgba(Arc<RgbaImage>),
    Bgra {
        preview: Arc<RenderImage>,
        width: u32,
        height: u32,
    },
}

/// A single capture in display orientation, taken before opening the overlay.
pub(crate) struct FrozenOutput {
    frame: FrozenPixels,
    logical_size: (f64, f64),
}

impl FrozenOutput {
    #[cfg(test)]
    pub(crate) fn new(frame: RgbaImage, logical_size: (f64, f64)) -> Option<Self> {
        let (w, h) = logical_size;
        (w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0 && frame.width() > 0 && frame.height() > 0).then_some(
            Self {
                frame: FrozenPixels::Rgba(Arc::new(frame)),
                logical_size,
            },
        )
    }

    pub(crate) fn from_bgra(preview: Arc<RenderImage>, logical_size: (f64, f64)) -> Option<Self> {
        let (w, h) = logical_size;
        let size = preview.size(0);
        let width = u32::try_from(size.width.0).ok()?;
        let height = u32::try_from(size.height.0).ok()?;
        let expected_len = usize::try_from(width)
            .ok()
            .and_then(|pw| usize::try_from(height).ok().and_then(|ph| pw.checked_mul(ph)))
            .and_then(|px| px.checked_mul(4))?;
        let valid_bytes = preview.as_bytes(0).is_some_and(|bytes| bytes.len() == expected_len);
        (w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0 && width > 0 && height > 0 && valid_bytes).then_some(
            Self {
                frame: FrozenPixels::Bgra { preview, width, height },
                logical_size,
            },
        )
    }

    fn dimensions(&self) -> (u32, u32) {
        match &self.frame {
            #[cfg(test)]
            FrozenPixels::Rgba(frame) => frame.dimensions(),
            FrozenPixels::Bgra { width, height, .. } => (*width, *height),
        }
    }

    /// Shared by the live dimension label and final crop. Include partially
    /// selected edge pixels, but a click alone selects no region.
    pub(crate) fn pixel_rect(&self, selection: Selection) -> Option<PixelRect> {
        let (w, h) = self.dimensions();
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
        Region { start, end }.pixels(self.logical_size, (w, h))
    }

    pub(crate) fn pixels(&self, selection: Selection) -> Option<Arc<RgbaImage>> {
        let rect = self.pixel_rect(selection)?;
        match &self.frame {
            #[cfg(test)]
            FrozenPixels::Rgba(frame) => {
                if (rect.width, rect.height) == frame.dimensions() {
                    Some(frame.clone())
                } else {
                    Some(Arc::new(frame.view(rect.x, rect.y, rect.width, rect.height).to_image()))
                }
            }
            FrozenPixels::Bgra { preview, width, .. } => {
                let bgra = preview.as_bytes(0)?;
                let full_w = *width as usize;
                let crop_x = rect.x as usize;
                let crop_y = rect.y as usize;
                let crop_w = rect.width as usize;
                let crop_h = rect.height as usize;
                let mut rgba = Vec::with_capacity(crop_w * crop_h * 4);
                for row in crop_y..crop_y + crop_h {
                    let start = (row * full_w + crop_x) * 4;
                    let end = start + crop_w * 4;
                    for &[b, g, r, a] in bgra[start..end].as_chunks::<4>().0 {
                        rgba.extend_from_slice(&[r, g, b, a]);
                    }
                }
                RgbaImage::from_raw(rect.width, rect.height, rgba).map(Arc::new)
            }
        }
    }
}

pub(crate) fn png(image: &RgbaImage) -> ImageResult<Vec<u8>> {
    let mut png = Vec::new();
    PngEncoder::new(&mut png).write_image(image.as_raw(), image.width(), image.height(), ExtendedColorType::Rgba8)?;
    Ok(png)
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
        let expected = RgbaImage::from_fn(12, 8, |x, y| Rgba([x as u8, y as u8, 42, 255]));
        assert_eq!(decoded(Selection::Display), expected);
    }

    #[test]
    fn bgra_backed_output_crops_identically_to_rgba() {
        let rgba = RgbaImage::from_fn(12, 8, |x, y| Rgba([x as u8, y as u8, 42, 255]));
        let preview = crowbar_ui::render_image_from_rgba(12, 8, rgba.as_raw().clone()).unwrap();
        let from_rgba = FrozenOutput::new(rgba, (8.0, 4.0)).unwrap();
        let from_bgra = FrozenOutput::from_bgra(preview, (8.0, 4.0)).unwrap();
        for selection in [
            Selection::Display,
            Selection::Region {
                start: (4.25, 3.1),
                end: (-2.0, 1.25),
            },
            Selection::Window {
                top_left: (6.0, -1.0),
                bottom_right: (12.0, 2.0),
            },
        ] {
            assert_eq!(from_bgra.pixel_rect(selection), from_rgba.pixel_rect(selection));
            assert_eq!(from_bgra.pixels(selection), from_rgba.pixels(selection));
        }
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
