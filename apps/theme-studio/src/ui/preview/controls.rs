// SPDX-License-Identifier: MIT

use super::Stage;
use crowbar_theme::typography::TextSize;
use crowbar_ui::{ButtonVariant, Icon, UiPalette, button, toggle_pill};
use gpui::{prelude::*, *};
use std::sync::Arc;

const DESIGNED: f32 = 1300.;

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

fn card(stage: &Stage, ground: u32, edge: u32) -> Div {
    let p = stage.p;
    div()
        .w_full()
        .flex_none()
        .flex()
        .flex_col()
        .p(p.grow(16.))
        .rounded(px(12.))
        .bg(rgb(ground))
        .border_1()
        .border_color(rgb(edge))
        .shadow(vec![
            BoxShadow::new(px(0.), px(2.), rgba(0x0000_0038).into()).blur_radius(px(f32::from(stage.style.shadow))),
        ])
}

fn buttons(p: UiPalette, room: f32, w: &Window) -> Div {
    let samples = [
        ("sample-primary", "Save", ButtonVariant::Primary, true),
        ("sample-secondary", "Preview", ButtonVariant::Secondary, true),
        ("sample-danger", "Delete", ButtonVariant::Danger, true),
        ("sample-disabled", "Restore", ButtonVariant::Secondary, false),
    ]
    .map(|(id, label, variant, enabled)| sample(p, id, label, variant, enabled, w));
    let gap = px(8.);
    if room >= p.text_size().grow(330.) {
        return div().flex().gap(gap).children(samples);
    }
    let [save, preview, delete, restore] = samples.map(Styled::flex_1);
    div()
        .flex()
        .flex_col()
        .gap(gap)
        .child(div().flex().gap(gap).child(save).child(preview))
        .child(div().flex().gap(gap).child(delete).child(restore))
}

fn form(p: UiPalette, brief: bool, room: f32, w: &Window) -> Div {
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
    div()
        .flex()
        .flex_col()
        .gap(p.grow(16.))
        .child(buttons(p, room, w))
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
        .child(row("Night light", "Warmer colors after sunset", true))
        .when(!brief, |d| {
            d.child(row("Desktop sound", "Play a sound for notifications", false))
        })
}

fn choices(p: UiPalette) -> Div {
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
    div()
        .flex()
        .flex_col()
        .gap(px(2.))
        .p(px(4.))
        .rounded(px(10.))
        .bg(rgb(p.surface))
        .child(choice(Icon::Display, "Built-in display", true, false))
        .child(choice(Icon::Volume, "Headphones", false, true))
        .child(choice(Icon::Bluetooth, "Keyboard", false, false))
}

fn progress(p: UiPalette) -> Div {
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
        )
}

fn notices(stage: &Stage) -> Div {
    let p = stage.p;
    let notice = |icon, ink, title: &'static str, detail: &'static str| {
        div()
            .flex()
            .gap(px(10.))
            .child(p.icon(icon, ink, 16.).flex_none().mt(px(1.)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(div().truncate().text_color(rgb(ink)).child(title))
                    .child(note(p, detail).truncate()),
            )
    };
    card(stage, p.surface_elevated, p.line)
        .gap(p.grow(12.))
        .child(notice(
            Icon::Check,
            p.success,
            "Backup finished",
            "214 photographs · 2 GB",
        ))
        .child(notice(Icon::Info, p.warning, "Battery is low", "18 minutes left"))
        .child(notice(
            Icon::Close,
            p.danger,
            "Disk is full",
            "Free some space to keep working",
        ))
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
    card(stage, p.surface, stage.agent)
        .gap(p.grow(14.))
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

fn scaled(stage: &Stage, width: f32) -> UiPalette {
    let wanted = stage.p.text_size().scale(13.) * (width / DESIGNED).clamp(1., 1.5);
    let size = TextSize::STOPS.into_iter().rfind(|size| size.scale(13.) <= wanted);
    stage.p.with_text_size(size.unwrap_or(stage.p.text_size()))
}

pub(super) fn view(stage: &Stage, image: Option<Arc<RenderImage>>, width: f32, w: &Window) -> Div {
    let stage = &Stage {
        p: scaled(stage, width),
        ..stage.clone()
    };
    let p = stage.p;
    let fits = |designed: f32| p.text_size().grow(designed) <= width;
    let columns = match (fits(600.), fits(980.)) {
        (_, true) => 3,
        (true, _) => 2,
        _ => 1,
    };
    let gap = if width < 420. { 8. } else { 16. };
    let each = (width - 2. - gap * (columns + 1) as f32) / columns as f32;
    let room = each - f32::from(p.grow(32.)) - 2.;
    let settings = card(stage, p.canvas, p.line)
        .gap(p.grow(16.))
        .child(form(p, columns == 1, room, w));
    let stacks = if columns == 3 {
        let devices = card(stage, p.canvas, p.line).gap(p.grow(16.));
        vec![
            vec![settings],
            vec![devices.child(choices(p)).child(progress(p)), notices(stage)],
            vec![agent(stage)],
        ]
    } else {
        let settings = settings.child(choices(p)).child(progress(p));
        vec![vec![settings], vec![agent(stage), notices(stage)]]
    };
    let mut row = div().w_full().my_auto().flex().items_start().gap(px(gap)).p(px(gap));
    if columns == 1 {
        row = row.flex_col();
    }
    for stack in stacks {
        row = row.child(
            div()
                .w(px(each))
                .flex_none()
                .flex()
                .flex_col()
                .gap(px(gap))
                .children(stack),
        );
    }
    super::ground(stage, image).child(
        div()
            .id("sample-controls")
            .size_full()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .text_size(p.interface.px(13.))
            .child(row),
    )
}
