// SPDX-License-Identifier: MIT
//! The General page: whether the Agent's surface opens docked or popped out,
//! its width, Lever's version, and the path of the settings file.

use crate::drawer_place::{MAX_FRACTION, MIN_FRACTION, WIDTH_PRESETS, WIDTH_STEP};
use crate::state::LeverSettingsState;
use crate::view::LeverSettingsView;
use crate::view::widgets::{choice_chip, compact_button, disconnected_banner, key_value_info_row};
use crowbar_ui::{
    ButtonVariant, FONT_MONO, TEXT_SUPPORTING, TEXT_TECHNICAL, TEXT_TITLE, UiPalette, card, divider, section_header,
};
use gpui::{Context, FontWeight, IntoElement, Window, div, prelude::*, px, rgb};

pub fn render_general(
    _view: &LeverSettingsView,
    state: &LeverSettingsState,
    palette: UiPalette,
    _window: &mut Window,
    cx: &mut Context<LeverSettingsView>,
) -> impl IntoElement {
    let enabled = state.connected;
    let place = state.drawer_place;
    let width_pct = place.width_percent();
    let can_narrow = enabled && place.effective_fraction() > MIN_FRACTION + 0.005;
    let can_widen = enabled && place.effective_fraction() < MAX_FRACTION - 0.005;

    let version = state
        .lever_version
        .as_deref()
        .filter(|v| !v.is_empty())
        .unwrap_or(if state.connected { "Unknown" } else { "Not running" });
    let settings_path = state
        .settings_path
        .as_deref()
        .filter(|p| !p.is_empty())
        .unwrap_or("~/.config/crowbaros/lever.json");

    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(20.0))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(
                    div()
                        .text_size(px(TEXT_TITLE))
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgb(palette.text))
                        .child("General"),
                )
                .child(
                    div()
                        .text_size(px(TEXT_SUPPORTING))
                        .text_color(rgb(palette.muted))
                        .child("How the Agent's surface opens, and where Lever keeps its settings."),
                ),
        )
        .when(!state.connected, |d| {
            d.child(disconnected_banner(
                state
                    .connection_error
                    .as_deref()
                    .unwrap_or("Lever is not running. Changes are disabled until Lever starts."),
                palette,
            ))
        })
        .child(
            card(palette)
                .child(section_header(
                    "Agent's surface",
                    Some("Applies to the Agent's drawer and its popped-out window."),
                    palette,
                ))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(8.0))
                        .child(
                            div()
                                .text_size(px(TEXT_SUPPORTING))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(palette.text))
                                .child("Open as"),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .gap(px(8.0))
                                .child(choice_chip(
                                    "general-surface-docked",
                                    "Docked drawer",
                                    palette,
                                    !place.popped,
                                    enabled,
                                    cx.listener(|this, _, _, cx| {
                                        this.state.set_drawer_popped(false, this.backend.as_ref());
                                        cx.notify();
                                    }),
                                ))
                                .child(choice_chip(
                                    "general-surface-popped",
                                    "Popped-out window",
                                    palette,
                                    place.popped,
                                    enabled,
                                    cx.listener(|this, _, _, cx| {
                                        this.state.set_drawer_popped(true, this.backend.as_ref());
                                        cx.notify();
                                    }),
                                )),
                        ),
                )
                .child(divider(palette))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(8.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(
                                    div()
                                        .text_size(px(TEXT_SUPPORTING))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(rgb(palette.text))
                                        .child("Drawer width"),
                                )
                                .child(
                                    div()
                                        .font_family(FONT_MONO)
                                        .text_size(px(TEXT_TECHNICAL))
                                        .text_color(rgb(palette.muted))
                                        .child(if place.fraction.is_none() {
                                            format!("{width_pct}% of display (default)")
                                        } else {
                                            format!("{width_pct}% of display")
                                        }),
                                ),
                        )
                        .child({
                            let mut row = div().flex().flex_wrap().items_center().gap(px(8.0));
                            for (idx, (label, preset)) in WIDTH_PRESETS.iter().enumerate() {
                                let preset_val = *preset;
                                row = row.child(choice_chip(
                                    format!("general-width-preset-{idx}"),
                                    *label,
                                    palette,
                                    place.preset_matches(preset_val),
                                    enabled,
                                    cx.listener(move |this, _, _, cx| {
                                        this.state.set_drawer_fraction(preset_val, this.backend.as_ref());
                                        cx.notify();
                                    }),
                                ));
                            }
                            row = row
                                .child(compact_button(
                                    "general-width-narrower",
                                    "−4%",
                                    palette,
                                    ButtonVariant::Secondary,
                                    can_narrow,
                                    cx.listener(|this, _, _, cx| {
                                        this.state.step_drawer_width(-WIDTH_STEP, this.backend.as_ref());
                                        cx.notify();
                                    }),
                                ))
                                .child(compact_button(
                                    "general-width-wider",
                                    "+4%",
                                    palette,
                                    ButtonVariant::Secondary,
                                    can_widen,
                                    cx.listener(|this, _, _, cx| {
                                        this.state.step_drawer_width(WIDTH_STEP, this.backend.as_ref());
                                        cx.notify();
                                    }),
                                ));
                            row
                        }),
                ),
        )
        .child(
            card(palette)
                .child(section_header(
                    "Lever",
                    Some("Changes written directly to the settings file take effect without a restart."),
                    palette,
                ))
                .child(key_value_info_row("Lever version", version, true, palette))
                .child(divider(palette))
                .child(key_value_info_row("Settings file", settings_path, true, palette)),
        )
}
