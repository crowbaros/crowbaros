// SPDX-License-Identifier: MIT
//! Quiet, low-chrome UI primitives for Lever Settings inspired by T3 Code's
//! grouped hairline settings rows and CrowbarOS's `DESIGN.md` palette.
//! Every interactive control sets AccessKit roles and labels for Fulcrum.

use crate::state::{default_accent_for, parse_hex_color, state_label};
use crowbar_ipc::protocol::{HarnessInstanceStatus, HarnessKind, InstanceState};
use crowbar_ui::{
    FONT_MONO, RADIUS_CARD, RADIUS_CONTROL, TEXT_BODY, TEXT_LABEL, TEXT_SUPPORTING, TEXT_TECHNICAL, UiPalette,
};
use gpui::{ClickEvent, Div, FontWeight, Role, SharedString, Stateful, Toggled, Window, div, prelude::*, px, rgb};

pub fn harness_monogram(kind: HarnessKind) -> &'static str {
    match kind {
        HarnessKind::OpenCode => "OC",
        HarnessKind::ClaudeCode => "CC",
        HarnessKind::Acp => "ACP",
    }
}

pub fn accent_u32(accent: &str, kind: HarnessKind) -> u32 {
    parse_hex_color(accent)
        .or_else(|| parse_hex_color(default_accent_for(kind)))
        .unwrap_or(0x49d7e8)
}

pub fn contrast_fg(bg: u32) -> u32 {
    let r = ((bg >> 16) & 0xff) as f32 / 255.0;
    let g = ((bg >> 8) & 0xff) as f32 / 255.0;
    let b = (bg & 0xff) as f32 / 255.0;
    let lum = 0.2126 * r + 0.7152 * g + 0.0722 * b;
    if lum > 0.45 { 0x080d12 } else { 0xf4f7f9 }
}

pub fn harness_icon(kind: HarnessKind, accent: &str, size_px: f32) -> Div {
    let bg = accent_u32(accent, kind);
    let fg = contrast_fg(bg);
    div()
        .flex_none()
        .w(px(size_px))
        .h(px(size_px))
        .rounded(px(6.0))
        .bg(rgb(bg))
        .text_color(rgb(fg))
        .font_family(FONT_MONO)
        .text_size(px(if size_px >= 28.0 { 10.0 } else { 9.0 }))
        .font_weight(FontWeight::BOLD)
        .flex()
        .items_center()
        .justify_center()
        .child(harness_monogram(kind))
}

pub fn state_tone(state: InstanceState, palette: UiPalette) -> u32 {
    match state {
        InstanceState::SignedIn | InstanceState::Ready => palette.success,
        InstanceState::NotSignedIn | InstanceState::Locked => palette.warning,
        InstanceState::UnsupportedVersion => palette.danger,
        InstanceState::Off | InstanceState::NotInstalled => palette.muted,
    }
}

pub fn status_line(status: &HarnessInstanceStatus, palette: UiPalette) -> Div {
    let show_dot = matches!(
        status.state,
        InstanceState::SignedIn
            | InstanceState::Ready
            | InstanceState::NotSignedIn
            | InstanceState::Locked
            | InstanceState::UnsupportedVersion
    );
    let tone = state_tone(status.state, palette);
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .items_center()
        .gap(px(6.0))
        .when(show_dot, |d| {
            d.child(div().flex_none().w(px(6.0)).h(px(6.0)).rounded_full().bg(rgb(tone)))
        })
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(px(TEXT_SUPPORTING))
                .text_color(rgb(palette.muted))
                .child(state_label(status)),
        )
}

/// Single quiet container with rounded outer border and hairline row dividers inside.
pub fn settings_group(palette: UiPalette) -> Div {
    div()
        .w_full()
        .rounded(px(RADIUS_CARD))
        .bg(rgb(palette.surface))
        .border_1()
        .border_color(rgb(palette.line))
        .flex()
        .flex_col()
}

/// Subtle 1px horizontal hairline separating rows or flat sections.
pub fn hairline(palette: UiPalette) -> Div {
    div().w_full().h(px(1.0)).bg(rgb(palette.line)).opacity(0.45)
}

/// Horizontal settings row: title + optional description on the left, control on the right.
pub fn settings_row(
    title: impl Into<SharedString>,
    description: Option<&str>,
    control: impl IntoElement,
    palette: UiPalette,
) -> Div {
    div()
        .w_full()
        .px(px(16.0))
        .py(px(12.0))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(16.0))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(
                    div()
                        .text_size(px(TEXT_BODY))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgb(palette.text))
                        .child(title.into()),
                )
                .when_some(description, |d, desc| {
                    d.child(
                        div()
                            .text_size(px(TEXT_SUPPORTING))
                            .text_color(rgb(palette.muted))
                            .child(desc.to_string()),
                    )
                }),
        )
        .child(div().flex_none().child(control))
}

/// Compact pill switch (34x20px, no redundant On/Off text).
pub fn switch(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    on: bool,
    enabled: bool,
    palette: UiPalette,
    on_toggle: impl Fn(&ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> Stateful<Div> {
    let id = id.into();
    let label = label.into();
    let track_bg = if on { palette.accent } else { palette.canvas };
    let thumb_bg = if on { palette.on_accent } else { palette.muted };
    let border = if on { palette.accent } else { palette.line };
    let toggled = if on { Toggled::True } else { Toggled::False };

    div()
        .id(id)
        .flex_none()
        .role(Role::Switch)
        .aria_label(label)
        .aria_toggled(toggled)
        .w(px(34.0))
        .h(px(20.0))
        .rounded_full()
        .bg(rgb(track_bg))
        .border_1()
        .border_color(rgb(border))
        .px(px(2.0))
        .flex()
        .items_center()
        .when(on, |d| d.justify_end())
        .when(!on, |d| d.justify_start())
        .when(enabled, |d| d.cursor_pointer().hover(|s| s.opacity(0.88)))
        .when(!enabled, |d| d.opacity(0.45))
        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(move |ev, window, cx| {
            cx.stop_propagation();
            if enabled {
                on_toggle(ev, window, cx);
            }
        })
        .child(div().w(px(14.0)).h(px(14.0)).rounded_full().bg(rgb(thumb_bg)))
}

/// Quiet borderless ghost action (no heavy box around secondary/utility controls).
pub fn ghost_action(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    danger: bool,
    enabled: bool,
    palette: UiPalette,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> Stateful<Div> {
    let label = label.into();
    ghost_icon_action(id, label.clone(), label, danger, enabled, palette, on_click)
}

/// Quiet borderless ghost action with an explicit AccessKit `aria_label` (used
/// for icon/glyph-only controls like `×`, `+`, `↺`, `↑`, `↓`).
pub fn ghost_icon_action(
    id: impl Into<SharedString>,
    glyph: impl Into<SharedString>,
    aria_label: impl Into<SharedString>,
    danger: bool,
    enabled: bool,
    palette: UiPalette,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> Stateful<Div> {
    let fg = if danger { palette.danger } else { palette.muted };
    div()
        .id(id.into())
        .role(Role::Button)
        .aria_label(aria_label.into())
        .h(px(28.0))
        .px(px(8.0))
        .rounded(px(6.0))
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(TEXT_SUPPORTING))
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(fg))
        .when(enabled, |d| {
            d.cursor_pointer().hover(move |s| {
                s.bg(rgb(palette.surface_elevated))
                    .text_color(rgb(if danger { palette.danger } else { palette.text }))
            })
        })
        .when(!enabled, |d| d.opacity(0.4))
        .on_click(move |ev, w, cx| {
            if enabled {
                on_click(ev, w, cx);
            }
        })
        .child(glyph.into())
}

/// Container for an inline dropdown menu below a `select_trigger`.
pub fn dropdown_box(palette: UiPalette) -> Div {
    div()
        .min_w(px(220.0))
        .max_w(px(340.0))
        .p(px(4.0))
        .rounded(px(RADIUS_CONTROL))
        .bg(rgb(palette.canvas))
        .border_1()
        .border_color(rgb(palette.line))
        .flex()
        .flex_col()
        .gap(px(2.0))
}

/// Right-aligned wrapper that places an inline `dropdown_box` beneath a row.
pub fn dropdown_wrap(menu: Div) -> Div {
    div()
        .w_full()
        .px(px(16.0))
        .pb(px(12.0))
        .flex()
        .justify_end()
        .child(menu)
}

/// Subtle bordered control reserved for primary or explicit confirmation actions.
pub fn subtle_button(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    primary: bool,
    danger: bool,
    enabled: bool,
    palette: UiPalette,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> Stateful<Div> {
    let label = label.into();
    let (bg, fg, border) = if primary {
        (palette.accent, palette.on_accent, palette.accent)
    } else if danger {
        (palette.danger, palette.on_danger(), palette.danger)
    } else {
        (palette.canvas, palette.text, palette.line)
    };
    div()
        .id(id.into())
        .role(Role::Button)
        .aria_label(label.clone())
        .h(px(30.0))
        .px(px(12.0))
        .rounded(px(8.0))
        .bg(rgb(bg))
        .border_1()
        .border_color(rgb(border))
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(TEXT_SUPPORTING))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(fg))
        .when(enabled, |d| d.cursor_pointer().hover(|s| s.opacity(0.86)))
        .when(!enabled, |d| d.opacity(0.45))
        .on_click(move |ev, w, cx| {
            if enabled {
                on_click(ev, w, cx);
            }
        })
        .child(label)
}

/// Clean single-trigger Select control (one quiet field showing current value + chevron).
pub fn select_trigger(
    id: impl Into<SharedString>,
    aria_label: impl Into<SharedString>,
    value_label: impl Into<SharedString>,
    open: bool,
    enabled: bool,
    palette: UiPalette,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> Stateful<Div> {
    div()
        .id(id.into())
        .role(Role::ComboBox)
        .aria_label(aria_label.into())
        .aria_expanded(open)
        .min_w(px(196.0))
        .h(px(32.0))
        .px(px(10.0))
        .rounded(px(8.0))
        .bg(rgb(palette.canvas))
        .border_1()
        .border_color(rgb(if open { palette.focus } else { palette.line }))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .when(enabled, |d| d.cursor_pointer().hover(|s| s.opacity(0.9)))
        .when(!enabled, |d| d.opacity(0.45))
        .on_click(move |ev, w, cx| {
            if enabled {
                on_click(ev, w, cx);
            }
        })
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(px(TEXT_BODY))
                .text_color(rgb(palette.text))
                .child(value_label.into()),
        )
        .child(
            div()
                .flex_none()
                .text_size(px(11.0))
                .text_color(rgb(palette.muted))
                .child(if open { "▴" } else { "▾" }),
        )
}

pub fn select_option(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    selected: bool,
    palette: UiPalette,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> Stateful<Div> {
    let label = label.into();
    div()
        .id(id.into())
        .role(Role::ListBoxOption)
        .aria_label(label.clone())
        .aria_selected(selected)
        .w_full()
        .h(px(30.0))
        .px(px(10.0))
        .rounded(px(6.0))
        .when(selected, |d| d.bg(rgb(palette.surface_elevated)))
        .cursor_pointer()
        .hover(move |s| s.bg(rgb(palette.surface)))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .on_click(on_click)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(px(TEXT_BODY))
                .font_weight(if selected {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::NORMAL
                })
                .text_color(rgb(palette.text))
                .child(label),
        )
        .when(selected, |d| {
            d.child(
                div()
                    .flex_none()
                    .text_size(px(12.0))
                    .text_color(rgb(palette.accent))
                    .child("✓"),
            )
        })
}

pub fn mono_value(value: impl Into<SharedString>, palette: UiPalette) -> Div {
    div()
        .font_family(FONT_MONO)
        .text_size(px(TEXT_TECHNICAL))
        .text_color(rgb(palette.muted))
        .child(value.into())
}

pub fn disconnected_notice(message: &str, palette: UiPalette) -> Div {
    div()
        .w_full()
        .px(px(14.0))
        .py(px(10.0))
        .rounded(px(RADIUS_CONTROL))
        .bg(rgb(palette.surface))
        .border_1()
        .border_color(rgb(palette.warning))
        .flex()
        .items_center()
        .gap(px(10.0))
        .child(
            div()
                .flex_none()
                .w(px(8.0))
                .h(px(8.0))
                .rounded_full()
                .bg(rgb(palette.warning)),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(
                    div()
                        .text_size(px(TEXT_LABEL))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(palette.text))
                        .child("Lever is not running"),
                )
                .child(
                    div()
                        .text_size(px(TEXT_SUPPORTING))
                        .text_color(rgb(palette.muted))
                        .child(message.to_string()),
                ),
        )
}
