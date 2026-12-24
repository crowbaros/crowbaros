// SPDX-License-Identifier: MIT

use super::Stage;
use crowbar_ui::{ButtonVariant, Icon, UiPalette, button, toggle_pill};
use gpui::{prelude::*, *};

fn sample(
    p: UiPalette,
    id: &'static str,
    label: &'static str,
    variant: ButtonVariant,
    enabled: bool,
    w: &Window,
) -> Stateful<Div> {
    button(id, None, label, p, w, variant, enabled)
        .role(Role::Image)
        .aria_label(format!("Sample button, {label}"))
        .h(p.grow(32.))
        .rounded(px(8.))
        .px(px(12.))
        .flex_none()
}

fn note(p: UiPalette, text: &'static str) -> Div {
    div()
        .text_size(p.interface.px(12.))
        .text_color(rgb(p.muted))
        .child(text)
}

fn settings(stage: &Stage, brief: bool, w: &Window) -> Div {
    let p = stage.p;
    let row = |label: &'static str, detail: &'static str, on: bool| {
        div()
            .flex()
            .items_center()
            .gap(px(12.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(div().truncate().child(label))
                    .child(note(p, detail).truncate()),
            )
            .child(toggle_pill(on, p))
    };
    let choice = |icon, label: &'static str, selected: bool, focused: bool| {
        div()
            .flex()
            .items_center()
            .gap(px(10.))
            .h(p.grow(32.))
            .px(px(8.))
            .rounded(px(8.))
            .border_2()
            .border_color(transparent_black())
            .when(selected, |d| d.bg(rgba(p.selection_bg())))
            .when(focused, |d| d.border_dashed().border_color(rgb(p.focus)))
            .child(p.icon(icon, p.text, 16.).flex_none())
            .child(div().flex_1().min_w_0().truncate().child(label))
            .when(selected, |d| d.child(p.icon(Icon::Check, p.focus, 16.).flex_none()))
    };
    let state = |icon, ink, text: &'static str| {
        div()
            .flex()
            .items_center()
            .gap(px(6.))
            .text_color(rgb(ink))
            .child(p.icon(icon, ink, 15.).flex_none())
            .child(text)
    };
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(16.))
        .p(px(16.))
        .rounded(px(12.))
        .bg(rgb(p.canvas))
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap(px(8.))
                .child(sample(p, "sample-primary", "Save", ButtonVariant::Primary, true, w))
                .child(sample(
                    p,
                    "sample-secondary",
                    "Preview",
                    ButtonVariant::Secondary,
                    true,
                    w,
                ))
                .child(sample(p, "sample-danger", "Delete", ButtonVariant::Danger, true, w))
                .when(!brief, |d| {
                    d.child(sample(
                        p,
                        "sample-disabled",
                        "Restore",
                        ButtonVariant::Secondary,
                        false,
                        w,
                    ))
                }),
        )
        .when(!brief, |d| {
            d.child(
                div()
                    .flex()
                    .items_center()
                    .h(p.grow(36.))
                    .px(px(12.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(rgb(p.line))
                    .child(note(p, "Search settings").text_size(p.interface.px(13.))),
            )
        })
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(10.))
                .child(row("Night light", "Warmer colors after sunset", true))
                .when(!brief, |d| {
                    d.child(row("Desktop sound", "Play a sound for notifications", false))
                }),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .p(px(4.))
                .rounded(px(10.))
                .bg(rgb(p.surface))
                .child(choice(Icon::Display, "Built-in display", true, false))
                .child(choice(Icon::Volume, "Headphones", false, true))
                .when(!brief, |d| d.child(choice(Icon::Bluetooth, "Keyboard", false, false))),
        )
        .when(!brief, |d| {
            d.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(div().flex().justify_between().child("Backing up").child(note(p, "64%")))
                    .child(
                        div()
                            .h(px(4.))
                            .w_full()
                            .rounded_full()
                            .bg(rgb(p.line))
                            .child(div().h_full().w(relative(0.64)).rounded_full().bg(rgb(p.accent))),
                    ),
            )
        })
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap_x(px(16.))
                .gap_y(px(4.))
                .text_size(p.interface.px(12.))
                .child(state(Icon::Check, p.success, "Up to date"))
                .child(state(Icon::Info, p.warning, "Low battery"))
                .child(state(Icon::Close, p.danger, "Disk full")),
        )
}

fn agent(stage: &Stage) -> Div {
    let p = stage.p;
    let said = |text: &'static str| {
        div().flex().justify_end().child(
            div()
                .max_w(relative(0.86))
                .px(px(14.))
                .py(px(8.))
                .rounded(px(14.))
                .rounded_br(px(4.))
                .bg(rgb(p.surface_elevated))
                .child(text),
        )
    };
    let act = |icon, text: &'static str, code: &'static str| {
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .text_size(p.interface.px(12.))
            .text_color(rgb(p.muted))
            .child(p.icon(icon, p.muted, 15.).flex_none())
            .child(div().flex_none().child(text))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .font(p.mono.font())
                    .text_color(rgb(p.text))
                    .child(code),
            )
    };
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(14.))
        .p(px(16.))
        .rounded(px(12.))
        .bg(rgb(p.surface))
        .border_1()
        .border_color(rgb(stage.agent))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(div().size(px(8.)).rounded_full().bg(rgb(stage.agent)))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .font_weight(p.interface.emphasis())
                        .child("Plan the harbor survey"),
                )
                .child(p.icon(Icon::More, p.muted, 16.).flex_none()),
        )
        .child(said("Which day has the calmest water?"))
        .child(act(Icon::Search, "Searched", "tides.csv"))
        .child(act(Icon::Terminal, "Ran", "cargo run -- slack --week 20"))
        .child(
            div()
                .line_height(p.interface.line(21.))
                .child("Thursday. Slack water is at 9:41 AM and the wind stays under 8 knots until noon."),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .text_size(p.interface.px(12.))
                .text_color(rgb(p.focus))
                .child(div().size(px(6.)).rounded_full().bg(rgb(p.focus)))
                .child("Working · 12s"),
        )
        .child(div().flex_1())
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .p(px(10.))
                .rounded(px(12.))
                .bg(rgb(p.canvas))
                .border_1()
                .border_color(rgb(p.line))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(rgb(p.muted))
                        .child("Ask the Agent"),
                )
                .child(
                    div()
                        .size(px(28.))
                        .flex_none()
                        .rounded_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(rgb(p.accent))
                        .child(p.icon(Icon::ArrowUp, p.on_accent, 16.)),
                ),
        )
}

pub(super) fn view(stage: &Stage, width: f32, w: &Window) -> Stateful<Div> {
    let p = stage.p;
    let side = p.text_size().grow(620.) <= width;
    div()
        .id("sample-controls")
        .size_full()
        .rounded(px(9.))
        .overflow_y_scroll()
        .p(px(if width < 420. { 8. } else { 16. }))
        .flex()
        .gap(px(if width < 420. { 8. } else { 16. }))
        .when(!side, Styled::flex_col)
        .when(side, Styled::justify_center)
        .bg(rgb(p.surface_elevated))
        .text_color(rgb(p.text))
        .text_size(p.interface.px(13.))
        .child(settings(stage, !side, w).map(|d| if side { d.max_w(px(560.)) } else { d.flex_none() }))
        .child(agent(stage).map(|d| if side { d.max_w(px(560.)) } else { d.flex_none() }))
}
