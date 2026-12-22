// SPDX-License-Identifier: MIT
//! Shared GPUI building blocks and focus helpers for Studio Settings pages.

use crate::Settings;
use crate::theme::Palette;
use chrono::{DateTime, FixedOffset};
use crowbar_actions::time_format::{self, TimeFormat};
use crowbar_ui::{ButtonVariant, TEXT_BODY, TEXT_SUPPORTING, TEXT_TITLE, action_button, badge, card, section_header};
use gpui::{
    Context, Div, ElementId, FocusHandle, FontWeight, SharedString, Stateful, Toggled, Window, div, prelude::*, px, rgb,
};

pub(super) fn moment(at: &DateTime<FixedOffset>, format: TimeFormat) -> String {
    let time = time_format::clock_with_seconds(format, at);
    format!("{} · {time} {}", at.format("%b %-d, %Y"), at.format("%:z"))
}

/// Maps a boolean toggle state to AccessKit's [`Toggled`].
pub(crate) fn toggled(on: bool) -> Toggled {
    if on { Toggled::True } else { Toggled::False }
}

/// Creates a page-local keyboard tab stop.
pub(crate) fn tab_focus(cx: &mut Context<Settings>) -> FocusHandle {
    cx.focus_handle().tab_stop(true)
}

pub(crate) struct PageAction<'a> {
    pub(crate) id: ElementId,
    pub(crate) focus: &'a FocusHandle,
    pub(crate) label: crowbar_ui::ButtonLabel,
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

pub(super) struct DeviceName(pub(super) String, pub(super) Palette);

impl Render for DeviceName {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .max_w((window.viewport_size().width - px(20.)).min(self.1.grow(320.)))
            .px_2()
            .py_1()
            .rounded(px(6.))
            .shadow_md()
            .bg(rgb(self.1.surface_elevated))
            .text_color(rgb(self.1.text))
            .text_size(self.1.interface.px(TEXT_SUPPORTING))
            .line_height(self.1.interface.line(16.))
            .child(self.0.clone())
    }
}

pub(super) fn device_name(name: String, p: Palette) -> Stateful<Div> {
    div()
        .id("device-name")
        .min_w_0()
        .truncate()
        .text_ellipsis_middle()
        .child(name.clone())
        .tooltip(move |_, cx| cx.new(|_| DeviceName(name.clone(), p)).into())
}

pub(super) fn device_button(
    spec: PageAction<'_>,
    window: &Window,
    cx: &Context<Settings>,
    action: impl Fn(&mut Settings, &mut Window, &mut Context<Settings>) + 'static,
) -> Stateful<Div> {
    let p = spec.p;
    let focus = spec.focus;
    let handle = focus.clone();
    page_action_button(spec, window, cx, move |this, w, cx| {
        w.focus(&handle, cx);
        this.navigation.reveal = true;
        this.navigation.browsing = false;
        action(this, w, cx);
        cx.notify();
    })
    .map(fresh_click)
    .map(|b| crate::layout::small(p, b))
    .when(crate::layout::Layout::short(window), |button| {
        button.h(p.grow(22.)).line_height(p.interface.line(15.))
    })
    .map(|button| crate::scroll::target(button, focus.is_focused(window)))
}

pub(super) fn reveal_group(group: Div, focused: bool, cx: &Context<Settings>) -> Div {
    div().child(group).when(focused, |d| {
        let settings = cx.weak_entity();
        d.on_children_prepainted(move |children, window, cx| {
            let Some(settings) = settings.upgrade() else { return };
            let navigation = &settings.read(cx).navigation;
            let bounds = children[0];
            if !navigation.browsing && bounds.size.height <= navigation.content.bounds().size.height {
                window.request_autoscroll(bounds);
            }
        })
    })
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
    if crate::layout::Layout::fit(window) == crate::layout::Layout::Compact {
        return None;
    }
    Some(
        div()
            .flex()
            .items_start()
            .gap_4()
            .child(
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
                            .text_size(p.interface.px(TEXT_TITLE))
                            .font_weight(FontWeight::BOLD)
                            .child(title),
                    )
                    .child(
                        div()
                            .text_size(p.interface.px(TEXT_BODY))
                            .text_color(rgb(p.muted))
                            .child(subtitle),
                    ),
            )
            .when_some(live, |row, live| {
                let label = scope_label(live);
                row.child(
                    badge(label, p, live)
                        .id("settings-scope")
                        .role(gpui::Role::Status)
                        .aria_label(label),
                )
            }),
    )
}

pub(super) fn scope_label(live: bool) -> &'static str {
    if live { "Live via Fulcrum" } else { "Saved locally" }
}

/// Calm single-message loading/empty card.
pub(crate) fn message_card(p: Palette, message: impl Into<SharedString>) -> Div {
    card(p)
        .p_5()
        .text_size(p.interface.px(TEXT_BODY))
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
                .text_size(p.interface.px(TEXT_SUPPORTING))
                .text_color(rgb(p.muted))
                .child(guidance),
        )
}
