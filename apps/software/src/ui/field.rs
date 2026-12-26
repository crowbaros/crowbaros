// SPDX-License-Identifier: MIT

use crowbar_ui::{Icon, RADIUS_CONTROL, UiPalette};
use gpui::{AnyElement, App, Div, Entity, FocusHandle, Focusable, MouseButton, Window, div, prelude::*, px, rgb};
use gpui_component::input::{Input, InputState};

pub(super) fn field(
    state: &Entity<InputState>,
    name: &'static str,
    icon: Option<Icon>,
    end: Option<AnyElement>,
    p: UiPalette,
    w: &Window,
    cx: &App,
) -> Div {
    let focus: FocusHandle = state.focus_handle(cx);
    let is_focused = focus.is_focused(w);
    let edge = if is_focused { 2. } else { 1. };
    let input = Input::new(state)
        .appearance(false)
        .px_0()
        .text_size(p.interface.px(crowbar_ui::TEXT_BODY))
        .aria_label(name);
    div()
        .h(p.grow(40.))
        .flex()
        .items_center()
        .gap(px(10.))
        .px(px(13. - edge))
        .rounded(px(RADIUS_CONTROL))
        .bg(rgb(p.surface))
        .map(|field| if is_focused { field.border_2() } else { field.border_1() })
        .border_color(rgb(if is_focused { p.focus } else { p.line }))
        .when(is_focused, gpui::Styled::border_dashed)
        .cursor_text()
        .on_mouse_down(MouseButton::Left, move |_, w, cx| {
            w.focus(&focus, cx);
            w.prevent_default();
        })
        .children(icon.map(|icon| p.icon(icon, p.muted, 16.).flex_none()))
        .child(div().flex_1().min_w_0().child(input))
        .children(end)
}
