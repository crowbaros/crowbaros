// SPDX-License-Identifier: MIT

use super::{Palette, pictures::Thumbnail};
use gpui::{Div, ObjectFit, Role, div, img, prelude::*, px, rgb};

fn line(width: f32, color: u32) -> Div {
    div().h(px(3.)).w(px(width)).rounded_full().bg(rgb(color))
}

fn windows(p: Palette) -> Div {
    let frame = |color, surface| {
        div()
            .absolute()
            .border_1()
            .border_color(rgb(color))
            .bg(rgb(surface))
            .rounded(px(4.))
    };
    div()
        .relative()
        .size_full()
        .child(
            frame(p.line, p.surface)
                .top(px(28.))
                .left(px(26.))
                .w(px(78.))
                .h(px(48.))
                .flex()
                .flex_col()
                .gap_1()
                .p_2()
                .child(line(34., p.muted))
                .child(line(48., p.text))
                .child(line(20., p.accent)),
        )
        .child(
            frame(p.focus, p.surface_elevated)
                .top(px(39.))
                .right(px(26.))
                .w(px(86.))
                .h(px(50.))
                .flex()
                .flex_col()
                .gap_1()
                .p_2()
                .child(
                    div()
                        .flex()
                        .justify_between()
                        .items_center()
                        .child(line(35., p.text))
                        .child(div().size(px(5.)).rounded_full().bg(rgb(p.focus))),
                )
                .child(line(56., p.muted))
                .child(line(44., p.muted))
                .child(div().mt_1().w(px(23.)).h(px(7.)).rounded(px(2.)).bg(rgb(p.accent))),
        )
}

fn chrome(p: Palette) -> Div {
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
                .h(px(12.))
                .px_2()
                .bg(rgb(p.surface))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .children([p.accent, p.muted, p.muted].map(|c| div().size(px(4.)).rounded_full().bg(rgb(c)))),
                )
                .child(line(19., p.text))
                .child(line(26., p.muted)),
        )
        .child(
            div()
                .mb_1()
                .flex()
                .items_center()
                .gap_1()
                .h(px(12.))
                .px_1()
                .rounded(px(4.))
                .bg(rgb(p.surface))
                .children(
                    [p.accent, p.text, p.muted, p.focus, p.text].map(|c| div().size(px(6.)).rounded(px(2.)).bg(rgb(c))),
                ),
        )
}

pub(super) fn preview(title: &str, label: &str, image: Option<&Thumbnail>, p: Palette) -> gpui::Stateful<Div> {
    div()
        .id("desktop-preview")
        .role(Role::Status)
        .aria_label(format!("Desktop preview: {title} · {label}"))
        .relative()
        .w(px(196.))
        .h(px(116.))
        .flex_shrink_0()
        .overflow_hidden()
        .bg(rgb(p.canvas))
        .rounded(px(9.))
        .border_1()
        .border_color(rgb(p.line))
        .when_some(image, |d, tile| {
            d.child(
                img(tile.image.clone())
                    .absolute()
                    .inset_0()
                    .size_full()
                    .object_fit(ObjectFit::Cover),
            )
        })
        .child(windows(p))
        .child(chrome(p))
}
