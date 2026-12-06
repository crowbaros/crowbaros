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
pub fn toggled(on: bool) -> Toggled {
    if on { Toggled::True } else { Toggled::False }
}

/// Creates a page-local keyboard tab stop.
pub fn tab_focus(cx: &mut Context<Settings>) -> FocusHandle {
    cx.focus_handle().tab_stop(true)
}

/// Renders a themed button bound to a page-local [`FocusHandle`].
pub fn page_button(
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
}

/// Renders a keyboard-activatable (`Enter`/`Space`) and clickable button bound to a page-local
/// [`FocusHandle`].
#[allow(clippy::too_many_arguments)]
pub fn page_action_button(
    id: impl Into<ElementId>,
    focus: &FocusHandle,
    label: impl Into<SharedString>,
    p: Palette,
    window: &Window,
    primary: bool,
    enabled: bool,
    on_activate: impl Fn(&mut Settings, &mut Window, &mut Context<Settings>) + 'static,
    cx: &Context<Settings>,
) -> Stateful<Div> {
    let entity = cx.entity().downgrade();
    action_button(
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
        move |w, cx| {
            let _ = entity.update(cx, |this, cx| on_activate(this, w, cx));
        },
    )
}

/// Standard page header with title, subtitle, optional status badge, and Refresh button.
#[allow(clippy::too_many_arguments)]
pub fn page_header(
    title: &'static str,
    subtitle: &'static str,
    refresh_id: &'static str,
    refresh_focus: &FocusHandle,
    loading: bool,
    disabled: bool,
    status_badge: Option<(&'static str, bool)>,
    p: Palette,
    window: &Window,
    on_refresh: impl Fn(&mut Settings, &mut Window, &mut Context<Settings>) + 'static,
    cx: &Context<Settings>,
) -> Div {
    let focus_click = refresh_focus.clone();
    let refresh_btn = page_action_button(
        refresh_id,
        refresh_focus,
        if loading { "Refreshing…" } else { "Refresh" },
        p,
        window,
        false,
        !loading && !disabled,
        move |this, w, cx| {
            w.focus(&focus_click, cx);
            on_refresh(this, w, cx);
        },
        cx,
    )
    .h(px(34.))
    .px_3();

    let mut right = div().flex().items_center().gap_2();
    if let Some((label, accent)) = status_badge {
        right = right.child(badge(label, p, accent));
    }
    right = right.child(refresh_btn);

    div()
        .flex()
        .items_start()
        .justify_between()
        .gap_4()
        .child(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .text_size(px(TEXT_TITLE))
                        .font_weight(FontWeight::BOLD)
                        .child(title),
                )
                .child(div().text_size(px(TEXT_BODY)).text_color(rgb(p.muted)).child(subtitle)),
        )
        .child(right)
}

/// Calm single-message loading/empty card.
pub fn message_card(p: Palette, message: impl Into<SharedString>) -> Div {
    card(p)
        .p_5()
        .text_size(px(TEXT_BODY))
        .text_color(rgb(p.muted))
        .child(message.into())
}

/// Calm unavailable-service card with heading, reason, and guidance.
pub fn unavailable_card(heading: &'static str, reason: &str, guidance: &'static str, p: Palette) -> Div {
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

/// Pill switch visual matching Studio Settings' toggle rows.
pub fn toggle_pill(value: bool, p: Palette) -> Div {
    div()
        .w(px(44.))
        .h(px(26.))
        .px(px(3.))
        .flex()
        .items_center()
        .rounded_full()
        .bg(rgb(if value { p.accent } else { p.line }))
        .when(value, |d| d.justify_end())
        .child(
            div()
                .size(px(20.))
                .rounded_full()
                .bg(rgb(if value { p.on_accent } else { p.text })),
        )
}
