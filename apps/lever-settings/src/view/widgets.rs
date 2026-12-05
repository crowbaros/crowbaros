// SPDX-License-Identifier: MIT
//! Shared DESIGN.md UI widgets for Lever Settings, each carrying AccessKit
//! roles and labels so Fulcrum receives a complete control tree.

use crate::state::{default_accent_for, parse_hex_color, state_label};
use crowbar_ipc::protocol::{HarnessInstanceStatus, HarnessKind, InstanceState};
use crowbar_ui::{
    ButtonVariant, FONT_MONO, RADIUS_CONTROL, TEXT_BODY, TEXT_LABEL, TEXT_SECTION, TEXT_SUPPORTING, TEXT_TECHNICAL,
    UiPalette, action_button, action_chip, card,
};
use gpui::{
    ClickEvent, Div, FocusHandle, FontWeight, Role, SharedString, Stateful, Toggled, Window, div, prelude::*, px, rgb,
};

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

pub fn harness_badge(kind: HarnessKind, accent: &str, size_px: f32) -> Div {
    let bg = accent_u32(accent, kind);
    let fg = contrast_fg(bg);
    div()
        .flex_none()
        .w(px(size_px))
        .h(px(size_px))
        .rounded(px(8.0))
        .bg(rgb(bg))
        .text_color(rgb(fg))
        .font_family(FONT_MONO)
        .text_size(px(if size_px >= 32.0 { 11.0 } else { 10.0 }))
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

pub fn state_pill(status: &HarnessInstanceStatus, palette: UiPalette) -> Div {
    let tone = state_tone(status.state, palette);
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .items_center()
        .gap(px(6.0))
        .child(div().flex_none().w(px(7.0)).h(px(7.0)).rounded_full().bg(rgb(tone)))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(px(TEXT_SUPPORTING))
                .text_color(rgb(
                    if matches!(status.state, InstanceState::Off | InstanceState::NotInstalled) {
                        palette.muted
                    } else {
                        palette.text
                    },
                ))
                .child(state_label(status)),
        )
}

/// Toggle pill matching DESIGN.md (44x26px track, 20px thumb, 3px inset, explicit On/Off).
pub fn toggle_switch(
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
        .flex()
        .items_center()
        .gap(px(8.0))
        .when(enabled, |d| d.cursor_pointer().hover(|s| s.opacity(0.88)))
        .when(!enabled, |d| d.opacity(0.5))
        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(move |ev, window, cx| {
            cx.stop_propagation();
            if enabled {
                on_toggle(ev, window, cx);
            }
        })
        .child(
            div()
                .w(px(44.0))
                .h(px(26.0))
                .rounded_full()
                .bg(rgb(track_bg))
                .border_2()
                .border_color(rgb(border))
                .px(px(3.0))
                .flex()
                .items_center()
                .when(on, |d| d.justify_end())
                .when(!on, |d| d.justify_start())
                .child(div().w(px(18.0)).h(px(18.0)).rounded_full().bg(rgb(thumb_bg))),
        )
        .child(
            div()
                .min_w(px(24.0))
                .text_size(px(TEXT_SUPPORTING))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(if on { palette.text } else { palette.muted }))
                .child(if on { "On" } else { "Off" }),
        )
}

#[allow(clippy::too_many_arguments)]
pub fn page_button(
    id: &'static str,
    focus_handle: FocusHandle,
    label: impl Into<SharedString>,
    palette: UiPalette,
    window: &Window,
    variant: ButtonVariant,
    enabled: bool,
    on_activate: impl Fn(&mut Window, &mut gpui::App) + 'static,
) -> Stateful<Div> {
    let label = label.into();
    action_button(
        id,
        &focus_handle,
        label.clone(),
        palette,
        window,
        variant,
        enabled,
        on_activate,
    )
    .role(Role::Button)
    .aria_label(label)
}

pub fn compact_button(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    palette: UiPalette,
    variant: ButtonVariant,
    enabled: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> Stateful<Div> {
    let id = id.into();
    let label = label.into();
    let (bg, fg, border) = match variant {
        ButtonVariant::Primary => (palette.accent, palette.on_accent, palette.accent),
        ButtonVariant::Secondary => (palette.surface, palette.text, palette.line),
        ButtonVariant::Ghost => (palette.canvas, palette.muted, palette.line),
        ButtonVariant::Danger => (palette.danger, palette.on_danger(), palette.danger),
    };
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(label.clone())
        .h(px(32.0))
        .px(px(12.0))
        .rounded(px(RADIUS_CONTROL))
        .bg(rgb(bg))
        .border_1()
        .border_color(rgb(border))
        .text_size(px(TEXT_SUPPORTING))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(fg))
        .flex()
        .items_center()
        .justify_center()
        .when(enabled, |d| d.cursor_pointer().hover(|s| s.opacity(0.85)))
        .when(!enabled, |d| d.opacity(0.45))
        .on_click(move |ev, w, cx| {
            if enabled {
                on_click(ev, w, cx);
            }
        })
        .child(label)
}

pub fn choice_chip(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    palette: UiPalette,
    active: bool,
    enabled: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> Stateful<Div> {
    let id = id.into();
    let label = label.into();
    action_chip(id, label.clone(), palette, active)
        .role(Role::RadioButton)
        .aria_label(label)
        .aria_selected(active)
        .when(!enabled, |d| d.opacity(0.5))
        .on_click(move |ev, w, cx| {
            if enabled {
                on_click(ev, w, cx);
            }
        })
}

pub fn field_label(title: &str, hint: Option<&str>, palette: UiPalette) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(2.0))
        .child(
            div()
                .text_size(px(TEXT_LABEL))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(palette.text))
                .child(title.to_string()),
        )
        .when_some(hint, |d, h| {
            d.child(
                div()
                    .text_size(px(TEXT_SUPPORTING))
                    .text_color(rgb(palette.muted))
                    .child(h.to_string()),
            )
        })
}

pub fn key_value_info_row(label: &str, value: &str, mono: bool, palette: UiPalette) -> Div {
    div()
        .w_full()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(16.0))
        .child(
            div()
                .text_size(px(TEXT_BODY))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(palette.text))
                .child(label.to_string()),
        )
        .child(
            div()
                .when(mono, |d| d.font_family(FONT_MONO).text_size(px(TEXT_TECHNICAL)))
                .when(!mono, |d| d.text_size(px(TEXT_BODY)))
                .text_color(rgb(palette.muted))
                .child(value.to_string()),
        )
}

pub fn disconnected_banner(message: &str, palette: UiPalette) -> Div {
    card(palette)
        .border_color(rgb(palette.warning))
        .child(
            div()
                .text_size(px(TEXT_SECTION))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(palette.text))
                .child("Lever is not running"),
        )
        .child(
            div()
                .text_size(px(TEXT_SUPPORTING))
                .text_color(rgb(palette.muted))
                .child(message.to_string()),
        )
}
