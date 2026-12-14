// SPDX-License-Identifier: MIT

use crate::drawer_place::{WIDTH_PRESETS, preset_matches};
use crate::state::LeverSettingsState;
use crate::view::widgets::{
    WidgetCtx, dropdown_box, dropdown_wrap, mono_value, page, page_title, select_option, select_trigger,
    settings_group, settings_row,
};
use crate::view::{Dropdown, LeverSettingsView};
use crowbar_ui::{TEXT_SECTION, UiPalette};
use gpui::{Context, FontWeight, IntoElement, Role, Window, div, prelude::*, px, rgb};

pub(crate) fn render_general(
    view: &LeverSettingsView,
    state: &LeverSettingsState,
    palette: UiPalette,
    window: &mut Window,
    cx: &mut Context<LeverSettingsView>,
) -> impl IntoElement {
    let enabled = state.connected;
    let place = state.drawer_place;
    let width_pct = place.width_percent();
    let open = view.open_dropdown;

    let width_label = WIDTH_PRESETS
        .iter()
        .find(|(_, preset)| preset_matches(place, *preset))
        .map_or_else(|| format!("Custom ({width_pct}%)"), |(label, _)| (*label).to_string());

    let open_as_label = if place.popped {
        "Popped-out window"
    } else {
        "Docked drawer"
    };

    let surface_focus = view.focus_for(Dropdown::GeneralSurface.trigger(), cx);
    let surface_focused = surface_focus.is_focused(window);
    let menu = if open == Some(Dropdown::GeneralSurface) && enabled {
        let docked_focus = view.focus_for("general-surface-docked", cx);
        let docked_focused = docked_focus.is_focused(window);
        let popped_focus = view.focus_for("general-surface-popped", cx);
        let popped_focused = popped_focus.is_focused(window);
        let menu = dropdown_box()
            .child(select_option(
                "general-surface-docked",
                "Docked drawer",
                !place.popped,
                WidgetCtx::new(&docked_focus, docked_focused, palette),
                view.action_cb(cx, |this, window, cx| {
                    this.close_dropdown(window, cx);
                    this.state.set_drawer_popped(false, this.backend.as_ref());
                    cx.notify();
                }),
            ))
            .child(select_option(
                "general-surface-popped",
                "Popped-out window",
                place.popped,
                WidgetCtx::new(&popped_focus, popped_focused, palette),
                view.action_cb(cx, |this, window, cx| {
                    this.close_dropdown(window, cx);
                    this.state.set_drawer_popped(true, this.backend.as_ref());
                    cx.notify();
                }),
            ));
        Some(menu)
    } else {
        None
    };
    let mut surface_group = settings_group(palette).child(settings_row(
        "Open as",
        Some("Choose a drawer or a separate window for the Agent."),
        dropdown_wrap(
            select_trigger(
                Dropdown::GeneralSurface.trigger(),
                "How the Agent's surface opens",
                open_as_label,
                open == Some(Dropdown::GeneralSurface),
                enabled,
                WidgetCtx::new(&surface_focus, surface_focused, palette),
                view.action_cb(cx, |this, _, cx| {
                    this.toggle_dropdown(Dropdown::GeneralSurface);
                    cx.notify();
                }),
            ),
            menu,
            view,
            window,
            cx,
        ),
        palette,
    ));

    let width_focus = view.focus_for(Dropdown::GeneralWidth.trigger(), cx);
    let width_focused = width_focus.is_focused(window);
    let menu = if open == Some(Dropdown::GeneralWidth) && enabled {
        let mut menu = dropdown_box();
        for (idx, (label, preset)) in WIDTH_PRESETS.iter().enumerate() {
            let preset_val = *preset;
            let opt_id = format!("general-width-opt-{idx}");
            let opt_focus = view.focus_for(&opt_id, cx);
            let opt_focused = opt_focus.is_focused(window);
            menu = menu.child(select_option(
                opt_id,
                *label,
                preset_matches(place, preset_val),
                WidgetCtx::new(&opt_focus, opt_focused, palette),
                view.action_cb(cx, move |this, window, cx| {
                    this.close_dropdown(window, cx);
                    this.state.set_drawer_fraction(preset_val, this.backend.as_ref());
                    cx.notify();
                }),
            ));
        }
        Some(menu)
    } else {
        None
    };
    surface_group = surface_group.child(settings_row(
        "Drawer width",
        Some("Share of the display used when docked."),
        dropdown_wrap(
            select_trigger(
                Dropdown::GeneralWidth.trigger(),
                "Agent's surface drawer width",
                width_label,
                open == Some(Dropdown::GeneralWidth),
                enabled,
                WidgetCtx::new(&width_focus, width_focused, palette),
                view.action_cb(cx, |this, _, cx| {
                    this.toggle_dropdown(Dropdown::GeneralWidth);
                    cx.notify();
                }),
            ),
            menu,
            view,
            window,
            cx,
        ),
        palette,
    ));

    let version = state
        .lever_version
        .as_deref()
        .filter(|v| !v.is_empty())
        .unwrap_or(if state.connected { "Unknown" } else { "Not running" });
    let settings_path = state
        .snapshot()
        .settings_path
        .as_deref()
        .filter(|p| !p.is_empty())
        .map_or_else(
            || {
                format!(
                    "~/{}/{}",
                    crowbar_fs::PERSON_CONFIG_DIR,
                    crowbar_protocol::lever::SETTINGS_FILE_NAME
                )
            },
            str::to_owned,
        );

    let value = |id: &'static str, text: String| {
        mono_value(text.clone(), palette)
            .id(id)
            .role(Role::Status)
            .aria_label(text.clone())
            .max_w(px(320.))
            .truncate()
            .text_ellipsis_middle()
            .when(text.len() > 42, |d| d.tooltip(crate::view::widgets::tip(text, palette)))
    };
    let lever_group = settings_group(palette)
        .child(settings_row(
            "Version",
            None,
            value("lever-version", version.to_string()),
            palette,
        ))
        .child(settings_row(
            "Settings file",
            Some("Changes take effect without restarting Lever."),
            value("settings-path", settings_path),
            palette,
        ));

    page(state, palette)
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(page_title("Agent’s surface", palette))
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
