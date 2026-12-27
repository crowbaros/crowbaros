// SPDX-License-Identifier: MIT
//! Draws a wallpaper the same way on the desktop, in a sample of it and in a preview.

use crowbar_theme::{
    ActiveTheme, rgb_components,
    wallpaper::{Fit, Ground, Placement, Veil},
};
use gpui::{
    Background, Bounds, ContentMask, Corners, Div, ObjectFit, Pixels, RenderImage, Rgba, canvas, div, img,
    linear_color_stop, linear_gradient, point, prelude::*, px, rgb, size,
};
use std::sync::Arc;

const SMALLEST: u32 = 16;
const ENLARGED: u32 = 256;

/// Convert the RGBA pixels of a wallpaper for drawing. A picture with an edge of a few pixels is
/// enlarged first, because stretching it would blend it with whatever lies beside it in memory.
pub fn render_wallpaper(width: u32, height: u32, rgba: Vec<u8>) -> Option<Arc<RenderImage>> {
    let least = width.min(height);
    if least == 0 || least >= SMALLEST || rgba.len() != width as usize * height as usize * 4 {
        return crate::render_image_from_rgba(width, height, rgba);
    }
    let times = (ENLARGED / least).min(4096 / width.max(height)).max(1) as usize;
    let mut larger = Vec::with_capacity(rgba.len() * times * times);
    for row in rgba.chunks_exact(width as usize * 4) {
        let row: Vec<u8> = row
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|pixel| pixel.repeat(times))
            .collect();
        for _ in 0..times {
            larger.extend_from_slice(&row);
        }
    }
    crate::render_image_from_rgba(width * times as u32, height * times as u32, larger)
}

/// The fill of a wallpaper without a picture.
pub fn ground_fill(ground: Ground) -> Background {
    part_of_ground(ground, 0., 1.)
}

fn part_of_ground(ground: Ground, from: f32, to: f32) -> Background {
    if ground.top == ground.bottom {
        return rgb(ground.top.rgb()).into();
    }
    let (top, bottom) = (rgb(ground.top.rgb()), rgb(ground.bottom.rgb()));
    let at = |place: f32| {
        let between = |one: f32, other: f32| one + (other - one) * place;
        Rgba {
            r: between(top.r, bottom.r),
            g: between(top.g, bottom.g),
            b: between(top.b, bottom.b),
            a: 1.,
        }
    };
    linear_gradient(180., linear_color_stop(at(from), 0.), linear_color_stop(at(to), 1.))
}

/// The layer over a wallpaper that tints and dims it.
pub fn veil_layer(veil: Veil) -> Div {
    let (r, g, b) = rgb_components(veil.color.rgb());
    let channel = |value: u8| f32::from(value) / 255.;
    div().absolute().inset_0().bg(Rgba {
        r: channel(r),
        g: channel(g),
        b: channel(b),
        a: veil.opacity,
    })
}

fn spill(image: &RenderImage, at: Placement) -> (f32, f32) {
    let texels = image.size(0);
    let spill = |length: f32, texels: f32| {
        if length > texels && texels > 1. {
            length / (texels - 1.) / 2.
        } else {
            0.
        }
    };
    (
        spill(at.width, texels.width.0 as f32),
        spill(at.height, texels.height.0 as f32),
    )
}

/// A picture laid over an area that stands for a display. `picture` and `display` are in the
/// display's pixels, and `area` is the size it is drawn at.
pub fn placed_picture(
    image: Arc<RenderImage>,
    picture: (u32, u32),
    fit: Fit,
    display: (f32, f32),
    area: (f32, f32),
) -> Div {
    let at = fit.place((picture.0 as f32, picture.1 as f32), display);
    let scale = (area.0 / display.0, area.1 / display.1);
    let at = Placement {
        x: at.x * scale.0,
        y: at.y * scale.1,
        width: at.width * scale.0,
        height: at.height * scale.1,
    };
    let (beside, above) = spill(&image, at);
    div()
        .debug_selector(|| "Placed picture".into())
        .absolute()
        .left(px(at.x))
        .top(px(at.y))
        .w(px(at.width))
        .h(px(at.height))
        .overflow_hidden()
        .child(
            img(image)
                .absolute()
                .left(px(-beside))
                .top(px(-above))
                .w(px(at.width + 2. * beside))
                .h(px(at.height + 2. * above))
                .object_fit(ObjectFit::Fill),
        )
}

/// The wallpaper of a sample desktop.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SampleWallpaper {
    /// The picture as it is drawn, with its real size in pixels. None until it is ready.
    pub image: Option<(Arc<RenderImage>, (u32, u32))>,
    pub ground: Option<Ground>,
    pub fit: Fit,
    pub veil: Option<Veil>,
    /// The width of the display the sample stands for, in its own pixels.
    pub display: Option<f32>,
    /// The opacity of a picture that is still fading in, or none once it is fully there.
    pub arriving: Option<f32>,
}

impl SampleWallpaper {
    /// What a desktop shows, with its picture once that is ready.
    pub fn of(active: &ActiveTheme, image: Option<(Arc<RenderImage>, (u32, u32))>) -> Self {
        Self {
            image,
            ground: active.ground(),
            fit: active.wallpaper.adjustments.fit,
            veil: active.veil(),
            display: None,
            arriving: None,
        }
    }

    pub(crate) fn across(&self) -> f32 {
        self.display.unwrap_or(1920.)
    }

    /// The layer that covers an area of a sample, with the corners rounded by `corner`.
    pub fn layer(self, area: (f32, f32), corner: f32) -> Div {
        let across = self.across();
        let display = (across, across * area.1 / area.0);
        let mut layer = div().absolute().inset_0().overflow_hidden().rounded(px(corner));
        if let Some(ground) = self.ground {
            layer = layer.bg(ground_fill(ground));
        } else if let Some((image, picture)) = self.image {
            let opacity = self.arriving.unwrap_or(1.);
            layer = match self.fit {
                Fit::Fill if corner > 0. => layer.child(
                    img(image)
                        .debug_selector(|| "Sample picture".into())
                        .absolute()
                        .inset_0()
                        .size_full()
                        .rounded(px(corner))
                        .object_fit(ObjectFit::Cover)
                        .opacity(opacity),
                ),
                fit => layer.child(placed_picture(image, picture, fit, display, area).opacity(opacity)),
            };
        }
        layer.children(self.veil.map(|veil| veil_layer(veil).rounded(px(corner))))
    }

    /// The layer behind a piece of the desktop that has another shape than the display. It shows the
    /// middle of a 16:9 display that covers the area, as much of it as fits.
    pub fn piece(self, area: (f32, f32), corner: f32) -> Div {
        let whole = Fit::Fill.place((16., 9.), area);
        let across = self.across();
        let mut layer = div().absolute().inset_0().overflow_hidden().rounded(px(corner));
        if let Some(ground) = self.ground {
            let from = -whole.y / whole.height;
            layer = layer.bg(part_of_ground(ground, from, from + area.1 / whole.height));
        } else if let Some((image, picture)) = self.image {
            let at = place_on_piece(picture, self.fit, across, whole);
            layer = layer.child(part_of_picture(image, at, area, corner).opacity(self.arriving.unwrap_or(1.)));
        }
        layer.children(self.veil.map(|veil| veil_layer(veil).rounded(px(corner))))
    }
}

fn place_on_piece(picture: (u32, u32), fit: Fit, across: f32, whole: Placement) -> Placement {
    let scale = whole.width / across;
    let at = fit.place((picture.0 as f32, picture.1 as f32), (across, across * 9. / 16.));
    Placement {
        x: at.x * scale + whole.x,
        y: at.y * scale + whole.y,
        width: at.width * scale,
        height: at.height * scale,
    }
}

fn rounded_corners(at: Placement, area: (f32, f32), corner: f32) -> Corners<Pixels> {
    let (left, top) = (at.x <= 0., at.y <= 0.);
    let (right, bottom) = (at.x + at.width >= area.0, at.y + at.height >= area.1);
    let round = |reached: bool| px(if reached { corner } else { 0. });
    Corners {
        top_left: round(left && top),
        top_right: round(right && top),
        bottom_right: round(right && bottom),
        bottom_left: round(left && bottom),
    }
}

fn part_of_picture(image: Arc<RenderImage>, at: Placement, area: (f32, f32), corner: f32) -> Div {
    let (beside, above) = spill(&image, at);
    let corners = rounded_corners(at, area, corner);
    let paint = canvas(
        |_, _, _| (),
        move |piece, (), window, _| {
            let within = |x: f32, y: f32, width: f32, height: f32| Bounds {
                origin: piece.origin + point(px(x), px(y)),
                size: size(px(width), px(height)),
            };
            let bounds = within(at.x, at.y, at.width, at.height);
            let spilled = within(
                at.x - beside,
                at.y - above,
                at.width + 2. * beside,
                at.height + 2. * above,
            );
            window.with_content_mask(Some(ContentMask { bounds }), |window| {
                let _ = window.paint_image(piece, spilled, corners, image, 0, false);
            });
        },
    );
    div()
        .debug_selector(|| "Piece of the wallpaper".into())
        .absolute()
        .inset_0()
        .child(paint.size_full())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crowbar_theme::{builtin_themes, color::Rgb, wallpaper::Plain};
    use gpui::{Context, TestAppContext, Window};
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn a_piece_shows_what_the_same_part_of_the_display_shows(
            picture in (1_u32..6000, 1_u32..6000),
            fit in proptest::sample::select(Fit::ALL.to_vec()),
            across in 800_f32..5000.,
            area in (100_f32..2000., 100_f32..2000.),
        ) {
            let whole = Fit::Fill.place((16., 9.), area);
            let at = place_on_piece(picture, fit, across, whole);
            let near = |one: f32, other: f32| (one - other).abs() <= 0.01 * one.abs().max(other.abs()).max(10.);
            prop_assert!(near(at.x + at.width / 2., area.0 / 2.) && near(at.y + at.height / 2., area.1 / 2.));
            let display = (across, across * 9. / 16.);
            let there = fit.place((picture.0 as f32, picture.1 as f32), display);
            let shown = (at.width / whole.width, at.height / whole.height);
            prop_assert!(near(shown.0 * 1000., there.width / display.0 * 1000.), "{at:?} {there:?}");
            prop_assert!(near(shown.1 * 1000., there.height / display.1 * 1000.), "{at:?} {there:?}");
            if fit == Fit::Fill {
                prop_assert!(at.width >= area.0 - 0.1 && at.height >= area.1 - 0.1);
            }
        }
    }

    #[test]
    fn a_corner_of_a_piece_is_round_only_where_the_picture_reaches_it() {
        let place = |x, y, width, height| Placement { x, y, width, height };
        let area = (300., 400.);
        let corners = |at| {
            let Corners {
                top_left,
                top_right,
                bottom_right,
                bottom_left,
            } = rounded_corners(at, area, 10.);
            [top_left, top_right, bottom_right, bottom_left].map(f32::from)
        };
        assert_eq!(corners(place(-50., 0., 400., 400.)), [10.; 4]);
        assert_eq!(corners(place(-50., 60., 400., 280.)), [0.; 4]);
        assert_eq!(corners(place(80., -20., 140., 440.)), [0.; 4]);
        assert_eq!(corners(place(0., 0., 200., 400.)), [10., 0., 0., 10.]);
    }

    #[test]
    fn a_piece_of_a_gradient_starts_and_ends_between_its_colors() {
        let ground = |top, bottom| Ground {
            top: Rgb::from_color(top),
            bottom: Rgb::from_color(bottom),
        };
        let gray = |level: f32| Rgba {
            r: level,
            g: level,
            b: level,
            a: 1.,
        };
        let stops = |from, to| {
            let (from, to) = (linear_color_stop(gray(from), 0.), linear_color_stop(gray(to), 1.));
            linear_gradient(180., from, to)
        };
        let fading = ground(0x00_0000, 0xff_ffff);
        assert_eq!(part_of_ground(fading, 0.25, 0.75), stops(0.25, 0.75));
        assert_eq!(ground_fill(fading), stops(0., 1.));
        let solid = ground(0x12_3456, 0x12_3456);
        assert_eq!(part_of_ground(solid, 0.25, 0.75), ground_fill(solid));
    }

    #[test]
    fn a_tiny_picture_is_enlarged_without_changing_its_colors_or_shape() {
        let one = render_wallpaper(1, 1, vec![10, 20, 30, 255]).unwrap();
        assert_eq!(one.size(0).map(|edge| edge.0), gpui::size(256, 256));
        let (pixels, _) = one.as_bytes(0).unwrap().as_chunks::<4>();
        assert!(pixels.iter().all(|pixel| *pixel == [30, 20, 10, 255]));
        let two = render_wallpaper(2, 1, vec![1, 2, 3, 255, 7, 8, 9, 255]).unwrap();
        assert_eq!(two.size(0).map(|edge| edge.0), gpui::size(512, 256));
        let row = &two.as_bytes(0).unwrap()[..512 * 4];
        assert_eq!(
            (&row[..4], &row[255 * 4..256 * 4]),
            (&[3, 2, 1, 255][..], &[3, 2, 1, 255][..])
        );
        assert_eq!(
            (&row[256 * 4..257 * 4], &row[511 * 4..]),
            (&[9, 8, 7, 255][..], &[9, 8, 7, 255][..])
        );
        let thin = render_wallpaper(4000, 1, vec![0; 16_000]).unwrap();
        assert_eq!(thin.size(0).width.0, 4000);
        assert_eq!(render_wallpaper(16, 16, vec![0; 1024]).unwrap().size(0).width.0, 16);
        assert!(render_wallpaper(1, 1, vec![0; 3]).is_none());
        assert!(render_wallpaper(0, 1, Vec::new()).is_none());
    }

    struct Sample(SampleWallpaper, f32);

    impl Render for Sample {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .relative()
                .w(px(320.))
                .h(px(180.))
                .child(self.0.clone().layer((320., 180.), self.1))
        }
    }

    #[gpui::test]
    fn a_picture_of_any_shape_fills_the_sample_from_its_middle(cx: &mut TestAppContext) {
        for (width, height) in [(40, 60), (60, 20), (32, 18)] {
            let image = render_wallpaper(width, height, vec![90; (width * height * 4) as usize]).unwrap();
            let wallpaper = SampleWallpaper {
                image: Some((image, (width, height))),
                ..Default::default()
            };
            let (_, cx) = cx.add_window_view(|_, _| Sample(wallpaper, 6.));
            cx.run_until_parked();
            let shown = cx.debug_bounds("Sample picture").unwrap();
            assert_eq!(shown.size, gpui::size(px(320.), px(180.)), "{width}x{height}");
        }
    }

    #[gpui::test]
    fn a_plain_wallpaper_and_its_veil_cover_the_whole_sample(cx: &mut TestAppContext) {
        let theme = &builtin_themes()[0];
        let mut active = ActiveTheme::from_theme(theme, None);
        active.wallpaper.plain = Some(crowbar_theme::wallpaper::PlainWallpaper {
            kind: Plain::Gradient,
            kept: None,
        });
        active.wallpaper.adjustments.dim = crowbar_theme::wallpaper::Dim::new(40).unwrap();
        let ground = active.ground().unwrap();
        let (_, cx) = cx.add_window_view(|_, _| Sample(SampleWallpaper::of(&active, None), 0.));
        cx.run_until_parked();
        cx.update(|window, _| {
            let scale = window.scale_factor();
            let whole = gpui::size(px(320.), px(180.)).scale(scale);
            let quads = window.painted_quads();
            let layers: Vec<_> = quads.iter().filter(|quad| quad.bounds.size == whole).collect();
            assert!(layers.iter().any(|quad| quad.background == ground_fill(ground)));
            let dimmed = |quad: &&gpui::Quad| {
                quad.background
                    .as_solid()
                    .is_some_and(|fill| (fill.a - 0.4).abs() < 0.01)
            };
            assert_eq!(layers.iter().filter(|quad| dimmed(quad)).count(), 1);
        });
    }
}
