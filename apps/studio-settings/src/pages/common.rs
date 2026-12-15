// SPDX-License-Identifier: MIT
//! Shared GPUI building blocks and focus helpers for Studio Settings pages.

use crate::Settings;
use crate::theme::Palette;
use crowbar_ui::{
    ButtonVariant, TEXT_BODY, TEXT_SUPPORTING, TEXT_TITLE, action_button, badge, button as ui_button, card,
    section_header,
};
use gpui::{
    Context, Div, ElementId, FocusHandle, FontWeight, SharedString, Stateful, Toggled, Window, div, prelude::*, px, rgb,
};

/// Maps a boolean toggle state to AccessKit's [`Toggled`].
pub(crate) fn toggled(on: bool) -> Toggled {
    if on { Toggled::True } else { Toggled::False }
}

/// Creates a page-local keyboard tab stop.
pub(crate) fn tab_focus(cx: &mut Context<Settings>) -> FocusHandle {
    cx.focus_handle().tab_stop(true)
}

/// Renders a themed button bound to a page-local [`FocusHandle`].
pub(crate) fn page_button(
    id: impl Into<ElementId>,
    focus: &FocusHandle,
    label: impl Into<SharedString>,
    p: Palette,
    window: &Window,
    primary: bool,
    enabled: bool,
) -> Stateful<Div> {
    ui_button(
        id,
        focus,
        label,
        p,
        window,
        if primary {
            ButtonVariant::Primary
        } else {
            ButtonVariant::Secondary
        },
        enabled,
    )
    .map(|button| crate::scroll::target(button, focus.is_focused(window)))
}

pub(crate) struct PageAction<'a> {
    pub(crate) id: ElementId,
    pub(crate) focus: &'a FocusHandle,
    pub(crate) label: SharedString,
    pub(crate) p: Palette,
    pub(crate) primary: bool,
    pub(crate) enabled: bool,
}

/// Renders a keyboard-activatable (`Enter`/`Space`) and clickable button bound to a page-local
/// [`FocusHandle`].
pub(crate) fn page_action_button(
    action: PageAction<'_>,
    window: &Window,
    cx: &Context<Settings>,
    on_activate: impl Fn(&mut Settings, &mut Window, &mut Context<Settings>) + 'static,
) -> Stateful<Div> {
    let entity = cx.entity().downgrade();
    action_button(
        action.id,
        action.focus,
        action.label,
        action.p,
        window,
        if action.primary {
            ButtonVariant::Primary
        } else {
            ButtonVariant::Secondary
        },
        action.enabled,
        move |w, cx| {
            let _ = entity.update(cx, |this, cx| on_activate(this, w, cx));
        },
    )
}

pub(crate) fn fresh_click(button: Stateful<Div>) -> Stateful<Div> {
    button.capture_any_mouse_down(|event, _, cx| {
        if event.button == gpui::MouseButton::Left && event.click_count > 1 {
            cx.stop_propagation();
        }
    })
}

pub(crate) fn page_header(
    title: &'static str,
    subtitle: &'static str,
    live: Option<bool>,
    p: Palette,
    window: &Window,
) -> Option<Div> {
    let compact = crate::layout::Layout::fit(window) == crate::layout::Layout::Compact;
    if compact && live.is_none() {
        return None;
    }
    Some(
        div()
            .flex()
            .items_start()
            .gap_4()
            .when(!compact, |row| {
                row.child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(
                            div()
                                .id("settings-page-title")
                                .role(gpui::Role::Heading)
                                .aria_label(title)
                                .text_size(px(TEXT_TITLE))
                                .font_weight(FontWeight::BOLD)
                                .child(title),
                        )
                        .child(div().text_size(px(TEXT_BODY)).text_color(rgb(p.muted)).child(subtitle)),
                )
            })
            .when_some(live, |row, live| {
                let label = if live { "Live via Fulcrum" } else { "Saved locally" };
                row.child(
                    badge(label, p, live)
                        .id("settings-scope")
                        .role(gpui::Role::Status)
                        .aria_label(label),
                )
            }),
    )
}

/// Calm single-message loading/empty card.
pub(crate) fn message_card(p: Palette, message: impl Into<SharedString>) -> Div {
    card(p)
        .p_5()
        .text_size(px(TEXT_BODY))
        .text_color(rgb(p.muted))
        .child(message.into())
}

/// Calm unavailable-service card with heading, reason, and guidance.
pub(crate) fn unavailable_card(heading: &'static str, reason: &str, guidance: &'static str, p: Palette) -> Div {
    card(p)
        .p_5()
        .gap_2()
        .child(section_header(heading, Some(reason), p))
        .child(
            div()
                .text_size(px(TEXT_SUPPORTING))
                .text_color(rgb(p.muted))
                .child(guidance),
        )
}
