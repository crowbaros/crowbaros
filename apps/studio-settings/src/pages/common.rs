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

pub(crate) struct PageHeader<'a> {
    pub(crate) title: &'static str,
    pub(crate) subtitle: &'static str,
    pub(crate) refresh_id: &'static str,
    pub(crate) refresh_focus: &'a FocusHandle,
    pub(crate) loading: bool,
    pub(crate) disabled: bool,
    pub(crate) status_badge: Option<(&'static str, bool)>,
    pub(crate) p: Palette,
}

/// Standard page header with title, subtitle, optional status badge, and Refresh button.
pub(crate) fn page_header(
    header: PageHeader<'_>,
    window: &Window,
    cx: &Context<Settings>,
    on_refresh: impl Fn(&mut Settings, &mut Window, &mut Context<Settings>) + 'static,
) -> Div {
    let focus_click = header.refresh_focus.clone();
    let refresh_btn = page_action_button(
        PageAction {
            id: header.refresh_id.into(),
            focus: header.refresh_focus,
            label: if header.loading { "Refreshing…" } else { "Refresh" }.into(),
            p: header.p,
            primary: false,
            enabled: !header.loading && !header.disabled,
        },
        window,
        cx,
        move |this, w, cx| {
            w.focus(&focus_click, cx);
            on_refresh(this, w, cx);
        },
    )
    .h(px(34.))
    .px_3();

    let mut right = div().flex().items_center().gap_2();
    if let Some((label, accent)) = header.status_badge {
        right = right.child(badge(label, header.p, accent));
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
                        .child(header.title),
                )
                .child(
                    div()
                        .text_size(px(TEXT_BODY))
                        .text_color(rgb(header.p.muted))
                        .child(header.subtitle),
                ),
        )
        .child(right)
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
