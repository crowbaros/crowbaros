// SPDX-License-Identifier: MIT
use crate::state::LeverSettingsState;
use crate::view::LeverSettingsView;
use crate::view::widgets::{WidgetCtx, attach_activation, hairline, harness_icon, has_twin, status_line, switch};
use crowbar_ui::{FONT_MONO, TEXT_BODY, TEXT_LABEL, TEXT_TECHNICAL, UiPalette};
use gpui::{Context, FontWeight, Role, Window, div, prelude::*, px, rgb};

pub(super) fn render_left_rail(
    view: &LeverSettingsView,
    state: &LeverSettingsState,
    palette: UiPalette,
    window: &Window,
    cx: &mut Context<LeverSettingsView>,
) -> gpui::Stateful<gpui::Div> {
    let connected = state.connected;
    let mut rail = div()
        .id("harnesses-list-scroll")
        .w(px(244.0))
        .flex_none()
        .h_full()
        .overflow_y_scroll()
        .bg(rgb(palette.canvas))
        .flex()
        .flex_col();

    for (idx, inst) in state.snapshot().instances.iter().enumerate() {
        if idx > 0 {
            rail = rail.child(hairline(palette));
        }
        let id = inst.config.id.clone();
        let selected = state.add_wizard.is_none() && state.selected_id.as_deref() == Some(id.as_str());
        let id_select = id.clone();
        let id_toggle = id.clone();
        let next_enabled = !inst.config.enabled;
        let version_text = inst.version.as_deref().map(|v| format!("v{v}"));
        let row_id = format!("harness-row-{id}");
        let row_focus = view.focus_for(&row_id, cx);
        let row_focused = row_focus.is_focused(window);
        let sw_id = format!("harness-switch-{id}");
        let sw_focus = view.focus_for(&sw_id, cx);
        let sw_focused = sw_focus.is_focused(window);

        let row = div()
            .id(row_id)
            .role(Role::ListItem)
            .aria_label(format!("{}, {}", inst.config.name, state.instance_label(&id)))
            .aria_selected(selected)
            .w_full()
            .px(px(14.0))
            .py(px(12.0))
            .when(selected, |d| d.bg(rgb(palette.surface)))
            .when(!selected, |d| d.hover(move |s| s.bg(rgb(palette.surface))))
            .cursor_pointer()
            .flex()
            .items_center()
            .gap(px(10.0))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .when(!inst.config.enabled && !selected, |d| d.opacity(0.6))
                    .flex()
                    .items_start()
                    .gap(px(10.0))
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
                                    .flex()
                                    .items_baseline()
                                    .gap(px(6.0))
                                    .child(
                                        div()
                                            .text_size(px(TEXT_LABEL))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(rgb(palette.text))
                                            .truncate()
                                            .child(inst.config.name.clone()),
                                    )
                                    .when_some(version_text, |d, v| {
                                        d.child(
                                            div()
                                                .flex_none()
                                                .font_family(FONT_MONO)
                                                .text_size(px(TEXT_TECHNICAL))
                                                .text_color(rgb(palette.muted))
                                                .child(v),
                                        )
                                    }),
                            )
                            .child(status_line(inst, state.instance_label(&id), palette)),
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
                    this.color_picker_open = false;
                    this.adding_env = false;
                    this.new_env_sensitive = false;
                    this.adding_model = false;
                    this.clear_secret_inputs(cx);
                    this.sync_detail_inputs(cx);
                }
                cx.notify();
            }),
        ));
    }

    if !state.snapshot().instances.is_empty() {
        rail = rail.child(hairline(palette));
    }
    let add_list_focus = view.focus_for("harness-list-add", cx);
    let add_list_focused = add_list_focus.is_focused(window);
    let add_row = div()
        .id("harness-list-add")
        .role(Role::Button)
        .aria_label("Add harness")
        .w_full()
        .px(px(14.0))
        .py(px(12.0))
        .flex()
        .items_center()
        .gap(px(10.0))
        .text_size(px(TEXT_BODY))
        .text_color(rgb(palette.muted))
        .when(connected, |d| {
            d.cursor_pointer()
                .hover(move |s| s.bg(rgb(palette.surface)).text_color(rgb(palette.text)))
        })
        .when(!connected, |d| d.opacity(0.45))
        .child("+")
        .child("Add harness");
    rail = rail.child(attach_activation(
        add_row,
        &add_list_focus,
        add_list_focused,
        connected,
        false,
        palette,
        view.action_cb(cx, |this, _, cx| {
            this.open_add_wizard(cx);
            cx.notify();
        }),
    ));

    rail
}
