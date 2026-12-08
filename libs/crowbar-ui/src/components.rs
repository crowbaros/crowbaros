// SPDX-License-Identifier: MIT
//! Standard themed CrowbarOS GPUI UI primitives following `DESIGN.md`.

use crate::{
    RADIUS_CARD, RADIUS_CONTROL, RADIUS_PREVIEW, TEXT_LABEL, TEXT_SECTION, TEXT_SUPPORTING, TEXT_TECHNICAL,
    TITLEBAR_HEIGHT, UiPalette,
};
use gpui::{
    App, Div, ElementId, FocusHandle, FontWeight, IntoElement, KeyDownEvent, MouseButton, Role, SharedString, Stateful,
    Window, div, prelude::*, px, rgb, rgba, transparent_black,
};
use std::rc::Rc;

/// Visual intent variants for [`button`] and [`action_button`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ButtonVariant {
    Primary,
    Secondary,
    Ghost,
    Danger,
}

/// Whether `event` is a fresh, unmodified Enter or Space press that should activate a focused control.
///
/// Key-repeat events (`is_held == true`) are ignored so holding Enter/Space cannot fire a button
/// repeatedly or activate a second button after focus moves.
pub fn is_activate_key(event: &KeyDownEvent) -> bool {
    !event.is_held && !event.keystroke.modifiers.modified() && matches!(event.keystroke.key.as_str(), "enter" | "space")
}

/// Attach pointer click and keyboard (`Enter`/`Space`) activation to any stateful GPUI element.
///
/// GPUI synthesizes a keyboard [`gpui::ClickEvent`] on Enter/Space key-up for focused clickable
/// elements; `bind_activate` filters those out in `on_click` so `on_key_down` is the single
/// keyboard activation path (preventing double activation and preventing a key-up from firing on
/// a button that just received focus during key-down).
///
/// When `enabled` is `false`, neither click nor key handlers are attached.
pub fn bind_activate<F>(el: Stateful<Div>, enabled: bool, on_activate: F) -> Stateful<Div>
where
    F: Fn(&mut Window, &mut App) + 'static,
{
    if !enabled {
        return el;
    }
    let click_cb = Rc::new(on_activate);
    let key_cb = click_cb.clone();
    el.on_click(move |event, window, cx| {
        if !event.is_keyboard() {
            click_cb(window, cx);
        }
    })
    .on_key_down(move |event, window, cx| {
        if is_activate_key(event) {
            cx.stop_propagation();
            key_cb(window, cx);
        }
    })
}

/// Standard CrowbarOS button (`DESIGN.md`: 40px height, 10px radius, 2px border,
/// dashed focus border vs solid resting border, Manrope 13px SemiBold).
///
/// `focus_handle` accepts either `&FocusHandle` or `Option<&FocusHandle>` (e.g. `None`).
pub fn button<'a>(
    id: impl Into<ElementId>,
    focus_handle: impl Into<Option<&'a FocusHandle>>,
    label: impl Into<SharedString>,
    palette: UiPalette,
    window: &Window,
    variant: ButtonVariant,
    enabled: bool,
) -> Stateful<Div> {
    let focus_handle = focus_handle.into();
    let focused = focus_handle.is_some_and(|h| h.is_focused(window));
    let label = label.into();

    let base = div()
        .id(id)
        .role(Role::Button)
        .aria_label(label.clone())
        .aria_disabled(!enabled)
        .when_some(focus_handle, gpui::InteractiveElement::track_focus)
        .flex()
        .items_center()
        .justify_center()
        .h(px(40.))
        .px_4()
        .rounded(px(RADIUS_CONTROL))
        .border_2()
        .when(focused, gpui::Styled::border_dashed)
        .text_size(px(TEXT_LABEL))
        .font_weight(FontWeight::SEMIBOLD);

    let styled = match variant {
        ButtonVariant::Primary => base
            .border_color(rgb(if focused { palette.on_accent } else { palette.accent }))
            .bg(rgb(palette.accent))
            .text_color(rgb(palette.on_accent))
            .when(enabled, |d| d.cursor_pointer().hover(|s| s.opacity(0.85))),
        ButtonVariant::Secondary => base
            .border_color(rgb(if focused { palette.focus } else { palette.line }))
            .bg(rgb(palette.surface))
            .text_color(rgb(palette.text))
            .when(enabled, |d| d.cursor_pointer().hover(|s| s.opacity(0.85))),
        ButtonVariant::Ghost => base
            .border_color(if focused {
                rgb(palette.focus).into()
            } else {
                transparent_black()
            })
            .text_color(rgb(palette.text))
            .when(enabled, |d| {
                d.cursor_pointer()
                    .hover(move |s| s.bg(rgb(palette.surface)).opacity(0.9))
            }),
        ButtonVariant::Danger => {
            let on_danger = palette.on_danger();
            base.border_color(rgb(if focused { on_danger } else { palette.danger }))
                .bg(rgb(palette.danger))
                .text_color(rgb(on_danger))
                .when(enabled, |d| d.cursor_pointer().hover(|s| s.opacity(0.85)))
        }
    };

    styled.when(!enabled, |d| d.opacity(0.5)).child(label)
}

/// Keyboard-activatable (`Enter`/`Space`) and clickable CrowbarOS [`button`].
#[expect(
    clippy::too_many_arguments,
    reason = "each argument mirrors a button property directly"
)]
pub fn action_button<'a, F>(
    id: impl Into<ElementId>,
    focus_handle: impl Into<Option<&'a FocusHandle>>,
    label: impl Into<SharedString>,
    palette: UiPalette,
    window: &Window,
    variant: ButtonVariant,
    enabled: bool,
    on_activate: F,
) -> Stateful<Div>
where
    F: Fn(&mut Window, &mut App) + 'static,
{
    bind_activate(
        button(id, focus_handle, label, palette, window, variant, enabled),
        enabled,
        on_activate,
    )
}

/// Compact toggleable action / filter chip (32px height, 10px radius, 2px border).
pub fn action_chip(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    palette: UiPalette,
    active: bool,
) -> Stateful<Div> {
    let label = label.into();
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(label.clone())
        .h(px(32.))
        .px_3()
        .rounded(px(RADIUS_CONTROL))
        .border_2()
        .border_color(rgb(if active { palette.accent } else { palette.line }))
        .bg(rgb(if active { palette.accent } else { palette.surface }))
        .text_color(rgb(if active { palette.on_accent } else { palette.text }))
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(TEXT_SUPPORTING))
        .font_weight(FontWeight::SEMIBOLD)
        .cursor_pointer()
        .hover(|s| s.opacity(0.86))
        .child(label)
}

/// Standard 48px native window titlebar with a left-draggable title region
/// (`window.start_window_move()`) and a right-aligned close/action slot.
pub fn titlebar(title: impl Into<SharedString>, close_button: impl IntoElement, palette: UiPalette) -> Div {
    div()
        .h(px(TITLEBAR_HEIGHT))
        .flex_shrink_0()
        .px_4()
        .flex()
        .items_center()
        .justify_between()
        .bg(rgb(palette.surface))
        .border_b_1()
        .border_color(rgb(palette.line))
        .child(
            div()
                .flex_1()
                .h_full()
                .flex()
                .items_center()
                .text_size(px(TEXT_LABEL))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(palette.text))
                .on_mouse_down(MouseButton::Left, |_, window, _| window.start_window_move())
                .child(title.into()),
        )
        .child(close_button)
}

/// Standard navigation sidebar (`DESIGN.md`: 176px width, surface fill, right 1px divider).
pub fn sidebar(width: f32, palette: UiPalette) -> Div {
    div()
        .w(px(width))
        .flex_shrink_0()
        .bg(rgb(palette.surface))
        .border_r_1()
        .border_color(rgb(palette.line))
        .p_4()
        .flex()
        .flex_col()
        .gap_2()
}

/// Standard surface card (`DESIGN.md`: 12px radius, surface fill, 1px hairline border, padding).
pub fn card(palette: UiPalette) -> Div {
    div()
        .p_4()
        .rounded(px(RADIUS_CARD))
        .bg(rgb(palette.surface))
        .border_1()
        .border_color(rgb(palette.line))
        .flex()
        .flex_col()
        .gap_3()
}

/// Section heading (`DESIGN.md`: 14px SemiBold title + optional 12px muted subtitle).
pub fn section_header(title: impl Into<SharedString>, subtitle: Option<&str>, palette: UiPalette) -> Div {
    let mut header = div().flex().flex_col().gap_1().child(
        div()
            .text_size(px(TEXT_SECTION))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(rgb(palette.text))
            .child(title.into()),
    );
    if let Some(sub) = subtitle {
        header = header.child(
            div()
                .text_size(px(TEXT_SUPPORTING))
                .text_color(rgb(palette.muted))
                .child(sub.to_string()),
        );
    }
    header
}

/// Compact status/category pill badge (`6px` radius, `11px` SemiBold).
pub fn badge(label: impl Into<SharedString>, palette: UiPalette, accent: bool) -> Div {
    div()
        .px_2()
        .py(px(2.))
        .rounded(px(RADIUS_PREVIEW))
        .bg(rgb(if accent { palette.accent } else { palette.canvas }))
        .border_1()
        .border_color(rgb(if accent { palette.accent } else { palette.line }))
        .text_size(px(TEXT_TECHNICAL))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(if accent { palette.on_accent } else { palette.muted }))
        .child(label.into())
}

/// Horizontal row of crisp circular color swatches for theme cards and color pickers.
pub fn swatch_strip(colors: &[u32], size_px: f32) -> Div {
    let size_px = size_px.max(4.0);
    let gap = (size_px * 0.3).clamp(3.0, 8.0);
    div()
        .flex()
        .items_center()
        .gap(px(gap))
        .children(colors.iter().copied().map(|color| {
            div()
                .size(px(size_px))
                .flex_shrink_0()
                .rounded_full()
                .bg(rgb(color & 0x00ff_ffff))
                .border_1()
                .border_color(rgba(0x80808055))
        }))
}

/// Full-width 1px hairline divider using the palette's line role.
pub fn divider(palette: UiPalette) -> Div {
    div().w_full().h(px(1.)).flex_shrink_0().bg(rgb(palette.line))
}

/// Stable bottom footer bar (`DESIGN.md`: `save-footer`, 24px × 16px padding, top divider,
/// left-aligned supporting status text). Append action buttons directly via `.child(...)`.
///
/// The default `palette.muted` text color is set on the outer container so callers can override
/// status text styling (e.g. `.text_color(rgb(p.danger))` for errors) while child buttons keep
/// their own explicit foreground colors.
pub fn status_footer(status_text: impl Into<SharedString>, palette: UiPalette) -> Div {
    div()
        .flex_shrink_0()
        .px_6()
        .py_4()
        .border_t_1()
        .border_color(rgb(palette.line))
        .bg(rgb(palette.canvas))
        .text_color(rgb(palette.muted))
        .flex()
        .items_center()
        .gap_3()
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .text_size(px(TEXT_SUPPORTING))
                .child(status_text.into()),
        )
}

/// Confirmation footer bar built on [`status_footer`] with left-aligned confirmation message
/// and caller-provided cancel and confirm buttons.
pub fn confirm_bar(
    message: impl Into<SharedString>,
    palette: UiPalette,
    cancel_button: impl IntoElement,
    confirm_button: impl IntoElement,
) -> Div {
    status_footer(message, palette)
        .child(cancel_button)
        .child(confirm_button)
}

/// Compact horizontal inline prompt bar (`surface_elevated` background, 1px hairline borders,
/// leading label, and caller-provided input/action children).
pub fn prompt_bar(label: impl Into<SharedString>, palette: UiPalette) -> Div {
    div()
        .flex_shrink_0()
        .flex()
        .items_center()
        .gap_3()
        .px_4()
        .py_2()
        .bg(rgb(palette.surface_elevated))
        .border_b_1()
        .border_color(rgb(palette.line))
        .text_size(px(TEXT_LABEL))
        .text_color(rgb(palette.text))
        .child(
            div()
                .flex_shrink_0()
                .font_weight(FontWeight::SEMIBOLD)
                .child(label.into()),
        )
}

/// Pill switch visual matching Studio Settings' toggle rows.
pub fn toggle_pill(value: bool, palette: UiPalette) -> Div {
    div()
        .w(px(44.))
        .h(px(26.))
        .px(px(3.))
        .flex()
        .items_center()
        .rounded_full()
        .bg(rgb(if value { palette.accent } else { palette.line }))
        .when(value, gpui::Styled::justify_end)
        .child(
            div()
                .size(px(20.))
                .rounded_full()
                .bg(rgb(if value { palette.on_accent } else { palette.text })),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Context, Entity, KeyUpEvent, Keystroke, TestAppContext, VisualTestContext};
    use std::cell::Cell;

    struct ButtonHost {
        enabled_handle: FocusHandle,
        disabled_handle: FocusHandle,
        shift_focus_handle: FocusHandle,
        target_handle: FocusHandle,
        enabled_hits: Rc<Cell<usize>>,
        disabled_hits: Rc<Cell<usize>>,
        shift_focus_hits: Rc<Cell<usize>>,
        target_hits: Rc<Cell<usize>>,
    }

    impl Render for ButtonHost {
        fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let p = UiPalette::default();
            let hits = self.enabled_hits.clone();
            let dhits = self.disabled_hits.clone();
            let sf_hits = self.shift_focus_hits.clone();
            let target_h = self.target_handle.clone();
            let thits = self.target_hits.clone();
            div()
                .child(action_button(
                    "enabled-btn",
                    &self.enabled_handle,
                    "Save",
                    p,
                    window,
                    ButtonVariant::Primary,
                    true,
                    move |_, _| hits.set(hits.get() + 1),
                ))
                .child(action_button(
                    "disabled-btn",
                    &self.disabled_handle,
                    "Disabled",
                    p,
                    window,
                    ButtonVariant::Secondary,
                    false,
                    move |_, _| dhits.set(dhits.get() + 1),
                ))
                .child(action_button(
                    "shift-focus-btn",
                    &self.shift_focus_handle,
                    "Close",
                    p,
                    window,
                    ButtonVariant::Secondary,
                    true,
                    move |window, cx| {
                        sf_hits.set(sf_hits.get() + 1);
                        window.focus(&target_h, cx);
                    },
                ))
                .child(action_button(
                    "target-btn",
                    &self.target_handle,
                    "Keep editing",
                    p,
                    window,
                    ButtonVariant::Primary,
                    true,
                    move |_, _| thits.set(thits.get() + 1),
                ))
        }
    }

    fn press_and_release(cx: &mut VisualTestContext, key: &'static str) {
        let keystroke = Keystroke::parse(key).unwrap();
        cx.simulate_event(KeyDownEvent {
            keystroke: keystroke.clone(),
            is_held: false,
            prefer_character_input: false,
        });
        cx.run_until_parked();
        cx.simulate_event(KeyUpEvent { keystroke });
        cx.run_until_parked();
    }

    #[gpui::test]
    fn action_button_activates_once_per_enter_or_space_and_ignores_modified_or_disabled(cx: &mut TestAppContext) {
        let enabled_hits = Rc::new(Cell::new(0));
        let disabled_hits = Rc::new(Cell::new(0));
        let shift_focus_hits = Rc::new(Cell::new(0));
        let target_hits = Rc::new(Cell::new(0));
        let eh = enabled_hits.clone();
        let dh = disabled_hits.clone();
        let sfh = shift_focus_hits.clone();
        let th = target_hits.clone();

        let (view, cx): (Entity<ButtonHost>, &mut VisualTestContext) = cx.add_window_view(|_, cx| ButtonHost {
            enabled_handle: cx.focus_handle().tab_stop(true),
            disabled_handle: cx.focus_handle().tab_stop(true),
            shift_focus_handle: cx.focus_handle().tab_stop(true),
            target_handle: cx.focus_handle().tab_stop(true),
            enabled_hits: eh,
            disabled_hits: dh,
            shift_focus_hits: sfh,
            target_hits: th,
        });

        cx.update(|window, cx| {
            let h = view.read(cx).enabled_handle.clone();
            window.focus(&h, cx);
        });
        cx.run_until_parked();

        press_and_release(cx, "enter");
        press_and_release(cx, "space");
        press_and_release(cx, "ctrl-enter");
        press_and_release(cx, "shift-enter");
        press_and_release(cx, "shift-space");
        assert_eq!(
            enabled_hits.get(),
            2,
            "enter and space each fire once; ctrl/shift modified keys ignored"
        );

        cx.update(|window, cx| {
            let h = view.read(cx).shift_focus_handle.clone();
            window.focus(&h, cx);
        });
        cx.run_until_parked();
        let enter = Keystroke::parse("enter").unwrap();
        cx.simulate_event(KeyDownEvent {
            keystroke: enter.clone(),
            is_held: false,
            prefer_character_input: false,
        });
        cx.run_until_parked();
        cx.simulate_event(KeyDownEvent {
            keystroke: enter.clone(),
            is_held: true,
            prefer_character_input: false,
        });
        cx.run_until_parked();
        cx.simulate_event(KeyUpEvent { keystroke: enter });
        cx.run_until_parked();
        assert_eq!(shift_focus_hits.get(), 1, "focused button fires once on key-down");
        assert_eq!(
            target_hits.get(),
            0,
            "newly focused button must not be activated by held Enter repeat or Enter key-up"
        );

        cx.update(|window, cx| {
            let h = view.read(cx).disabled_handle.clone();
            window.focus(&h, cx);
        });
        cx.run_until_parked();
        press_and_release(cx, "enter");
        press_and_release(cx, "space");
        assert_eq!(disabled_hits.get(), 0, "disabled button never activates");
    }
}
