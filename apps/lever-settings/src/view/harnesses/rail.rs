// SPDX-License-Identifier: MIT
use crate::state::LeverSettingsState;
use crate::view::LeverSettingsView;
use crate::view::widgets::{WidgetCtx, attach_activation, harness_icon, has_twin, status_line, switch};
use crowbar_protocol::lever::InstanceState;
use crowbar_ui::{RADIUS_CONTROL, TEXT_LABEL, UiPalette};
use gpui::{Context, FontWeight, Role, Window, div, prelude::*, px, rgb};

pub(super) fn render_left_rail(
    view: &LeverSettingsView,
    state: &LeverSettingsState,
    palette: UiPalette,
    window: &mut Window,
    cx: &mut Context<LeverSettingsView>,
) -> gpui::Stateful<gpui::Div> {
    let connected = state.connected;
    let mut rail = crate::view::widgets::scrollable(palette, "harnesses-list-scroll", None, window, cx)
        .w((window.viewport_size().width * 0.235).clamp(px(188.), px(232.)))
        .flex_none()
        .h_full()
        .gap(px(4.))
        .flex()
        .flex_col();

    for inst in &state.snapshot().instances {
        let id = inst.config.id.clone();
        let selected = state.selected_id.as_deref() == Some(id.as_str());
        let id_select = id.clone();
        let id_toggle = id.clone();
        let next_enabled = !inst.config.enabled;
        let label = state.instance_label(&id);
        let short = if state.install.as_ref().is_some_and(|run| run.expected.id == id) {
            label.as_str()
        } else {
            match inst.state {
                InstanceState::Off if !inst.installed => "Not installed",
                InstanceState::UnsupportedVersion => "Update needed",
                InstanceState::SignedIn => "Signed in",
                _ => label.as_str(),
            }
        };
        let version = inst
            .version
            .as_ref()
            .map_or_else(String::new, |v| format!(", version {v}"));
        let row_id = format!("harness-row-{id}");
        let row_focus = view.focus_for(&row_id, cx);
        let row_focused = row_focus.is_focused(window);
        let sw_id = format!("harness-switch-{id}");
        let sw_focus = view.focus_for(&sw_id, cx);
        let sw_focused = sw_focus.is_focused(window);

        let row = div()
            .id(row_id)
            .role(Role::ListItem)
            .aria_label(format!("{}, {id}, {label}{version}", inst.config.name))
            .tooltip(crate::view::widgets::tip(
                format!("{} · {id}\n{label}{version}", inst.config.name),
                palette,
            ))
            .aria_selected(selected)
            .w_full()
            .flex_none()
            .rounded(px(RADIUS_CONTROL))
            .px(px(10.0))
            .py(px(10.0))
            .when(selected, |d| d.bg(gpui::rgba(palette.selection_bg())))
            .when(!selected, |d| d.hover(move |s| s.bg(rgb(palette.surface))))
            .cursor_pointer()
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_start()
                    .gap(px(8.0))
                    .child(div().pt(px(2.0)).child(harness_icon(
                        inst.config.kind,
                        &inst.config.accent,
                        has_twin(inst, &state.snapshot().instances),
                        20.0,
                        if selected { palette.surface } else { palette.canvas },
                        palette,
                    )))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .w_full()
                                    .text_size(px(TEXT_LABEL))
                                    .font_weight(if selected {
                                        FontWeight::BOLD
                                    } else {
                                        FontWeight::SEMIBOLD
                                    })
                                    .text_color(rgb(palette.text))
                                    .truncate()
                                    .text_ellipsis_middle()
                                    .child(inst.config.name.clone()),
                            )
                            .child(status_line(inst, short.to_string(), palette)),
                    ),
            )
            .child(switch(
                sw_id,
                format!("Enable {}", inst.config.name),
                inst.config.enabled,
                connected,
                WidgetCtx::new(&sw_focus, sw_focused, palette),
                view.action_cb(cx, move |this, _, cx| {
                    if this
                        .state
                        .toggle_instance_enabled(&id_toggle, next_enabled, this.backend.as_ref())
                        && next_enabled
                    {
                        this.spawn_preload_selected_models(cx);
                    }
                    cx.notify();
                }),
            ));

        rail = rail.child(attach_activation(
            row,
            &row_focus,
            row_focused,
            true,
            false,
            palette,
            view.action_cb(cx, move |this, _, cx| {
                if this.state.select_instance_local(&id_select) {
                    this.spawn_preload_selected_models(cx);
                    this.discard_editor(cx);
                    this.sync_detail_inputs(cx);
                }
                cx.notify();
            }),
        ));
    }

    rail
}
