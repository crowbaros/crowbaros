// SPDX-License-Identifier: MIT

use super::{
    AppearanceState, Settings, Tools, edit,
    parts::{note, reveal},
    toggled,
};
use crate::pages::appearance::tools::{Hint, short_window};
use crowbar_ui::{TEXT_LABEL, compact::focus_ring, toggle_pill};
use gpui::{Context, Div, FocusHandle, Role, Stateful, Window, div, prelude::*, px, rgb};

const DESCRIPTION: &str = "Skip the fade between wallpapers.";

fn toggle(this: &mut Settings, window: &mut Window, cx: &mut Context<Settings>) {
    window.focus(&super::controls(this).motion, cx);
    edit(this, cx, |preferences| preferences.reduced_motion ^= true);
}

pub(super) fn switch(focus: &FocusHandle, state: &AppearanceState, tools: &Tools<'_, '_>) -> Stateful<Div> {
    let Tools { palette: p, window, cx } = *tools;
    let on = state.preferences().reduced_motion;
    let value = if on { "On" } else { "Off" };
    let described = !short_window(window);
    div()
        .id("toggle-reduced-motion")
        .role(Role::Switch)
        .aria_label("Reduced motion preference")
        .aria_description(DESCRIPTION)
        .when(!described, |d| {
            d.tooltip(move |_, cx| cx.new(|_| Hint(DESCRIPTION.into(), p)).into())
        })
        .aria_disabled(!state.editable())
        .aria_toggled(toggled(on))
        .track_focus(focus)
        .map(|d| reveal(d, focus.is_focused(window), 0.))
        .flex()
        .flex_shrink_0()
        .items_center()
        .gap(px(16.))
        .min_w_0()
        .mx(px(-8.))
        .px(px(8.))
        .py(px(6.))
        .rounded(px(8.))
        .when(focus.is_focused(window) && window.last_input_was_keyboard(), |d| {
            focus_ring(d, p)
        })
        .cursor_pointer()
        .hover(|s| s.bg(rgb(p.surface)))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(3.))
                .child(
                    div()
                        .text_size(p.interface.px(TEXT_LABEL))
                        .font_weight(p.interface.emphasis())
                        .child("Reduced motion"),
                )
                .when(described, |d| d.child(note(DESCRIPTION, p))),
        )
        .child(
            div()
                .id("reduced-motion-value")
                .role(Role::Status)
                .aria_label(format!("Reduced motion: {value}"))
                .flex_none()
                .text_size(p.interface.px(12.))
                .text_color(rgb(p.muted))
                .child(value),
        )
        .child(toggle_pill(on, p))
        .on_click(cx.listener(|this, _, window, cx| toggle(this, window, cx)))
}
