// SPDX-License-Identifier: MIT

use crate::UiPalette as Palette;
use gpui::{Div, ObjectFit, RenderImage, div, img, prelude::*, px, rgb};
use std::sync::Arc;

fn line(width: f32, height: f32, color: u32) -> Div {
    div().h(px(height)).w(px(width)).rounded_full().bg(rgb(color))
}

fn windows(p: Palette, scale: f32) -> Div {
    let s = |n: f32| px(n * scale);
    let line = |width, color| line(width * scale, 2. * scale, color);
    let frame = |color, surface| {
        div()
            .absolute()
            .border_1()
            .border_color(rgb(color))
            .bg(rgb(surface))
            .rounded(s(3.))
            .flex()
            .flex_col()
            .gap(s(3.))
            .p(s(5.))
    };
    div()
        .relative()
        .size_full()
        .child(
            frame(p.line, p.surface_elevated)
                .left(s(14.))
                .bottom(s(33.))
                .w(s(68.))
                .h(s(41.))
                .child(line(25., p.text))
                .child(line(35., p.muted))
                .child(line(23., p.muted))
                .child(line(15., p.accent)),
        )
        .child(
            frame(p.focus, p.canvas)
                .left(s(50.))
                .bottom(s(18.))
                .w(s(84.))
                .h(s(45.))
                .flex_row()
                .items_center()
                .justify_around()
                .child(
                    div()
                        .text_color(rgb(p.text))
                        .text_size(s(18.))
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

fn chrome(p: Palette, scale: f32) -> Div {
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
                .h(s(9.))
                .px(s(6.))
                .bg(rgb(p.surface))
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
            div()
                .mb(s(3.))
                .flex()
                .items_center()
                .gap(s(3.))
                .h(s(10.))
                .px(s(3.))
                .rounded(s(4.))
                .bg(rgb(p.surface))
                .children(
                    [p.accent, p.text, p.muted, p.focus, p.text].map(|c| div().size(s(5.)).rounded(s(1.)).bg(rgb(c))),
                ),
        )
}

/// A representative desktop containing only sample windows, a bar and a dock.
pub fn desktop_scene(image: Option<Arc<RenderImage>>, p: Palette, width: f32) -> Div {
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
        .when_some(image, |d, picture| {
            d.child(
                img(picture)
                    .absolute()
                    .inset_0()
                    .size_full()
                    .rounded(px(7.))
                    .object_fit(ObjectFit::Cover),
            )
        })
        .child(windows(p, scale))
        .child(chrome(p, scale))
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
                    && q.bounds.size.width < px(130.).scale(scale)
                    && q.bounds.size.height >= px(40.).scale(scale)
            }));
        });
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
}
