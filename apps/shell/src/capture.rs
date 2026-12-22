// SPDX-License-Identifier: MIT
//! Select pixels from the same frozen output the picker shows.

use anyhow::{Context as _, Result};
pub(crate) use crowbar_markup::PixelRect;
use crowbar_markup::{Document, Region};
use gpui::{Image, RenderImage};
use image::{ExtendedColorType, ImageEncoder, ImageResult, RgbaImage, codecs::png::PngEncoder};
use std::sync::Arc;

use crate::compositor::Target;

/// Positions are in logical pixels relative to this output's top-left corner.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Selection {
    Region {
        start: (f64, f64),
        end: (f64, f64),
    },
    Window {
        /// Its place in [`Target::windows`].
        index: usize,
        top_left: (f64, f64),
        bottom_right: (f64, f64),
    },
    Display,
}

#[derive(Clone)]
pub(crate) struct LastRegion {
    pub(crate) output: String,
    pub(crate) size: (i32, i32),
    pub(crate) selection: Selection,
}

#[derive(Clone)]
pub(crate) struct Saved {
    pub(crate) document: Document,
    pub(crate) origin: (u32, u32),
    pub(crate) thumbnail: Arc<RenderImage>,
    pub(crate) name: Option<String>,
    pub(crate) image: Arc<Image>,
    pub(crate) copied: Option<bool>,
}

impl Saved {
    pub(crate) fn same_capture(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.document.picture.source, &other.document.picture.source)
    }
}

pub(crate) struct OutputStatus {
    version: Arc<Image>,
    name: Option<String>,
    copied: Option<bool>,
}

impl OutputStatus {
    pub(crate) fn apply(&self, saved: &mut Saved) -> bool {
        if !Arc::ptr_eq(&self.version, &saved.image) {
            return false;
        }
        if self.name.is_some() {
            saved.name.clone_from(&self.name);
        }
        saved.copied = self.copied.or(saved.copied);
        true
    }
}

struct PendingSave {
    version: Arc<Image>,
    replies: Vec<async_channel::Sender<Option<String>>>,
}

#[derive(Default)]
pub(crate) struct Session {
    recent: Vec<Saved>,
    pending_saves: Vec<PendingSave>,
    pub(crate) ink: Option<u32>,
    pub(crate) width: Option<f32>,
}

impl Session {
    pub(crate) fn recent(&self) -> &[Saved] {
        &self.recent
    }

    pub(crate) fn clear(&mut self) {
        self.recent.clear();
    }

    pub(crate) fn update(&mut self, saved: &Saved) -> bool {
        if let Some(slot) = self.recent.iter_mut().find(|item| item.same_capture(saved)) {
            *slot = saved.clone();
            return true;
        }
        false
    }

    pub(crate) fn update_output(&mut self, saved: &Saved) -> OutputStatus {
        self.apply_output(OutputStatus {
            version: saved.image.clone(),
            name: saved.name.clone(),
            copied: saved.copied,
        })
    }

    pub(crate) fn begin_save(&mut self, version: &Arc<Image>, reply: async_channel::Sender<Option<String>>) -> bool {
        if let Some(save) = self
            .pending_saves
            .iter_mut()
            .find(|save| Arc::ptr_eq(&save.version, version))
        {
            save.replies.push(reply);
            return false;
        }
        self.pending_saves.push(PendingSave {
            version: version.clone(),
            replies: vec![reply],
        });
        true
    }

    pub(crate) fn finish_save(&mut self, version: Arc<Image>, name: Option<String>) -> Option<OutputStatus> {
        let index = self
            .pending_saves
            .iter()
            .position(|save| Arc::ptr_eq(&save.version, &version))?;
        for reply in self.pending_saves.swap_remove(index).replies {
            let _ = reply.try_send(name.clone());
        }
        Some(self.apply_output(OutputStatus {
            version,
            name: Some(name?),
            copied: None,
        }))
    }

    fn apply_output(&mut self, status: OutputStatus) -> OutputStatus {
        for item in &mut self.recent {
            status.apply(item);
        }
        status
    }

    pub(crate) fn replace_version(&mut self, version: &Arc<Image>, saved: &Saved) {
        if let Some(slot) = self.recent.iter_mut().find(|item| Arc::ptr_eq(&item.image, version)) {
            *slot = saved.clone();
        }
    }

    pub(crate) fn remember(&mut self, saved: &Saved) {
        if !self.update(saved) {
            self.recent.insert(0, saved.clone());
            self.recent.truncate(5);
        }
    }
}

/// A single capture in display orientation, taken before opening the overlay.
pub(crate) struct FrozenOutput {
    preview: Arc<RenderImage>,
    width: u32,
    height: u32,
    logical_size: (f64, f64),
}

impl FrozenOutput {
    /// Reads the display `target` names.
    pub(crate) fn capture(target: &Target) -> Result<Self> {
        let captured =
            crowbar_actions::screencopy::capture_output(&target.output).context("Could not capture the display")?;
        Self::from_target(target, captured.width, captured.height, captured.bgra)
    }

    pub(crate) fn from_target(target: &Target, width: u32, height: u32, bgra: Vec<u8>) -> Result<Self> {
        let preview = crowbar_ui::render_image_from_bgra(width, height, bgra).context("Empty display")?;
        Self::from_bgra(preview, (f64::from(target.width), f64::from(target.height))).context("Empty display")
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
                preview,
                width,
                height,
                logical_size,
            },
        )
    }

    pub(crate) fn preview(&self) -> &Arc<RenderImage> {
        &self.preview
    }

    fn native(&self, position: (f64, f64)) -> (f64, f64) {
        let axis = |logical: f64, extent: f64, pixels: u32| {
            let scaled = logical * f64::from(pixels) / extent;
            let nearest = scaled.round();
            if (scaled - nearest).abs() <= 4. * f64::EPSILON * f64::from(pixels) {
                nearest
            } else {
                scaled
            }
        };
        (
            axis(position.0, self.logical_size.0, self.width),
            axis(position.1, self.logical_size.1, self.height),
        )
    }

    pub(crate) fn pixel_at(&self, position: (f64, f64)) -> (u32, u32) {
        let (x, y) = self.native(position);
        ((x as u32).min(self.width - 1), (y as u32).min(self.height - 1))
    }

    pub(crate) fn pixel_size(&self) -> (f64, f64) {
        (
            self.logical_size.0 / f64::from(self.width),
            self.logical_size.1 / f64::from(self.height),
        )
    }

    pub(crate) fn nudge(&self, position: (f64, f64), delta: (i32, i32), edge: bool) -> (f64, f64) {
        let (x, y) = self.native(position);
        let unit = self.pixel_size();
        let move_axis = |at: f64, step: i32, pixels: u32| {
            if edge {
                (at + f64::from(step)).clamp(0., f64::from(pixels))
            } else {
                f64::from((at as u32).min(pixels - 1).saturating_add_signed(step).min(pixels - 1))
            }
        };
        (
            move_axis(x, delta.0, self.width) * unit.0,
            move_axis(y, delta.1, self.height) * unit.1,
        )
    }

    pub(crate) fn rgb(&self, (x, y): (u32, u32)) -> Option<u32> {
        if x >= self.width || y >= self.height {
            return None;
        }
        let offset = (y as usize * self.width as usize + x as usize) * 4;
        let bgra = self.preview.as_bytes(0)?.get(offset..offset + 4)?;
        Some(u32::from_be_bytes([0, bgra[2], bgra[1], bgra[0]]))
    }

    /// Shared by the live dimension label and final crop. Include partially
    /// selected edge pixels, but a click alone selects no region.
    pub(crate) fn pixel_rect(&self, selection: Selection) -> Option<PixelRect> {
        let (w, h) = (self.width, self.height);
        let (start, end) = match selection {
            Selection::Region { start, end } => (start, end),
            Selection::Window {
                top_left, bottom_right, ..
            } => (top_left, bottom_right),
            Selection::Display => {
                return Some(PixelRect {
                    x: 0,
                    y: 0,
                    width: w,
                    height: h,
                });
            }
        };
        Region {
            start: self.native(start),
            end: self.native(end),
        }
        .pixels((f64::from(w), f64::from(h)), (w, h))
    }

    pub(crate) fn pixels(&self, selection: Selection) -> Option<Arc<RgbaImage>> {
        let rect = self.pixel_rect(selection)?;
        let bgra = self.preview.as_bytes(0)?;
        let full_w = self.width as usize;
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

pub(crate) fn png(image: &RgbaImage) -> ImageResult<Vec<u8>> {
    let mut png = Vec::new();
    PngEncoder::new(&mut png).write_image(image.as_raw(), image.width(), image.height(), ExtendedColorType::Rgba8)?;
    Ok(png)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{GenericImageView, ImageFormat, Rgba};
    use proptest::prelude::*;

    fn sample_rgba() -> RgbaImage {
        RgbaImage::from_fn(12, 8, |x, y| Rgba([x as u8, y as u8, 42, 255]))
    }

    fn output() -> FrozenOutput {
        let frame = sample_rgba();
        let preview = crowbar_ui::render_image_from_rgba(frame.width(), frame.height(), frame.into_raw()).unwrap();
        FrozenOutput::from_bgra(preview, (8.0, 4.0)).unwrap()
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
            index: 0,
            top_left: (6.0, -1.0),
            bottom_right: (12.0, 2.0),
        });
        assert_eq!(crop.dimensions(), (3, 4));
        assert_eq!(crop.get_pixel(0, 0).0, [9, 0, 42, 255]);
        assert_eq!(crop.get_pixel(2, 3).0, [11, 3, 42, 255]);
    }

    #[test]
    fn display_preserves_every_pixel() {
        assert_eq!(decoded(Selection::Display), sample_rgba());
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

    proptest! {
        #[test]
        fn a_native_pixel_step_selects_exactly_one_pixel_at_every_scale(
            width in 1u32..=96,
            height in 1u32..=96,
            logical_w in 1u32..=160,
            logical_h in 1u32..=160,
            x in 0u32..=96,
            y in 0u32..=96,
            reversed in any::<bool>(),
        ) {
            let image = RgbaImage::from_fn(width, height, |x, y| Rgba([x as u8, y as u8, 7, 255]));
            let preview = crowbar_ui::render_image_from_rgba(width, height, image.into_raw()).unwrap();
            let frozen = FrozenOutput::from_bgra(preview, (f64::from(logical_w), f64::from(logical_h))).unwrap();
            let (x, y) = (x.min(width - 1), y.min(height - 1));
            let start = frozen.nudge((0., 0.), (x as i32, y as i32), false);
            let end = frozen.nudge(start, (1, 1), true);
            prop_assert_eq!(frozen.pixel_at(start), (x, y));
            prop_assert_eq!(frozen.rgb((x, y)), Some((x << 16) | (y << 8) | 7));
            let selected = if reversed { Selection::Region { start: end, end: start } } else { Selection::Region { start, end } };
            prop_assert_eq!(frozen.pixel_rect(selected), Some(PixelRect { x, y, width: 1, height: 1 }));
            prop_assert_eq!(frozen.pixel_at(frozen.nudge(end, (-1, -1), true)), (x, y));
        }

        #[test]
        fn bgra_crop_matches_rgba_reference_for_arbitrary_selections(
            width in 1u32..=24,
            height in 1u32..=24,
            logical_w in 1u32..=24,
            logical_h in 1u32..=24,
            x1 in -4.0f64..28.0,
            y1 in -4.0f64..28.0,
            x2 in -4.0f64..28.0,
            y2 in -4.0f64..28.0,
            seed in any::<u32>(),
        ) {
            let reference = RgbaImage::from_fn(width, height, |x, y| {
                let h = seed.wrapping_add(x.wrapping_mul(37) ^ y.wrapping_mul(131));
                Rgba([(h & 0xff) as u8, ((h >> 8) & 0xff) as u8, ((h >> 16) & 0xff) as u8, ((h >> 24) & 0xff) as u8])
            });
            let preview =
                crowbar_ui::render_image_from_rgba(width, height, reference.as_raw().clone()).unwrap();
            let frozen = FrozenOutput::from_bgra(preview, (f64::from(logical_w), f64::from(logical_h))).unwrap();
            let selection = Selection::Region {
                start: (x1, y1),
                end: (x2, y2),
            };
            match frozen.pixel_rect(selection) {
                Some(rect) => {
                    let expected = reference.view(rect.x, rect.y, rect.width, rect.height).to_image();
                    let actual = frozen.pixels(selection).unwrap();
                    prop_assert_eq!(&*actual, &expected);
                }
                None => {
                    prop_assert!(frozen.pixels(selection).is_none());
                }
            }
        }
    }
}
