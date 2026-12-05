// SPDX-License-Identifier: MIT
//! The General page: two quiet grouped lists — Agent's surface (segmented
//! Docked/Window toggle + width select) and Lever (version + settings file).

use crate::drawer_place::WIDTH_PRESETS;
use crate::state::LeverSettingsState;
use crate::view::widgets::{
    disconnected_notice, hairline, mono_value, select_option, select_trigger, settings_group, settings_row,
};
use crate::view::{Dropdown, LeverSettingsView};
use crowbar_ui::{RADIUS_CONTROL, TEXT_SECTION, UiPalette};
use gpui::{Context, FontWeight, IntoElement, Window, div, prelude::*, px, rgb};

pub fn render_general(
    view: &LeverSettingsView,
    state: &LeverSettingsState,
    palette: UiPalette,
    _window: &mut Window,
    cx: &mut Context<LeverSettingsView>,
) -> impl IntoElement {
    let enabled = state.connected;
    let place = state.drawer_place;
    let width_pct = place.width_percent();
    let open = view.open_dropdown;

    let width_label = WIDTH_PRESETS
        .iter()
        .find(|(_, preset)| place.preset_matches(*preset))
        .map(|(label, _)| (*label).to_string())
        .unwrap_or_else(|| format!("Custom ({width_pct}%)"));

    let open_as_label = if place.popped {
        "Popped-out window"
    } else {
        "Docked drawer"
    };

    let mut surface_group = settings_group(palette).child(settings_row(
        "Open as",
        Some("Show the Agent's surface as a docked drawer or a window of its own."),
        select_trigger(
            "general-surface-select",
            "How the Agent's surface opens",
            open_as_label,
            open == Some(Dropdown::GeneralSurface),
            enabled,
            palette,
            cx.listener(|this, _, _, cx| {
                this.toggle_dropdown(Dropdown::GeneralSurface);
                cx.notify();
            }),
        ),
        palette,
    ));

    if open == Some(Dropdown::GeneralSurface) && enabled {
        let menu = div()
            .min_w(px(200.0))
            .p(px(4.0))
            .rounded(px(RADIUS_CONTROL))
            .bg(rgb(palette.canvas))
            .border_1()
            .border_color(rgb(palette.line))
            .flex()
            .flex_col()
            .gap(px(2.0))
            .child(select_option(
                "general-surface-docked",
                "Docked drawer",
                !place.popped,
                palette,
                cx.listener(|this, _, _, cx| {
                    this.open_dropdown = None;
                    this.state.set_drawer_popped(false, this.backend.as_ref());
                    cx.notify();
                }),
            ))
            .child(select_option(
                "general-surface-popped",
                "Popped-out window",
                place.popped,
                palette,
                cx.listener(|this, _, _, cx| {
                    this.open_dropdown = None;
                    this.state.set_drawer_popped(true, this.backend.as_ref());
                    cx.notify();
                }),
            ));
        surface_group = surface_group.child(
            div()
                .w_full()
                .px(px(16.0))
                .pb(px(12.0))
                .flex()
                .justify_end()
                .child(menu),
        );
    }

    surface_group = surface_group.child(hairline(palette)).child(settings_row(
        "Drawer width",
        Some("How much of the display the docked drawer takes."),
        select_trigger(
            "general-width-select",
            "Agent's surface drawer width",
            width_label,
            open == Some(Dropdown::GeneralWidth),
            enabled,
            palette,
            cx.listener(|this, _, _, cx| {
                this.toggle_dropdown(Dropdown::GeneralWidth);
                cx.notify();
            }),
        ),
        palette,
    ));

    if open == Some(Dropdown::GeneralWidth) && enabled {
        let mut menu = div()
            .min_w(px(200.0))
            .p(px(4.0))
            .rounded(px(RADIUS_CONTROL))
            .bg(rgb(palette.canvas))
            .border_1()
            .border_color(rgb(palette.line))
            .flex()
            .flex_col()
            .gap(px(2.0));
        for (idx, (label, preset)) in WIDTH_PRESETS.iter().enumerate() {
            let preset_val = *preset;
            menu = menu.child(select_option(
                format!("general-width-opt-{idx}"),
                *label,
                place.preset_matches(preset_val),
                palette,
                cx.listener(move |this, _, _, cx| {
                    this.open_dropdown = None;
                    this.state.set_drawer_fraction(preset_val, this.backend.as_ref());
                    cx.notify();
                }),
            ));
        }
        surface_group = surface_group.child(
            div()
                .w_full()
                .px(px(16.0))
                .pb(px(12.0))
                .flex()
                .justify_end()
                .child(menu),
        );
    }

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

    let lever_group = settings_group(palette)
        .child(settings_row(
            "Version",
            None,
            mono_value(version.to_string(), palette),
            palette,
        ))
        .child(hairline(palette))
        .child(settings_row(
            "Settings file",
            Some("Watched live; edits apply without a restart."),
            mono_value(settings_path.to_string(), palette),
            palette,
        ));

    div()
        .w_full()
        .max_w(px(680.0))
        .flex()
        .flex_col()
        .gap(px(20.0))
        .when(!state.connected, |d| {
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
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(
                    div()
                        .text_size(px(TEXT_SECTION))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(palette.text))
                        .child("Agent's surface"),
                )
                .child(surface_group),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(
                    div()
                        .text_size(px(TEXT_SECTION))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(palette.text))
                        .child("Lever"),
                )
                .child(lever_group),
        )
}
