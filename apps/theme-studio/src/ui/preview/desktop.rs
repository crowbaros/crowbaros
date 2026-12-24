// SPDX-License-Identifier: MIT

use super::Stage;
use crowbar_ui::{ButtonVariant, Icon, button};
use gpui::{prelude::*, *};
use std::sync::Arc;

const DESIGNED: f32 = 720.;

fn bar(stage: &Stage, k: f32) -> Div {
    let p = stage.p;
    let text = p.interface.px(12.) * k;
    let side = || div().flex_1().flex().items_center().gap(px(8. * k));
    div()
        .absolute()
        .top_0()
        .left_0()
        .right_0()
        .h(px(f32::from(stage.style.bar_height) * k).max(text * 1.4))
        .px(px(8. * k))
        .flex()
        .items_center()
        .bg(rgb(p.canvas))
        .text_size(text)
        .child(
            side()
                .child(
                    div()
                        .px(px(6. * k))
                        .rounded(px(4. * k))
                        .bg(rgb(p.accent))
                        .text_color(rgb(p.on_accent))
                        .child("1"),
                )
                .child(div().text_color(rgb(p.muted)).child("2"))
                .child(div().text_color(rgb(p.muted)).child("3")),
        )
        .child(div().flex_none().child("Thu, May 14 · 9:41 AM"))
        .child(
            side()
                .justify_end()
                .children([Icon::Wifi, Icon::Volume, Icon::Power].map(|icon| p.icon(icon, p.text, 14. * k))),
        )
}

fn dock(stage: &Stage, k: f32) -> Div {
    let p = stage.p;
    let size = f32::from(stage.style.dock_icon) * k * 1.15;
    let radius = f32::from(stage.style.corners).min(10.) * k;
    let apps = [
        (Icon::Apps, p.text, false),
        (Icon::Folder, p.icons.folder, true),
        (Icon::Browser, p.text, true),
        (Icon::Terminal, p.text, false),
        (Icon::Pencil, p.text, false),
        (Icon::Image, p.text, false),
    ];
    div()
        .absolute()
        .bottom(px(8. * k))
        .left_0()
        .right_0()
        .flex()
        .justify_center()
        .child(
            div()
                .flex()
                .gap(px((8. + f32::from(stage.style.gap)) * k))
                .px(px(12. * k))
                .pt(px(7. * k))
                .pb(px(4. * k))
                .rounded(px(radius))
                .bg(rgb(p.canvas))
                .border(px(f32::from(stage.style.frame_border)))
                .border_color(rgb(p.line))
                .children(apps.map(|(icon, ink, running)| {
                    div()
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(px(3. * k))
                        .child(p.icon(icon, ink, size))
                        .child(
                            div()
                                .size(px(3. * k))
                                .rounded_full()
                                .when(running, |d| d.bg(rgb(p.accent))),
                        )
                })),
        )
}

fn files(stage: &Stage, k: f32) -> Div {
    let p = stage.p;
    let row = |icon, ink, name: &'static str, detail: &'static str, selected: bool| {
        div()
            .flex()
            .items_center()
            .gap(px(8. * k))
            .h(px(28. * k))
            .px(px(8. * k))
            .rounded(px(6. * k))
            .when(selected, |d| d.bg(rgba(p.selection_bg())))
            .child(p.icon(icon, ink, 15. * k).flex_none())
            .child(div().flex_1().min_w_0().truncate().child(name))
            .child(div().flex_none().text_color(rgb(p.muted)).child(detail))
    };
    let place = |icon, name: &'static str, open: bool| {
        div()
            .flex()
            .items_center()
            .gap(px(8. * k))
            .h(px(26. * k))
            .px(px(8. * k))
            .rounded(px(6. * k))
            .when(open, |d| d.bg(rgb(p.accent)).text_color(rgb(p.on_accent)))
            .child(
                p.icon(icon, if open { p.on_accent } else { p.text }, 14. * k)
                    .flex_none(),
            )
            .child(div().truncate().child(name))
    };
    stage
        .frame(true, p.canvas)
        .size_full()
        .child(stage.titlebar(Icon::Folder, "Harbor survey", true, k))
        .child(
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .text_size(p.interface.px(12.) * k)
                .child(
                    div()
                        .w(px(124. * k))
                        .flex_none()
                        .flex()
                        .flex_col()
                        .gap(px(2. * k))
                        .p(px(8. * k))
                        .bg(rgb(p.surface))
                        .child(place(Icon::Drive, "Home", false))
                        .child(place(Icon::Documents, "Documents", true))
                        .child(place(Icon::Pictures, "Pictures", false))
                        .child(place(Icon::Downloads, "Downloads", false))
                        .child(place(Icon::Trash, "Trash", false)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(2. * k))
                        .p(px(8. * k))
                        .child(row(Icon::Folder, p.icons.folder, "Charts", "12 items", false))
                        .child(row(Icon::Folder, p.icons.folder, "Photographs", "214 items", false))
                        .child(row(Icon::FileText, p.muted, "Field notes.md", "Today", true))
                        .child(row(Icon::FileCode, p.muted, "tides.rs", "Yesterday", false))
                        .child(row(Icon::Image, p.muted, "Breakwater.webp", "May 9", false))
                        .child(row(Icon::Archive, p.muted, "2025 season.zip", "Jan 3", false)),
                ),
        )
}

fn dialog(stage: &Stage, k: f32, w: &Window) -> Div {
    let p = stage.p;
    let action = |id: &'static str, label: &'static str, variant| {
        button(id, None, label, p, w, variant, true)
            .role(Role::Image)
            .aria_label(format!("Sample button, {label}"))
            .h(px(30. * k))
            .px(px(14. * k))
            .rounded(px(8. * k))
            .text_size(p.interface.px(12.) * k)
    };
    stage
        .frame(false, p.surface_elevated)
        .w(px(270. * k))
        .p(px(16. * k))
        .gap(px(6. * k))
        .child(
            div()
                .text_size(p.interface.px(14.) * k)
                .font_weight(p.interface.emphasis())
                .child("Save changes to “Field notes”?"),
        )
        .child(
            div()
                .text_size(p.interface.px(12.) * k)
                .text_color(rgb(p.muted))
                .child("You edited it 4 minutes ago."),
        )
        .child(
            div()
                .mt(px(8. * k))
                .flex()
                .justify_end()
                .gap(px(8. * k))
                .child(action("sample-cancel", "Cancel", ButtonVariant::Secondary))
                .child(action("sample-save", "Save", ButtonVariant::Primary)),
        )
}

pub(super) fn view(stage: &Stage, image: Option<Arc<RenderImage>>, width: f32, w: &Window) -> Div {
    let p = stage.p;
    let k = (width / DESIGNED).clamp(0.55, 1.25);
    let wide = width >= 520.;
    div()
        .relative()
        .size_full()
        .overflow_hidden()
        .rounded(px(9.))
        .bg(rgb(p.canvas))
        .text_color(rgb(p.text))
        .children(image.map(|image| {
            img(image)
                .absolute()
                .inset_0()
                .size_full()
                .rounded(px(9.))
                .object_fit(ObjectFit::Cover)
        }))
        .child(
            div()
                .absolute()
                .top(px(f32::from(stage.style.bar_height) * k))
                .bottom(px(52. * k))
                .left_0()
                .right_0()
                .child(
                    div()
                        .absolute()
                        .top(relative(0.09))
                        .left(relative(0.06))
                        .w(relative(if wide { 0.66 } else { 0.8 }))
                        .max_w(px(640. * k))
                        .h(relative(0.62))
                        .max_h(px(320. * k))
                        .child(files(stage, k)),
                )
                .child(
                    div()
                        .absolute()
                        .bottom(relative(0.05))
                        .right(relative(0.06))
                        .child(dialog(stage, k, w)),
                ),
        )
        .child(bar(stage, k))
        .child(dock(stage, k))
}
