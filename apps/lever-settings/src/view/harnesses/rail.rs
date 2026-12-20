// SPDX-License-Identifier: MIT
use crate::state::LeverSettingsState;
use crate::view::LeverSettingsView;
use crate::view::widgets::{HarnessStatus, WidgetCtx, attach_activation, harness_icon, has_twin, switch};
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
    let mut rail = crate::view::widgets::scrollable(palette, "harnesses-list-scroll", window, cx)
        .role(Role::List)
        .aria_label("Harnesses")
        .w((window.viewport_size().width * 0.235).clamp(px(192.), palette.grow(232.)) + px(8.))
        .m(px(-4.))
        .p(px(4.))
        .flex_none()
        .gap(px(4.))
        .flex()
        .flex_col();

    for inst in &state.snapshot().instances {
        let id = inst.config.id.clone();
        let selected = state.selected_id.as_deref() == Some(id.as_str());
        let id_select = id.clone();
        let id_toggle = id.clone();
        let next_enabled = !inst.config.enabled;
        let status = HarnessStatus::new(state, inst, palette);
        let row_id = format!("harness-row-{id}");
        let row_focus = view.focus_for(&row_id, cx);
        let row_focused = row_focus.is_focused(window);
        let sw_id = format!("harness-switch-{id}");
        let sw_focus = view.focus_for(&sw_id, cx);
        let sw_focused = sw_focus.is_focused(window);

        let toggle = switch(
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
        );
        let row = div()
            .id(row_id)
            .role(Role::ListItem)
            .aria_label(status.accessible.clone())
            .tooltip(crate::view::widgets::tip(status.accessible.clone(), palette))
            .aria_selected(selected)
            .w_full()
            .flex_none()
            .rounded(px(RADIUS_CONTROL))
            .px(px(8.))
            .py(px(8.))
            .when(selected, |d| d.bg(gpui::rgba(palette.selection_bg())))
            .when(!selected, |d| d.hover(move |s| s.bg(rgb(palette.surface))))
            .cursor_pointer()
            .flex()
            .items_center()
            .gap(px(6.0))
            .child(
                harness_icon(
                    inst.config.kind,
                    &inst.config.accent,
                    has_twin(inst, &state.snapshot().instances),
                    20.0,
                    if selected { palette.surface } else { palette.canvas },
                    palette,
                )
                .mb_auto(),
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
                            .w_full()
                            .text_size(palette.interface.px(TEXT_LABEL))
                            .font_weight(if selected {
                                FontWeight::BOLD
                            } else {
                                FontWeight::SEMIBOLD
                            })
                            .text_color(rgb(palette.text))
                            .line_clamp(2)
                            .text_ellipsis()
                            .child(inst.config.name.clone()),
                    )
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(6.))
                            .child(status.line(true, palette))
                            .child(toggle),
                    ),
            );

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
