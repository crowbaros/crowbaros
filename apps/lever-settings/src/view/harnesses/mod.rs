// SPDX-License-Identifier: MIT
//! The Harnesses page: a unified split panel (left instance rail + right
//! flat editor or 3-step Add harness wizard) using CrowbarOS's `DESIGN.md`
//! palette.

mod detail;
mod models;
mod rail;
mod wizard;

use crate::state::{ACCENT_SWATCHES, LeverSettingsState, parse_hex_color};
use crate::view::LeverSettingsView;
use crate::view::widgets::{
    WidgetCtx, attach_activation_custom_border, disconnected_notice, ghost_action, ghost_icon_action,
};
use crowbar_ui::{RADIUS_CARD, TEXT_BODY, TEXT_SUPPORTING, UiPalette};
use detail::render_instance_detail;
use gpui::{Context, Div, FontWeight, IntoElement, Role, Window, div, prelude::*, px, rgb};
use rail::render_left_rail;
use wizard::render_add_wizard;

pub(crate) fn render_harnesses(
    view: &LeverSettingsView,
    state: &LeverSettingsState,
    palette: UiPalette,
    window: &mut Window,
    cx: &mut Context<LeverSettingsView>,
) -> impl IntoElement {
    let connected = state.connected;
    if let Some(wizard) = state.add_wizard.as_ref() {
        return div()
            .size_full()
            .flex()
            .flex_col()
            .gap(px(12.))
            .when(!connected, |d| {
                d.child(disconnected_notice(
                    state
                        .connection_error
                        .as_deref()
                        .unwrap_or("Lever is not running. Changes are disabled until Lever starts."),
                    palette,
                ))
            })
            .child(render_add_wizard(view, wizard, connected, palette, window, cx));
    }
    let add_top_focus = view.focus_for("harnesses-add-top", cx);
    let add_top_focused = add_top_focus.is_focused(window);
    let check_focus = view.focus_for("harnesses-check-again", cx);
    let check_focused = check_focus.is_focused(window);

    div()
        .w_full()
        .h_full()
        .flex()
        .flex_col()
        .gap(px(12.0))
        .child(
            div()
                .w_full()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            div()
                                .text_size(px(16.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(palette.text))
                                .child("Harnesses"),
                        )
                        .child(ghost_icon_action(
                            "harnesses-add-top",
                            "+",
                            "Add harness",
                            false,
                            connected,
                            WidgetCtx::new(&add_top_focus, add_top_focused, palette),
                            view.action_cb(cx, |this, _, cx| {
                                this.open_add_wizard(cx);
                                cx.notify();
                            }),
                        )),
                )
                .child(ghost_action(
                    "harnesses-check-again",
                    if state.checking {
                        "Checking…"
                    } else {
                        "↻ Check again"
                    },
                    false,
                    connected && !state.checking,
                    WidgetCtx::new(&check_focus, check_focused, palette),
                    view.action_cb(cx, |this, _, cx| {
                        this.spawn_check_again(false, cx);
                    }),
                )),
        )
        .when(!connected, |d| {
            d.child(disconnected_notice(
                state
                    .connection_error
                    .as_deref()
                    .unwrap_or("Lever is not running. Changes are disabled until Lever starts."),
                palette,
            ))
        })
        .child(
            div()
                .flex_1()
                .min_h_0()
                .w_full()
                .rounded(px(RADIUS_CARD))
                .bg(rgb(palette.surface))
                .border_1()
                .border_color(rgb(palette.line))
                .overflow_hidden()
                .flex()
                .child(render_left_rail(view, state, palette, window, cx))
                .child(div().w(px(1.0)).h_full().bg(rgb(palette.line)).opacity(0.45))
                .child(
                    div()
                        .id("harnesses-detail-scroll")
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .overflow_y_scroll()
                        .child(if let Some(inst) = state.selected_instance() {
                            render_instance_detail(view, state, inst, palette, window, cx)
                        } else {
                            div()
                                .p(px(24.0))
                                .text_size(px(TEXT_BODY))
                                .text_color(rgb(palette.muted))
                                .child(if connected {
                                    "Select a harness on the left or add a new one."
                                } else {
                                    "Harnesses are unavailable while Lever is stopped."
                                })
                        }),
                ),
        )
}

pub(super) struct ColorStripSpec<'a> {
    pub(super) id_prefix: &'static str,
    pub(super) current_hex: &'a str,
    pub(super) input: gpui::Entity<crowbar_ui::TextInput>,
    pub(super) enabled: bool,
}

pub(super) fn render_inline_color_strip(
    view: &LeverSettingsView,
    strip: ColorStripSpec<'_>,
    palette: UiPalette,
    window: &Window,
    cx: &mut Context<LeverSettingsView>,
    on_pick: impl Fn(&mut LeverSettingsView, &'static str, &mut Context<LeverSettingsView>) + Copy + 'static,
) -> Div {
    let mut swatches = div().flex().items_center().gap(px(8.0));
    for (name, hex) in ACCENT_SWATCHES {
        let color_u32 = parse_hex_color(hex).unwrap_or(0x49d7e8);
        let active = strip.current_hex.eq_ignore_ascii_case(hex);
        let hex_val = *hex;
        let sw_id = format!("{}-{name}", strip.id_prefix);
        let sw_focus = view.focus_for(&sw_id, cx);
        let sw_focused = sw_focus.is_focused(window);
        let dot = div()
            .id(sw_id)
            .role(Role::RadioButton)
            .aria_label(format!("Accent colour {name}"))
            .aria_selected(active)
            .w(px(20.0))
            .h(px(20.0))
            .rounded_full()
            .bg(rgb(color_u32))
            .border_2()
            .border_color(rgb(if sw_focused && strip.enabled {
                palette.focus
            } else if active {
                palette.text
            } else {
                palette.canvas
            }))
            .when(strip.enabled, |d| d.cursor_pointer().hover(|s| s.opacity(0.85)));
        swatches = swatches.child(attach_activation_custom_border(
            dot,
            &sw_focus,
            strip.enabled,
            false,
            view.action_cb(cx, move |this, _, cx| on_pick(this, hex_val, cx)),
        ));
    }

    div()
        .w_full()
        .px(px(20.0))
        .py(px(10.0))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .child(
            div()
                .text_size(px(TEXT_SUPPORTING))
                .text_color(rgb(palette.muted))
                .child("Accent colour"),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(10.0))
                .child(swatches)
                .child(div().w(px(96.0)).child(strip.input)),
        )
}
