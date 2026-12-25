// SPDX-License-Identifier: MIT

use crate::{SampleWallpaper, UiPalette as Palette};
use crowbar_theme::{style::SurfaceStyle, wallpaper::Source};
use gpui::{BoxShadow, Div, RenderImage, div, prelude::*, px, rgb, rgba};
use std::sync::Arc;

fn line(width: f32, height: f32, color: u32) -> Div {
    div().h(px(height)).w(px(width)).rounded_full().bg(rgb(color))
}

fn material(surface: Div, style: SurfaceStyle, scale: f32, outline: u32) -> Div {
    let scaled = |n: u8| px(f32::from(n) * scale / 2.);
    surface
        .rounded(scaled(style.corners))
        .border(scaled(style.frame_border))
        .border_color(rgb(outline))
        .when(style.shadow > 0, |d| {
            d.shadow(vec![
                BoxShadow::new(px(0.), px(scale), rgba(0x00000038).into()).blur_radius(scaled(style.shadow)),
            ])
        })
}

fn windows(p: Palette, scale: f32, style: SurfaceStyle) -> Div {
    let s = |n: f32| px(n * scale);
    let line = |width, color| line(width * scale, 2. * scale, color);
    let frame = |color, surface| {
        material(div(), style, scale, color)
            .rounded_b(px(0.))
            .absolute()
            .bg(rgb(surface))
            .flex()
            .flex_col()
            .gap(s(1. + f32::from(style.gap) / 2.))
            .px(s(5.))
            .pt(s(5. + f32::from(style.gap) / 2.))
            .pb(s(3.))
    };
    div()
        .relative()
        .size_full()
        .child(
            frame(p.line, p.surface_elevated)
                .left(s(10.))
                .bottom(s(40.))
                .w(s(56.))
                .h(s(38.))
                .child(line(25., p.text))
                .child(line(35., p.muted))
                .child(line(23., p.muted))
                .child(line(15., p.accent)),
        )
        .child(
            frame(p.focus, p.canvas)
                .left(s(22.))
                .bottom(s(17.))
                .w(s(78.))
                .h(s(42.))
                .flex_row()
                .items_center()
                .justify_around()
                .child(
                    div()
                        .text_color(rgb(p.text))
                        .text_size(s(16.))
                        .line_height(s(23.))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child("Aa"),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(s(4.))
                        .child(line(31., p.text))
                        .child(line(35., p.muted))
                        .child(line(23., p.muted))
                        .child(div().mt(s(1.)).w(s(19.)).h(s(6.)).rounded(s(2.)).bg(rgb(p.accent))),
                ),
        )
}

fn chrome(p: Palette, scale: f32, style: SurfaceStyle) -> Div {
    let s = |n: f32| px(n * scale);
    div()
        .absolute()
        .inset_0()
        .flex()
        .flex_col()
        .items_center()
        .justify_between()
        .child(
            div()
                .w_full()
                .flex()
                .items_center()
                .justify_between()
                .h(s(f32::from(style.bar_height) * 0.375))
                .px(s(6.))
                .rounded_t(px(7.))
                .bg(rgb(p.canvas))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(s(3.))
                        .children([p.accent, p.muted, p.muted].map(|c| div().size(s(3.)).rounded_full().bg(rgb(c)))),
                )
                .child(line(16. * scale, 2. * scale, p.text))
                .child(line(20. * scale, 2. * scale, p.muted)),
        )
        .child(
            material(div(), style, scale, p.line)
                .mb(s(3.))
                .flex()
                .items_center()
                .gap(s(1. + f32::from(style.gap) / 2.))
                .h(s(10.))
                .px(s(3.))
                .bg(rgb(p.canvas))
                .children(
                    [p.accent, p.text, p.muted, p.focus, p.text]
                        .map(|c| div().size(s(f32::from(style.dock_icon) / 4.)).rounded(s(1.)).bg(rgb(c))),
                ),
        )
}

/// A representative desktop containing only sample windows, a bar and a dock.
pub fn desktop_scene(image: Option<Arc<RenderImage>>, p: Palette, width: f32) -> Div {
    styled_desktop_scene(image, p, width, p.surface_style(Default::default()))
}

/// A sample desktop with resolved frame, bar and dock settings.
pub fn styled_desktop_scene(image: Option<Arc<RenderImage>>, p: Palette, width: f32, style: SurfaceStyle) -> Div {
    let wallpaper = SampleWallpaper {
        image: image.map(|image| (image, (16, 9))),
        ..SampleWallpaper::default()
    };
    wallpaper_desktop_scene(wallpaper, p, width, style)
}

/// A sample desktop over its wallpaper as the display shows it, tinted, dimmed and placed.
pub fn wallpaper_desktop_scene(wallpaper: SampleWallpaper, p: Palette, width: f32, style: SurfaceStyle) -> Div {
    let scale = width / 196.;
    div()
        .relative()
        .w(px(width))
        .h(px(width * 9. / 16.))
        .flex_shrink_0()
        .overflow_hidden()
        .bg(rgb(p.canvas))
        .rounded(px(8.))
        .border_1()
        .border_color(rgb(p.line))
        .child(wallpaper.layer((width - 2., width * 9. / 16. - 2.), 7.))
        .child(windows(p, scale, style))
        .child(chrome(p, scale, style))
}

/// A display title for bundled wallpaper slugs, preserving other filenames.
pub fn artwork_title(name: &str) -> String {
    let Some((stem, "webp" | "png")) = name.rsplit_once('.') else {
        return name.to_owned();
    };
    if !stem
        .split('-')
        .all(|word| !word.is_empty() && word.bytes().all(|b| b.is_ascii_lowercase()))
    {
        return name.to_owned();
    }
    let mut title = String::with_capacity(stem.len());
    for word in stem.split('-') {
        if !title.is_empty() {
            title.push(' ');
        }
        let mut chars = word.chars();
        if let Some(first) = chars.next() {
            title.push(first.to_ascii_uppercase());
            title.push_str(chars.as_str());
        }
    }
    title
}

/// The name of a wallpaper wherever it is shown: the title of a theme's artwork, or the filename as
/// words. A camera's filename stays as it is.
pub fn wallpaper_title(source: &Source) -> String {
    let file = source.file();
    let shown = artwork_title(file);
    if shown != file && !source.is_own() {
        return shown;
    }
    let stem = file.rsplit_once('.').map_or(file, |(stem, _)| stem);
    let slug = |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-';
    let words = stem.bytes().all(slug) && stem.bytes().any(|byte| byte.is_ascii_lowercase());
    if !words {
        return stem.to_owned();
    }
    let spaced = stem
        .split('-')
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let first = spaced.chars().next().map(|first| first.to_ascii_uppercase());
    first.into_iter().chain(spaced.chars().skip(1)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Sample(Palette);

    impl Render for Sample {
        fn render(&mut self, _: &mut gpui::Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
            let artwork = crate::render_image_from_rgba(1, 1, vec![45, 82, 140, 255]).unwrap();
            desktop_scene(Some(artwork), self.0, 196.)
        }
    }

    #[gpui::test]
    fn a_sample_window_shows_the_canvas_even_when_the_desktop_has_artwork(cx: &mut gpui::TestAppContext) {
        let palette = Palette {
            canvas: 0xf2e5bc,
            ..Palette::default()
        };
        let (_, cx) = cx.add_window_view(|_, _| Sample(palette));
        cx.run_until_parked();
        cx.update(|window, _| {
            let scale = window.scale_factor();
            assert!(window.painted_quads().iter().any(|q| {
                q.background.as_solid() == Some(rgb(palette.canvas).into())
                    && q.bounds.size.width >= px(75.).scale(scale)
                    && q.bounds.right() <= px(103.).scale(scale)
                    && q.bounds.size.height >= px(40.).scale(scale)
            }));
        });
    }

    struct StyledSample(crowbar_theme::style::StyleSettings);

    impl Render for StyledSample {
        fn render(&mut self, _: &mut gpui::Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
            let palette = Palette {
                canvas: 0,
                text: 0xffffff,
                muted: 0xeeeeee,
                focus: 0xfcfcfc,
                ..Palette::default()
            };
            styled_desktop_scene(None, palette, 392., palette.surface_style(self.0))
        }
    }

    #[gpui::test]
    fn the_scene_paints_the_window_edges_bar_and_dock_at_the_chosen_density(cx: &mut gpui::TestAppContext) {
        use crowbar_theme::style::{Density, Style, StyleSettings};

        let (sample, cx) = cx.add_window_view(|_, _| StyledSample(StyleSettings::default()));
        for (style, density, radius, border, bar, icon) in [
            (Style::Crowbar, Density::Compact, 8., 1., 15., 8.),
            (Style::Minimal, Density::Spacious, 4., 0., 21., 13.),
            (Style::Sharp, Density::Comfortable, 0., 2., 18., 10.),
            (Style::Soft, Density::Comfortable, 14., 0., 18., 10.),
        ] {
            sample.update(cx, |sample, cx| {
                sample.0.style = style;
                sample.0.density = density;
                cx.notify();
            });
            cx.run_until_parked();
            cx.update(|w, _| {
                let scale = w.scale_factor();
                let quads = w.painted_quads();
                for (width, height, fill) in [(156., 84., 0), (112., 76., Palette::default().surface_elevated)] {
                    let frame = quads
                        .iter()
                        .filter(|q| q.bounds.size == gpui::size(px(width), px(height)).scale(scale));
                    assert!(frame.clone().any(|q| q.background.as_solid() == Some(rgb(fill).into())));
                    assert_eq!(
                        frame.clone().map(|q| q.corner_radii.top_left.0).fold(0., f32::max),
                        radius * scale
                    );
                    for corners in frame.clone().map(|q| q.corner_radii) {
                        assert_eq!(corners.top_right, corners.top_left);
                        assert_eq!(corners.bottom_left, px(0.).scale(scale));
                        assert_eq!(corners.bottom_right, corners.bottom_left);
                    }
                    let outline = frame.filter(|q| q.border_color.a > 0.);
                    let weight = if radius == 0. {
                        outline
                            .map(|q| q.content_mask.bounds.size.width.0)
                            .reduce(f32::min)
                            .unwrap()
                    } else {
                        outline.map(|q| q.border_widths.left.0).fold(0., f32::max)
                    };
                    assert_eq!(weight, border * scale, "{style:?}");
                }
                let dock = quads
                    .iter()
                    .filter(|q| q.bounds.top() > px(190.).scale(scale) && q.bounds.size.height == px(20.).scale(scale));
                assert_eq!(
                    dock.map(|q| q.corner_radii.bottom_left.0).reduce(f32::max).unwrap(),
                    radius.min(10.) * scale
                );
                let top = quads
                    .iter()
                    .find(|q| {
                        q.bounds.size.width >= px(380.).scale(scale) && q.bounds.size.height == px(bar).scale(scale)
                    })
                    .unwrap();
                assert_eq!(top.background.as_solid(), Some(rgb(0).into()));
                assert_eq!(
                    quads
                        .iter()
                        .filter(|q| q.bounds.top() > px(190.).scale(scale)
                            && q.bounds.size == gpui::size(px(icon), px(icon)).scale(scale))
                        .map(|q| q.bounds.left().0.to_bits())
                        .collect::<std::collections::HashSet<_>>()
                        .len(),
                    5
                );
            });
        }
    }

    #[test]
    fn the_desktop_shows_artwork_titles_and_preserves_non_slug_names() {
        assert_eq!(artwork_title("blue-vent.webp"), "Blue Vent");
        assert_eq!(artwork_title("quiet-signal.png"), "Quiet Signal");
        for name in [
            "sunrise-2.webp",
            "An Island.png",
            "sample.v2.png",
            "图像.png",
            "My picture",
        ] {
            assert_eq!(artwork_title(name), name);
        }
    }

    #[test]
    fn titles_read_as_words_and_leave_other_names_alone() {
        for (source, expected) in [
            ("dusk/rain-delay.webp", "Rain Delay"),
            ("@generated/misty-coast-at-sunrise.png", "Misty coast at sunrise"),
            ("@added/IMG_2031.jpg", "IMG_2031"),
            ("@added/An Island.png", "An Island"),
            ("@generated/pines-2.png", "Pines 2"),
            ("@added/20240101.jpg", "20240101"),
            ("custom/sunrise-2.webp", "Sunrise 2"),
        ] {
            assert_eq!(wallpaper_title(&source.parse().unwrap()), expected);
        }
    }
}
