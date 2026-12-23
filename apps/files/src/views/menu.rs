// SPDX-License-Identifier: MIT

use crate::{FilesApp, controller::FilesController, focus::ControlFocus};
use crowbar_ui::{TEXT_BODY, TEXT_LABEL, TEXT_SUPPORTING, TEXT_TECHNICAL, UiPalette};
use gpui::{Context, Div, Role, SharedString, Stateful, div, prelude::*, px, rgb};

pub(super) fn card(
    id: &'static str,
    label: impl Into<SharedString>,
    title: impl Into<SharedString>,
    focus: &mut ControlFocus,
    p: UiPalette,
) -> Stateful<Div> {
    let card = div()
        .id(id)
        .overflow_y_scroll()
        .track_scroll(focus.scroll())
        .role(Role::Group)
        .aria_label(label)
        .p(px(6.))
        .rounded(px(6.))
        .bg(rgb(p.surface))
        .border_1()
        .border_color(rgb(p.line))
        .flex()
        .flex_col()
        .gap(px(2.))
        .child(
            div()
                .flex_shrink_0()
                .px(px(10.))
                .py(px(6.))
                .border_b_1()
                .border_color(rgb(p.line))
                .mb(px(4.))
                .truncate()
                .text_size(p.interface.px(TEXT_LABEL))
                .font_weight(p.interface.emphasis())
                .text_color(rgb(p.signal_fg()))
                .child(title.into()),
        );
    focus.skip_label();
    card
}

pub(super) fn divider(focus: &mut ControlFocus, p: UiPalette) -> Div {
    focus.skip_label();
    div().my(px(4.)).h(px(1.)).flex_shrink_0().bg(rgb(p.line))
}

pub(super) fn control(
    id: &'static str,
    label: &'static str,
    focus: &mut ControlFocus,
    p: UiPalette,
    cx: &mut Context<FilesApp>,
) -> Stateful<Div> {
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(label)
        .map(|d| focus.track(id, d, p, cx))
        .h(p.grow(30.))
        .flex_shrink_0()
        .px(px(10.))
        .rounded(px(4.))
        .flex()
        .items_center()
        .justify_between()
        .cursor_pointer()
        .hover(move |s| s.bg(rgb(p.canvas)))
        .text_size(p.interface.px(TEXT_BODY))
        .text_color(rgb(p.text))
        .child(label)
}

pub(super) fn row(
    id: &'static str,
    label: &'static str,
    hint: &'static str,
    focus: &mut ControlFocus,
    p: UiPalette,
    cx: &mut Context<FilesApp>,
) -> Stateful<Div> {
    control(id, label, focus, p, cx).when(!hint.is_empty(), |d| {
        d.aria_keyshortcuts(hint.replace("Ctrl+", "Control+").replace("Del", "Delete"))
            .child(shortcut(hint, p))
    })
}

fn shortcut(hint: &'static str, p: UiPalette) -> Div {
    div()
        .font(p.mono.font())
        .text_size(p.mono.px(TEXT_TECHNICAL))
        .text_color(rgb(p.muted))
        .child(hint)
}

pub(super) fn hidden_switch(
    id: &'static str,
    ctrl: &FilesController,
    focus: &mut ControlFocus,
    p: UiPalette,
    cx: &mut Context<FilesApp>,
) -> Stateful<Div> {
    let on = ctrl.saved.show_hidden;
    control(id, "Show hidden files", focus, p, cx)
        .role(Role::Switch)
        .aria_toggled(on.into())
        .aria_keyshortcuts("Control+H")
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .child(shortcut("Ctrl+H", p))
                .child(
                    div()
                        .text_size(p.interface.px(TEXT_SUPPORTING))
                        .text_color(rgb(if on { p.signal_fg() } else { p.muted }))
                        .child(if on { "On" } else { "Off" }),
                ),
        )
        .on_click(cx.listener(|this, _, _, cx| {
            this.toggle_hidden(cx);
            this.dismiss_overlay(cx);
        }))
}
