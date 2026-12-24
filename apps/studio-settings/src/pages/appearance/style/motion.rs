// SPDX-License-Identifier: MIT

use super::{AppearanceState, Settings, Tools, edit, toggled};
use crate::pages::appearance::tools::{Hint, short_window};
use crowbar_ui::{
    compact::{focus_ring, signal},
    toggle_pill,
};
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
    let changed = state.motion_changed();
    let scope = if changed {
        "Unsaved global setting"
    } else {
        "Global setting"
    };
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
        .map(|d| crate::scroll::target(d, focus.is_focused(window)))
        .flex()
        .flex_shrink_0()
        .items_center()
        .gap_2()
        .min_w_0()
        .py_2()
        .px_3()
        .when(!described, gpui::Styled::py_1)
        .bg(rgb(p.surface))
        .rounded(px(8.))
        .border_2()
        .border_color(gpui::transparent_black())
        .when(focus.is_focused(window) && window.last_input_was_keyboard(), |d| {
            focus_ring(d, p)
        })
        .cursor_pointer()
        .hover(|s| s.bg(rgb(p.surface_elevated)))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .text_size(p.interface.px(14.))
                        .font_weight(p.interface.emphasis())
                        .child("Reduced motion"),
                )
                .when(described, |d| {
                    d.child(
                        div()
                            .text_size(p.interface.px(12.))
                            .text_color(rgb(p.muted))
                            .child(DESCRIPTION),
                    )
                }),
        )
        .child(
            div()
                .id("reduced-motion-value")
                .role(Role::Status)
                .aria_label(format!("Reduced motion: {value} · {scope}"))
                .text_size(p.interface.px(12.))
                .text_color(rgb(if changed { signal(p) } else { p.muted }))
                .child(value),
        )
        .child(toggle_pill(on, p))
        .on_click(cx.listener(|this, _, window, cx| toggle(this, window, cx)))
}
