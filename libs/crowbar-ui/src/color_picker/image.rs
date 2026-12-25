// SPDX-License-Identifier: MIT

use super::state::{Part, Selection};
use crate::render_image_from_rgba;
use crowbar_theme::{
    editing::{ColorPlane, ContrastTargets, chroma_reach, oklch_to_rgb},
    from_rgb, mix, relative_luminance, rgb_components,
};
use gpui::{Bounds, Pixels, RenderImage, Window, fill, point, px, rgb, size};
use std::sync::Arc;

#[derive(PartialEq)]
struct PlaneKey {
    hue: u64,
    reach: f64,
    width: u16,
    height: u16,
    canvas: u32,
    targets: ContrastTargets,
}

impl PlaneKey {
    fn render(&self) -> Option<Arc<RenderImage>> {
        let mut plane = ColorPlane::for_display(
            self.width,
            self.height,
            f64::from_bits(self.hue),
            &self.targets,
            self.reach,
        );
        for (i, pixel) in plane.rgba.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let [r, g, b, _] = *pixel;
            let color = from_rgb(r, g, b);
            let value = if !plane.in_gamut[i] {
                mix(color, self.canvas, 0.62)
            } else if plane.boundary[i] {
                if relative_luminance(color) > 0.18 { 0 } else { 0xffffff }
            } else {
                continue;
            };
            let (r, g, b) = rgb_components(value);
            *pixel = [r, g, b, 255];
        }
        render_image_from_rgba(self.width.into(), self.height.into(), plane.rgba)
    }
}

fn hue_strip() -> Option<Arc<RenderImage>> {
    let mut pixels = Vec::with_capacity(361 * 4);
    for hue in 0..=360 {
        let (r, g, b) = rgb_components(oklch_to_rgb(0.72, 0.19, f64::from(hue)).rgb);
        pixels.extend_from_slice(&[r, g, b, 255]);
    }
    render_image_from_rgba(361, 54, pixels.repeat(54))
}

#[derive(Default)]
pub(super) struct Images {
    plane: Option<(PlaneKey, Arc<RenderImage>)>,
    strip: Option<Arc<RenderImage>>,
}

impl Images {
    fn plane(&mut self, key: PlaneKey, window: &mut Window) -> Option<Arc<RenderImage>> {
        if let Some((last, image)) = &self.plane
            && *last == key
        {
            return Some(image.clone());
        }
        let next = key.render()?;
        if let Some((_, stale)) = self.plane.replace((key, next.clone())) {
            let _ = window.drop_image(stale);
        }
        Some(next)
    }
}

impl super::ColorPicker {
    #[cfg(any(test, feature = "test-support"))]
    pub fn plane_for_test(&self) -> Option<Arc<RenderImage>> {
        self.0.images.borrow().plane.as_ref().map(|(_, image)| image.clone())
    }

    pub(super) fn paint(
        &self,
        part: Part,
        selection: Selection,
        targets: ContrastTargets,
        canvas: u32,
        bounds: Bounds<Pixels>,
        window: &mut Window,
    ) {
        let mut images = self.0.images.borrow_mut();
        let image = match part {
            Part::Plane => {
                let limit = if self.0.drag.get().is_some_and(|drag| drag.part == Part::Hue) {
                    size(320., 144.)
                } else {
                    size(720., 320.)
                };
                let pixels =
                    |axis: Pixels, max| (f32::from(axis) * window.scale_factor()).round().clamp(2., max) as u16;
                images.plane(
                    PlaneKey {
                        hue: selection.hue.to_bits(),
                        reach: chroma_reach(selection.hue),
                        width: pixels(bounds.size.width, limit.width),
                        height: pixels(bounds.size.height, limit.height),
                        canvas,
                        targets,
                    },
                    window,
                )
            }
            Part::Hue => {
                if images.strip.is_none() {
                    images.strip = hue_strip();
                }
                images.strip.clone()
            }
        };
        if let Some(image) = image {
            let _ = window.paint_image(bounds, bounds, px(4.).into(), image, 0, false);
        }
        let (x, y) = selection.position(part);
        let center = point(
            bounds.left() + bounds.size.width * x,
            bounds.top() + bounds.size.height * y,
        );
        let color = match part {
            Part::Plane => selection.rgb,
            Part::Hue => oklch_to_rgb(0.72, 0.19, selection.hue).rgb,
        };
        for (radius, ink) in [(6., 0), (5., 0xffffff), (3., color)] {
            let r = px(radius);
            let rect = Bounds::new(point(center.x - r, center.y - r), size(r * 2., r * 2.));
            window.paint_quad(fill(rect, rgb(ink)).corner_radii(r));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crowbar_theme::editing::{MAX_CHROMA, Vision};

    #[test]
    fn a_blue_interval_thinner_than_one_pixel_is_visible_between_muted_neighbors() {
        use crowbar_theme::editing::rgb_to_oklch;
        let [l, c, h] = rgb_to_oklch(0x0000ff);
        let key = PlaneKey {
            hue: h.to_bits(),
            reach: MAX_CHROMA,
            width: 401,
            height: 101,
            canvas: 0,
            targets: ContrastTargets::default(),
        };
        let image = key.render().unwrap();
        let pixels = image.as_bytes(0).unwrap().as_chunks::<4>().0;
        let width = usize::from(key.width);
        let plane = ColorPlane::render(key.width, key.height, h, &key.targets);
        for y in 56..=80 {
            let lightness = 1. - y as f64 / 100.;
            let blue = c * lightness / l;
            let x = (blue / MAX_CHROMA * (width - 1) as f64).round() as usize;
            let i = y * width + x;
            assert!(!plane.in_gamut[i]);
            let (_, _, b) = rgb_components(oklch_to_rgb(lightness, blue, h).rgb);
            assert_eq!(pixels[i][0], b, "row {y}");
            assert!(pixels[i - 1][0] < b && pixels[i + 1][0] < b);
        }
    }

    #[test]
    fn the_contrast_line_crosses_the_thin_blue_interval_on_the_passing_side() {
        use crowbar_theme::editing::rgb_to_oklch;
        let hue = rgb_to_oklch(0x0000ff)[2];
        let key = PlaneKey {
            hue: hue.to_bits(),
            reach: MAX_CHROMA,
            width: 401,
            height: 101,
            canvas: 0,
            targets: ContrastTargets::against([(0x808080, 4.5)], Vision::Standard),
        };
        let plane = ColorPlane::render(key.width, key.height, hue, &key.targets);
        let image = key.render().unwrap();
        let pixels = image.as_bytes(0).unwrap().as_chunks::<4>().0;
        let failing = 77 * 401 + 159;
        let passing = 78 * 401 + 152;
        assert!(!plane.in_gamut[failing] && !plane.in_gamut[passing]);
        assert!(!plane.passes[failing] && plane.passes[passing]);
        assert_ne!(pixels[failing], [255; 4]);
        assert_eq!(pixels[passing], [255; 4]);
    }

    #[test]
    fn the_strip_is_opaque_and_covers_the_rail_without_stretching_one_texel() {
        let image = hue_strip().unwrap();
        let pixels = image.as_bytes(0).unwrap();
        let row = &pixels[..361 * 4];
        assert!(pixels.len() >= row.len() * 18);
        assert!(pixels.chunks_exact(row.len()).all(|other| other == row));
        assert!(row.as_chunks::<4>().0.iter().all(|c| c[3] == 255));
    }

    #[gpui::test]
    fn the_cursor_reuses_the_plane_until_a_render_input_changes(cx: &mut gpui::TestAppContext) {
        let cx = cx.add_empty_window();
        cx.update(|w, _| {
            let mut images = Images::default();
            let plane = |hue: f64, width, canvas, vision| PlaneKey {
                hue: hue.to_bits(),
                reach: MAX_CHROMA,
                width,
                height: 64,
                canvas,
                targets: ContrastTargets::against([(0xfefefe, 4.5)], vision),
            };
            let first = images.plane(plane(35., 160, 0, Vision::Standard), w).unwrap();
            let same = images.plane(plane(35., 160, 0, Vision::Standard), w).unwrap();
            assert!(Arc::ptr_eq(&first, &same));
            let mut prev = first;
            for key in [
                plane(36., 160, 0, Vision::Standard),
                plane(36., 161, 0, Vision::Standard),
                plane(36., 161, 0x101010, Vision::Standard),
                plane(36., 161, 0x101010, Vision::Protanopia),
            ] {
                let next = images.plane(key, w).unwrap();
                assert!(!Arc::ptr_eq(&next, &prev));
                prev = next;
            }
        });
    }
}
