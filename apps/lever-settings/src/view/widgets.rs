// SPDX-License-Identifier: MIT
//! Quiet, low-chrome UI primitives for Lever Settings using grouped hairline
//! settings rows and CrowbarOS's `DESIGN.md` palette. Every interactive control
//! is keyboard-focusable (Tab + Enter/Space) and sets AccessKit roles and
//! labels for Fulcrum.

use crate::state::{default_accent_for, parse_hex_color};
use crowbar_ipc::protocol::{HarnessInstanceStatus, HarnessKind, InstanceState};
use crowbar_ui::{
    FONT_MONO, RADIUS_CARD, RADIUS_CONTROL, TEXT_BODY, TEXT_LABEL, TEXT_SUPPORTING, TEXT_TECHNICAL, UiPalette,
    harness_marks,
};
use gpui::{
    Div, FocusHandle, FontWeight, KeyDownEvent, Role, SharedString, Stateful, Toggled, Window, div, img, prelude::*,
    px, rgb, svg,
};
use std::rc::Rc;

type ActivateCb = Rc<dyn Fn(&mut Window, &mut gpui::App)>;

/// Attaches mouse click + `Enter`/`Space` keyboard activation and a visible
/// 1px focus border (reserving a transparent 1px border when unfocused so focus
/// causes no layout shift).
pub fn attach_activation(
    el: Stateful<Div>,
    focus: &FocusHandle,
    focused: bool,
    enabled: bool,
    stop_prop: bool,
    palette: UiPalette,
    on_activate: impl Fn(&mut Window, &mut gpui::App) + 'static,
) -> Stateful<Div> {
    let el = el.border_1().border_color(if focused && enabled {
        rgb(palette.focus)
    } else {
        gpui::transparent_black().into()
    });
    attach_activation_custom_border(el, focus, enabled, stop_prop, on_activate)
}

/// Attaches mouse click + `Enter`/`Space` keyboard activation without altering
/// the caller's own border styling (used by swatches, buttons, and selects).
pub fn attach_activation_custom_border(
    el: Stateful<Div>,
    focus: &FocusHandle,
    enabled: bool,
    stop_prop: bool,
    on_activate: impl Fn(&mut Window, &mut gpui::App) + 'static,
) -> Stateful<Div> {
    let cb: ActivateCb = Rc::new(on_activate);
    let cb_click = Rc::clone(&cb);
    let cb_key = cb;
    el.when(enabled, |d| d.track_focus(focus))
        .on_click(move |_, window, cx| {
            if stop_prop {
                cx.stop_propagation();
            }
            if enabled {
                cb_click(window, cx);
            }
        })
        .on_key_down(move |ev: &KeyDownEvent, window, cx| {
            if enabled && matches!(ev.keystroke.key.as_str(), "enter" | "space") {
                cx.stop_propagation();
                cb_key(window, cx);
            }
        })
}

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

/// A harness's icon, `size_px` high: its kind's mark in the mark's own
/// colour, as the shell draws it, or, for a kind with no mark, its letters
/// on the accent. `twin` says another of the person's harnesses is of the
/// same kind, so a mark carries the accent at its corner to tell the two
/// apart; `ground` is what the icon is drawn on, which rings that accent.
pub fn harness_icon(kind: HarnessKind, accent: &str, twin: bool, size_px: f32, ground: u32, palette: UiPalette) -> Div {
    let Some(mark) = harness_marks::for_kind(kind.as_str()) else {
        let bg = accent_u32(accent, kind);
        let fg = contrast_fg(bg);
        return div()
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
            .child(harness_monogram(kind));
    };
    let art = match mark.fill(palette.is_dark) {
        Some(fill) => svg()
            .path(mark.path)
            .size(px(size_px))
            .text_color(rgb(fill))
            .into_any_element(),
        None => img(mark.path).size(px(size_px)).into_any_element(),
    };
    let dot = (size_px * 0.4).max(6.0);
    div()
        .relative()
        .flex_none()
        .size(px(size_px))
        .child(art)
        .when(twin, |icon| {
            icon.child(
                div()
                    .absolute()
                    .right(px(-2.0))
                    .bottom(px(-2.0))
                    .size(px(dot))
                    .rounded_full()
                    .bg(rgb(accent_u32(accent, kind)))
                    .border_1()
                    .border_color(rgb(ground)),
            )
        })
}

/// Whether another of `instances` is of the same kind as `inst`, so its icon
/// needs its accent beside the mark.
pub fn has_twin(inst: &HarnessInstanceStatus, instances: &[HarnessInstanceStatus]) -> bool {
    instances
        .iter()
        .any(|other| other.config.id != inst.config.id && other.config.kind == inst.config.kind)
}

pub fn state_tone(state: InstanceState, palette: UiPalette) -> u32 {
    match state {
        InstanceState::SignedIn | InstanceState::Ready => palette.success,
        InstanceState::NotSignedIn | InstanceState::Locked => palette.warning,
        InstanceState::UnsupportedVersion => palette.danger,
        InstanceState::Off | InstanceState::NotInstalled => palette.muted,
    }
}

/// An instance's state, with a dot where it has one, read as `label`.
pub fn status_line(status: &HarnessInstanceStatus, label: String, palette: UiPalette) -> Div {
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
                .child(label),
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
#[allow(clippy::too_many_arguments)]
pub fn switch(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    on: bool,
    enabled: bool,
    focus: &FocusHandle,
    focused: bool,
    palette: UiPalette,
    on_toggle: impl Fn(&mut Window, &mut gpui::App) + 'static,
) -> Stateful<Div> {
    let id = id.into();
    let label = label.into();
    let track_bg = if on { palette.accent } else { palette.canvas };
    let thumb_bg = if on { palette.on_accent } else { palette.muted };
    let border = if focused && enabled {
        palette.focus
    } else if on {
        palette.accent
    } else {
        palette.line
    };
    let toggled = if on { Toggled::True } else { Toggled::False };

    let el = div()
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
        .child(div().w(px(14.0)).h(px(14.0)).rounded_full().bg(rgb(thumb_bg)));
    attach_activation_custom_border(el, focus, enabled, true, on_toggle)
}

/// Quiet borderless ghost action (no heavy box around secondary/utility controls).
#[allow(clippy::too_many_arguments)]
pub fn ghost_action(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    danger: bool,
    enabled: bool,
    focus: &FocusHandle,
    focused: bool,
    palette: UiPalette,
    on_click: impl Fn(&mut Window, &mut gpui::App) + 'static,
) -> Stateful<Div> {
    let label = label.into();
    ghost_icon_action(
        id,
        label.clone(),
        label,
        danger,
        enabled,
        focus,
        focused,
        palette,
        on_click,
    )
}

/// Quiet borderless ghost action with an explicit AccessKit `aria_label` (used
/// for icon/glyph-only controls like `×`, `+`, `↺`, `↑`, `↓`).
#[allow(clippy::too_many_arguments)]
pub fn ghost_icon_action(
    id: impl Into<SharedString>,
    glyph: impl Into<SharedString>,
    aria_label: impl Into<SharedString>,
    danger: bool,
    enabled: bool,
    focus: &FocusHandle,
    focused: bool,
    palette: UiPalette,
    on_click: impl Fn(&mut Window, &mut gpui::App) + 'static,
) -> Stateful<Div> {
    let fg = if danger { palette.danger } else { palette.muted };
    let el = div()
        .id(id.into())
        .role(Role::Button)
        .aria_label(aria_label.into())
        .h(px(28.0))
        .px(px(8.0))
        .rounded(px(6.0))
        .border_1()
        .border_color(if focused && enabled {
            rgb(palette.focus)
        } else {
            gpui::transparent_black().into()
        })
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
        .child(glyph.into());
    attach_activation_custom_border(el, focus, enabled, false, on_click)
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
#[allow(clippy::too_many_arguments)]
pub fn subtle_button(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    primary: bool,
    danger: bool,
    enabled: bool,
    focus: &FocusHandle,
    focused: bool,
    palette: UiPalette,
    on_click: impl Fn(&mut Window, &mut gpui::App) + 'static,
) -> Stateful<Div> {
    let label = label.into();
    let (bg, fg, border) = if primary {
        (palette.accent, palette.on_accent, palette.accent)
    } else if danger {
        (palette.danger, palette.on_danger(), palette.danger)
    } else {
        (palette.canvas, palette.text, palette.line)
    };
    let el = div()
        .id(id.into())
        .role(Role::Button)
        .aria_label(label.clone())
        .h(px(30.0))
        .px(px(12.0))
        .rounded(px(8.0))
        .bg(rgb(bg))
        .border_1()
        .border_color(rgb(if focused && enabled { palette.focus } else { border }))
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(TEXT_SUPPORTING))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(fg))
        .when(enabled, |d| d.cursor_pointer().hover(|s| s.opacity(0.86)))
        .when(!enabled, |d| d.opacity(0.45))
        .child(label);
    attach_activation_custom_border(el, focus, enabled, false, on_click)
}

/// Clean single-trigger Select control (one quiet field showing current value + chevron).
#[allow(clippy::too_many_arguments)]
pub fn select_trigger(
    id: impl Into<SharedString>,
    aria_label: impl Into<SharedString>,
    value_label: impl Into<SharedString>,
    open: bool,
    enabled: bool,
    focus: &FocusHandle,
    focused: bool,
    palette: UiPalette,
    on_click: impl Fn(&mut Window, &mut gpui::App) + 'static,
) -> Stateful<Div> {
    let value_label = value_label.into();
    let el = div()
        .id(id.into())
        .role(Role::ComboBox)
        .aria_label(aria_label.into())
        .aria_value(value_label.clone())
        .aria_expanded(open)
        .min_w(px(196.0))
        .h(px(32.0))
        .px(px(10.0))
        .rounded(px(8.0))
        .bg(rgb(palette.canvas))
        .border_1()
        .border_color(rgb(if open || (focused && enabled) {
            palette.focus
        } else {
            palette.line
        }))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .when(enabled, |d| d.cursor_pointer().hover(|s| s.opacity(0.9)))
        .when(!enabled, |d| d.opacity(0.45))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(px(TEXT_BODY))
                .text_color(rgb(palette.text))
                .child(value_label),
        )
        .child(
            div()
                .flex_none()
                .text_size(px(11.0))
                .text_color(rgb(palette.muted))
                .child(if open { "▴" } else { "▾" }),
        );
    attach_activation_custom_border(el, focus, enabled, false, on_click)
}

#[allow(clippy::too_many_arguments)]
pub fn select_option(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    selected: bool,
    focus: &FocusHandle,
    focused: bool,
    palette: UiPalette,
    on_click: impl Fn(&mut Window, &mut gpui::App) + 'static,
) -> Stateful<Div> {
    let label = label.into();
    let el = div()
        .id(id.into())
        .role(Role::ListBoxOption)
        .aria_label(label.clone())
        .aria_selected(selected)
        .w_full()
        .h(px(30.0))
        .px(px(10.0))
        .rounded(px(6.0))
        .border_1()
        .border_color(if focused {
            rgb(palette.focus)
        } else {
            gpui::transparent_black().into()
        })
        .when(selected, |d| d.bg(rgb(palette.surface_elevated)))
        .cursor_pointer()
        .hover(move |s| s.bg(rgb(palette.surface)))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(10.0))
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
        });
    attach_activation_custom_border(el, focus, true, false, on_click)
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

#[cfg(test)]
mod tests {
    use super::*;

    fn instance(id: &str, kind: &str) -> HarnessInstanceStatus {
        serde_json::from_value(serde_json::json!({
            "id": id, "kind": kind, "name": id, "program": id, "state": "ready", "enabled": true,
        }))
        .unwrap()
    }

    #[test]
    fn a_harness_carries_its_accent_beside_its_mark_only_beside_another_of_its_kind() {
        let mut list = vec![instance("opencode", "opencode"), instance("claude-code", "claude-code")];
        assert!(!has_twin(&list[0], &list));
        assert!(!has_twin(&list[1], &list));
        list.push(instance("claude-work", "claude-code"));
        assert!(has_twin(&list[1], &list));
        assert!(has_twin(&list[2], &list));
        assert!(!has_twin(&list[0], &list), "OpenCode is still the only one");
    }

    #[test]
    fn the_kinds_with_a_mark_are_drawn_as_it_and_a_command_keeps_its_letters() {
        assert!(harness_marks::for_kind(HarnessKind::ClaudeCode.as_str()).is_some());
        assert!(harness_marks::for_kind(HarnessKind::OpenCode.as_str()).is_some());
        assert!(harness_marks::for_kind(HarnessKind::Acp.as_str()).is_none());
        assert_eq!(harness_monogram(HarnessKind::Acp), "ACP");
    }
}
