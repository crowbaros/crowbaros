// SPDX-License-Identifier: MIT
use super::models::render_models_section;
use super::{ColorStripSpec, Detail, render_inline_color_strip};
use crate::state::{LeverSettingsState, SensitiveVarState, sensitive_var_state};
use crate::view::LeverSettingsView;
use crate::view::icons::Icon;
use crate::view::widgets::{
    WidgetCtx, accent_u32, attach_activation_custom_border, ghost_action, ghost_icon_action, harness_icon, has_twin,
    settings_row, status_line, subtle_button, switch,
};
use crowbar_protocol::lever::{HarnessInstanceStatus, SecretValue};
use crowbar_ui::{FONT_MONO, TEXT_BODY, TEXT_SECTION, TEXT_SUPPORTING, TEXT_TECHNICAL, UiPalette};
use gpui::{Context, Div, FontWeight, Role, Window, div, prelude::*, px, rgb};

pub(super) fn render_instance_detail(
    view: &LeverSettingsView,
    state: &LeverSettingsState,
    inst: &HarnessInstanceStatus,
    palette: UiPalette,
    window: &mut Window,
    cx: &mut Context<LeverSettingsView>,
) -> Div {
    let connected = state.connected;
    let id = inst.config.id.clone();
    let draft = state.draft.as_ref();
    let dirty = state.draft_is_dirty();
    let accent = draft.map_or(inst.config.accent.as_str(), |d| d.accent.as_str());
    let can_sign_in = connected && crate::state::can_sign_in(inst);
    let installing = state.install.as_ref().filter(|run| run.expected.id == inst.config.id);
    let offer_install = installing.is_some() || crate::state::can_install(inst);
    let install_enabled =
        connected && state.install.is_none() && state.confirm.is_none() && !state.install_lookup_pending();

    let id_sign_in = id.clone();

    let title = div()
        .flex_none()
        .w_full()
        .px(px(16.))
        .flex()
        .items_center()
        .gap(px(12.))
        .child(harness_icon(
            inst.config.kind,
            accent,
            has_twin(inst, &state.snapshot().instances),
            28.,
            palette.surface,
            palette,
        ))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(
                    div()
                        .flex()
                        .items_baseline()
                        .gap(px(8.))
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(px(16.))
                                .font_weight(FontWeight::BOLD)
                                .text_color(rgb(palette.text))
                                .child(inst.config.name.clone()),
                        )
                        .when_some(inst.version.as_ref(), |d, v| {
                            d.child(
                                div()
                                    .flex_none()
                                    .max_w(px(96.))
                                    .truncate()
                                    .font_family(FONT_MONO)
                                    .text_size(px(TEXT_TECHNICAL))
                                    .text_color(rgb(palette.muted))
                                    .child(format!("v{v}")),
                            )
                        }),
                )
                .child(status_line(inst, state.instance_label(&id), palette)),
        )
        .when(offer_install, |d| {
            let install_id = format!("harness-install-{id}");
            let install_focus = view.focus_for(&install_id, cx);
            let install_focused = install_focus.is_focused(window);
            let id_install = id.clone();
            d.child(subtle_button(
                install_id,
                if installing.is_some() {
                    "Installing…"
                } else {
                    "Install"
                },
                true,
                false,
                install_enabled,
                WidgetCtx::new(&install_focus, install_focused, palette),
                view.action_cb(cx, move |this, _, cx| {
                    this.spawn_request_install(id_install.clone(), cx);
                }),
            ))
        })
        .when(inst.config.kind.offers_signin() && !offer_install, |d| {
            let sign_id = format!("harness-sign-in-{id}");
            let sign_focus = view.focus_for(&sign_id, cx);
            let sign_focused = sign_focus.is_focused(window);
            d.child(subtle_button(
                sign_id,
                if inst.state == crowbar_protocol::lever::InstanceState::SignedIn {
                    "Sign in again"
                } else {
                    "Sign in"
                },
                inst.state == crowbar_protocol::lever::InstanceState::NotSignedIn,
                false,
                can_sign_in,
                WidgetCtx::new(&sign_focus, sign_focused, palette),
                view.action_cb(cx, move |this, _, cx| {
                    this.spawn_sign_in(id_sign_in.clone(), cx);
                }),
            ))
        });
    let mut tabs = div()
        .flex_none()
        .mx(px(16.))
        .my(px(12.))
        .flex()
        .items_center()
        .p(px(4.))
        .gap(px(4.))
        .rounded(px(10.))
        .bg(rgb(palette.canvas));
    for (detail, label) in [
        (Detail::Setup, "Setup"),
        (Detail::Models, "Models"),
        (Detail::Environment, "Environment"),
    ] {
        let active = view.detail == detail;
        let key = format!("instance-tab-{label}");
        let focus = view.focus_for(&key, cx);
        let focused = focus.is_focused(window);
        let button = div()
            .id(key)
            .role(Role::Tab)
            .aria_label(label)
            .aria_selected(active)
            .h(px(30.))
            .flex_1()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(7.))
            .text_size(px(TEXT_BODY))
            .font_weight(if active {
                FontWeight::SEMIBOLD
            } else {
                FontWeight::NORMAL
            })
            .text_color(rgb(if active { palette.text } else { palette.muted }))
            .cursor_pointer()
            .when(active, |d| d.bg(gpui::rgba(palette.selection_bg())))
            .when(!active, |d| d.hover(move |s| s.bg(rgb(palette.surface))))
            .child(label);
        tabs = tabs.child(crate::view::widgets::attach_activation(
            button,
            &focus,
            focused,
            true,
            false,
            palette,
            view.action_cb(cx, move |this, _, cx| {
                if this.detail != detail {
                    this.detail = detail;
                    this.color_picker_open = false;
                    this.adding_env = false;
                    this.new_env_sensitive = false;
                    this.adding_model = false;
                    this.clear_secret_inputs(cx);
                    cx.notify();
                }
            }),
        ));
    }

    let body = match view.detail {
        Detail::Setup => render_setup(view, state, inst, palette, window, cx),
        Detail::Environment => render_environment(view, state, inst, palette, window, cx),
        Detail::Models => render_models_section(view, state, inst, palette, window, cx),
    };
    let note = if let Some(run) = installing {
        run.latest.as_deref()
    } else {
        inst.state_detail.as_deref()
    };
    div()
        .size_full()
        .py(px(16.))
        .flex()
        .flex_col()
        .child(title)
        .when_some(note, |d, text| {
            d.child(
                div()
                    .id("instance-details")
                    .flex_none()
                    .mx(px(16.))
                    .mt(px(8.))
                    .max_h(px(72.))
                    .overflow_y_scroll()
                    .text_size(px(TEXT_SUPPORTING))
                    .text_color(rgb(palette.muted))
                    .child(text.to_string()),
            )
        })
        .child(tabs)
        .child(
            crate::view::widgets::scrollable(format!("instance-{}-{:?}", id, view.detail), window, cx)
                .flex_1()
                .min_h_0()
                .child(body),
        )
        .when(dirty && connected, |panel| {
            let discard_focus = view.focus_for("detail-discard", cx);
            let discard_focused = discard_focus.is_focused(window);
            let save_focus = view.focus_for("detail-save", cx);
            let save_focused = save_focus.is_focused(window);
            panel.child(
                div()
                    .flex_none()
                    .flex()
                    .w_full()
                    .items_center()
                    .gap(px(8.))
                    .px(px(16.))
                    .pt(px(8.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(TEXT_SUPPORTING))
                            .text_color(rgb(palette.muted))
                            .child("Unsaved edits"),
                    )
                    .child(ghost_action(
                        "detail-discard",
                        "Discard",
                        false,
                        true,
                        WidgetCtx::new(&discard_focus, discard_focused, palette),
                        view.action_cb(cx, |this, _, cx| {
                            this.state.discard_draft();
                            this.sync_detail_inputs(cx);
                            cx.notify();
                        }),
                    ))
                    .child(subtle_button(
                        "detail-save",
                        "Save",
                        true,
                        false,
                        true,
                        WidgetCtx::new(&save_focus, save_focused, palette),
                        view.action_cb(cx, |this, _, cx| {
                            this.pull_detail_inputs(cx);
                            this.state.save_draft(this.backend.as_ref());
                            this.sync_detail_inputs(cx);
                            cx.notify();
                        }),
                    )),
            )
        })
}

fn render_setup(
    view: &LeverSettingsView,
    state: &LeverSettingsState,
    inst: &HarnessInstanceStatus,
    palette: UiPalette,
    window: &Window,
    cx: &mut Context<LeverSettingsView>,
) -> Div {
    let id = inst.config.id.clone();
    let connected = state.connected;
    let accent = state
        .draft
        .as_ref()
        .map_or(inst.config.accent.as_str(), |d| d.accent.as_str());
    let accent_color = accent_u32(accent, inst.config.kind);
    let mut pane = div().w_full().flex().flex_col();
    let accent_trig_focus = view.focus_for("detail-accent-trigger", cx);
    let accent_trig_focused = accent_trig_focus.is_focused(window);
    let accent_trigger = attach_activation_custom_border(
        div()
            .id("detail-accent-trigger")
            .role(Role::Button)
            .aria_label("Choose accent colour")
            .w(px(20.0))
            .h(px(20.0))
            .rounded_full()
            .bg(rgb(accent_color))
            .border_1()
            .border_color(rgb(if view.color_picker_open || (accent_trig_focused && connected) {
                palette.focus
            } else {
                palette.line
            }))
            .when(connected, |d| d.cursor_pointer().hover(|s| s.opacity(0.85))),
        &accent_trig_focus,
        accent_trig_focused,
        connected,
        false,
        view.action_cb(cx, |this, _, cx| {
            this.color_picker_open = !this.color_picker_open;
            cx.notify();
        }),
    );
    pane = pane
        .child(
            div()
                .w_full()
                .px(px(16.0))
                .py(px(6.0))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(px(TEXT_BODY))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(palette.text))
                        .child("Display name"),
                )
                .child(accent_trigger)
                .child(field_column(view.name_input.clone())),
        )
        .when(view.color_picker_open, |d| {
            d.child(render_inline_color_strip(
                view,
                ColorStripSpec {
                    id_prefix: "detail-accent",
                    current_hex: accent,
                    input: view.accent_input.clone(),
                    enabled: connected,
                },
                palette,
                window,
                cx,
                |this, hex, cx| {
                    if this.state.set_draft_accent_and_save(hex, this.backend.as_ref()) {
                        this.accent_input.update(cx, |i, cx| {
                            if i.text() != hex {
                                i.set_text(hex.to_string(), cx);
                            }
                        });
                        this.color_picker_open = false;
                    }
                    cx.notify();
                },
            ))
        });

    let delegation_id = format!("harness-delegation-{id}");
    let delegation_focus = view.focus_for(&delegation_id, cx);
    let target = id.clone();
    let allowed = !state.snapshot().delegation.disabled.contains(&id);
    pane = pane.child(
        settings_row(
            "Allow delegation",
            Some("Let other threads assign tasks to this harness when enabled."),
            switch(
                delegation_id,
                format!("Allow delegation to {}", inst.config.name),
                allowed,
                connected && state.snapshot().settings_error.is_none(),
                WidgetCtx::new(&delegation_focus, delegation_focus.is_focused(window), palette),
                view.action_cb(cx, move |this, _, cx| {
                    this.state.allow_delegation(&target, !allowed, this.backend.as_ref());
                    cx.notify();
                }),
            ),
            palette,
        )
        .px(px(16.0))
        .py(px(6.0)),
    );

    if inst.config.kind.supports_free_hosted_models() {
        let id_free = id.clone();
        let free_on = inst.config.free_hosted_models;
        let free_id = format!("harness-free-models-{id}");
        let free_focus = view.focus_for(&free_id, cx);
        let free_focused = free_focus.is_focused(window);
        pane = pane.child(
            div()
                .w_full()
                .px(px(16.0))
                .py(px(6.0))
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
                                .child("Free hosted Models"),
                        )
                        .child(
                            div()
                                .text_size(px(TEXT_SUPPORTING))
                                .text_color(rgb(palette.muted))
                                .child("Requests go to OpenCode's makers."),
                        ),
                )
                .child(switch(
                    free_id,
                    "OpenCode free hosted Models",
                    free_on,
                    connected,
                    WidgetCtx::new(&free_focus, free_focused, palette),
                    view.action_cb(cx, move |this, _, cx| {
                        if this
                            .state
                            .toggle_free_hosted_models(&id_free, !free_on, this.backend.as_ref())
                        {
                            this.spawn_refresh_models(id_free.clone(), false, cx);
                        }
                        cx.notify();
                    }),
                )),
        );
    }

    pane = pane
        .child(
            div()
                .px(px(16.0))
                .pt(px(8.0))
                .pb(px(6.0))
                .text_size(px(TEXT_SECTION))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(palette.text))
                .child("Runtime"),
        )
        .child(flat_input_row(
            "Program path",
            "Full path or name on PATH.",
            view.program_input.clone(),
            palette,
        ))
        .child(flat_input_row(
            "Config folder",
            crate::state::config_folder_hint(inst.config.kind),
            view.config_dir_input.clone(),
            palette,
        ))
        .child(flat_input_row(
            "Launch arguments",
            "Use spaces between arguments.",
            view.args_input.clone(),
            palette,
        ));

    pane.child(
        div()
            .w_full()
            .flex()
            .items_center()
            .justify_end()
            .px(px(8.))
            .pt(px(12.))
            .child(if inst.builtin {
                let reset_id = format!("harness-reset-{id}");
                let reset_focus = view.focus_for(&reset_id, cx);
                let reset_focused = reset_focus.is_focused(window);
                ghost_icon_action(
                    reset_id,
                    "Reset",
                    format!("Reset {} to defaults", inst.config.name),
                    false,
                    connected,
                    WidgetCtx::new(&reset_focus, reset_focused, palette),
                    view.action_cb(cx, |this, _, cx| {
                        this.state.request_reset_selected();
                        cx.notify();
                    }),
                )
            } else {
                let rm_id = format!("harness-remove-{id}");
                let rm_focus = view.focus_for(&rm_id, cx);
                let rm_focused = rm_focus.is_focused(window);
                ghost_action(
                    rm_id,
                    "Remove",
                    true,
                    connected,
                    WidgetCtx::new(&rm_focus, rm_focused, palette),
                    view.action_cb(cx, |this, _, cx| {
                        this.state.request_remove_selected();
                        cx.notify();
                    }),
                )
            }),
    )
}

fn render_environment(
    view: &LeverSettingsView,
    state: &LeverSettingsState,
    inst: &HarnessInstanceStatus,
    palette: UiPalette,
    window: &Window,
    cx: &mut Context<LeverSettingsView>,
) -> Div {
    let id = inst.config.id.clone();
    let connected = state.connected;
    let draft = state.draft.as_ref();
    let mut pane = div().w_full().flex().flex_col();
    let draft_env: Vec<(String, String)> = draft.map_or_else(
        || inst.config.env.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
        |d| d.env.clone(),
    );
    let sensitive_env = &inst.config.sensitive_env;

    pane = pane
        .child(
            div()
                .px(px(16.0))
                .pt(px(4.0))
                .pb(px(6.0))
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_size(px(TEXT_SECTION))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(palette.text))
                        .child("Variables"),
                )
                .child({
                    let toggle_env_focus = view.focus_for("detail-toggle-add-env", cx);
                    let toggle_env_focused = toggle_env_focus.is_focused(window);
                    ghost_action(
                        "detail-toggle-add-env",
                        if view.adding_env { "Cancel" } else { "+ Add variable" },
                        false,
                        connected,
                        WidgetCtx::new(&toggle_env_focus, toggle_env_focused, palette),
                        view.action_cb(cx, |this, _, cx| {
                            this.adding_env = !this.adding_env;
                            if !this.adding_env {
                                this.new_env_sensitive = false;
                                this.clear_secret_inputs(cx);
                            }
                            cx.notify();
                        }),
                    )
                }),
        )
        .when(
            draft_env.is_empty() && sensitive_env.is_empty() && !view.adding_env,
            |d| {
                d.child(
                    div()
                        .px(px(16.0))
                        .py(px(6.0))
                        .text_size(px(TEXT_SUPPORTING))
                        .text_color(rgb(palette.muted))
                        .child("No environment variables set."),
                )
            },
        );

    for (idx, (k, v)) in draft_env.iter().enumerate() {
        let rm_env_id = format!("detail-rm-env-{idx}");
        let rm_env_focus = view.focus_for(&rm_env_id, cx);
        let rm_env_focused = rm_env_focus.is_focused(window);
        let key_to_remove = k.clone();
        pane = pane.child(
            div()
                .w_full()
                .px(px(16.0))
                .py(px(6.0))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .font_family(FONT_MONO)
                        .text_size(px(TEXT_TECHNICAL))
                        .text_color(rgb(palette.text))
                        .child(format!("{k}={v}")),
                )
                .child(ghost_icon_action(
                    rm_env_id,
                    Icon::Close.draw(16., palette.muted),
                    format!("Remove environment variable {k}"),
                    false,
                    connected,
                    WidgetCtx::new(&rm_env_focus, rm_env_focused, palette),
                    view.action_cb(cx, move |this, _, cx| {
                        this.state.remove_env_var(&key_to_remove, this.backend.as_ref());
                        cx.notify();
                    }),
                )),
        );
    }

    for (idx, key) in sensitive_env.iter().enumerate() {
        let var_state = sensitive_var_state(inst, key);
        let is_locked = var_state == SensitiveVarState::Locked;
        let is_editing = !is_locked
            && view
                .editing_secret_var
                .as_ref()
                .is_some_and(|(eid, evar)| eid == &id && evar == key);
        let dot_color = match var_state {
            SensitiveVarState::Set => palette.success,
            SensitiveVarState::NotSet => palette.muted,
            SensitiveVarState::Locked => palette.warning,
        };
        let label_color = match var_state {
            SensitiveVarState::Set | SensitiveVarState::NotSet => palette.muted,
            SensitiveVarState::Locked => palette.warning,
        };
        let edit_btn_id = format!("detail-edit-secret-{idx}");
        let edit_btn_focus = view.focus_for(&edit_btn_id, cx);
        let edit_btn_focused = edit_btn_focus.is_focused(window);
        let rm_sec_id = format!("detail-rm-secret-{idx}");
        let rm_sec_focus = view.focus_for(&rm_sec_id, cx);
        let rm_sec_focused = rm_sec_focus.is_focused(window);
        let key_for_edit = key.clone();
        let key_for_remove = key.clone();
        let id_for_edit = id.clone();
        let id_for_remove = id.clone();

        pane = pane.child(
            div()
                .w_full()
                .px(px(16.0))
                .py(px(6.0))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap(px(10.0))
                        .child(
                            div()
                                .truncate()
                                .font_family(FONT_MONO)
                                .text_size(px(TEXT_TECHNICAL))
                                .text_color(rgb(palette.text))
                                .child(key.clone()),
                        )
                        .child(
                            div()
                                .flex_none()
                                .flex()
                                .items_center()
                                .gap(px(5.0))
                                .child(div().w(px(6.0)).h(px(6.0)).rounded_full().bg(rgb(dot_color)))
                                .child(
                                    div()
                                        .text_size(px(TEXT_SUPPORTING))
                                        .text_color(rgb(label_color))
                                        .child(var_state.label()),
                                ),
                        ),
                )
                .child(
                    div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(px(4.0))
                        .when(!is_locked, |d| {
                            d.child(ghost_action(
                                edit_btn_id,
                                if is_editing {
                                    "Cancel"
                                } else if var_state == SensitiveVarState::Set {
                                    "Replace"
                                } else {
                                    "Set"
                                },
                                false,
                                connected,
                                WidgetCtx::new(&edit_btn_focus, edit_btn_focused, palette),
                                view.action_cb(cx, move |this, _, cx| {
                                    let target = (id_for_edit.clone(), key_for_edit.clone());
                                    if this.editing_secret_var.as_ref() == Some(&target) {
                                        this.editing_secret_var = None;
                                    } else {
                                        this.editing_secret_var = Some(target);
                                    }
                                    this.clear_edit_secret_input(cx);
                                    cx.notify();
                                }),
                            ))
                        })
                        .child(ghost_icon_action(
                            rm_sec_id,
                            Icon::Close.draw(16., palette.muted),
                            format!("Remove sensitive variable {key}"),
                            false,
                            connected && !is_locked,
                            WidgetCtx::new(&rm_sec_focus, rm_sec_focused, palette),
                            view.action_cb(cx, move |this, _, cx| {
                                if this
                                    .editing_secret_var
                                    .as_ref()
                                    .is_some_and(|(eid, evar)| eid == &id_for_remove && evar == &key_for_remove)
                                {
                                    this.editing_secret_var = None;
                                    this.clear_edit_secret_input(cx);
                                }
                                this.state.remove_sensitive_env(&key_for_remove, this.backend.as_ref());
                                cx.notify();
                            }),
                        )),
                ),
        );

        if is_editing {
            let save_sec_id = format!("detail-save-secret-{idx}");
            let save_sec_focus = view.focus_for(&save_sec_id, cx);
            let save_sec_focused = save_sec_focus.is_focused(window);
            let key_for_save = key.clone();
            pane = pane.child(
                div()
                    .w_full()
                    .px(px(16.0))
                    .pb(px(8.0))
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(crate::view::widgets::input_field(view.edit_secret_input.clone()).flex_1())
                    .child(subtle_button(
                        save_sec_id,
                        "Save",
                        true,
                        false,
                        connected,
                        WidgetCtx::new(&save_sec_focus, save_sec_focused, palette),
                        view.action_cb(cx, move |this, _, cx| {
                            let val = SecretValue::new(this.edit_secret_input.read(cx).text().to_string());
                            if this.state.set_sensitive_env(&key_for_save, val, this.backend.as_ref()) {
                                this.clear_edit_secret_input(cx);
                                this.editing_secret_var = None;
                            }
                            cx.notify();
                        }),
                    )),
            );
        }
    }

    if view.adding_env {
        let add_env_focus = view.focus_for("detail-add-env", cx);
        let add_env_focused = add_env_focus.is_focused(window);
        let sens_sw_focus = view.focus_for("detail-add-env-sensitive", cx);
        let sens_sw_focused = sens_sw_focus.is_focused(window);
        let is_sensitive = view.new_env_sensitive;
        pane = pane.child(
            div()
                .w_full()
                .px(px(16.0))
                .py(px(6.0))
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(crate::view::widgets::input_field(view.new_env_key_input.clone()).w(px(150.0)))
                        .child(div().flex_1().child(if is_sensitive {
                            view.new_env_secret_input.clone()
                        } else {
                            view.new_env_val_input.clone()
                        }))
                        .child(subtle_button(
                            "detail-add-env",
                            "Add",
                            false,
                            false,
                            connected,
                            WidgetCtx::new(&add_env_focus, add_env_focused, palette),
                            view.action_cb(cx, |this, _, cx| {
                                let k = this.new_env_key_input.read(cx).text().to_string();
                                let ok = if this.new_env_sensitive {
                                    let v = SecretValue::new(this.new_env_secret_input.read(cx).text().to_string());
                                    this.state.set_sensitive_env(&k, v, this.backend.as_ref())
                                } else {
                                    let v = this.new_env_val_input.read(cx).text().to_string();
                                    this.state.add_env_var(&k, v, this.backend.as_ref())
                                };
                                if ok {
                                    this.new_env_key_input.update(cx, |i, cx| {
                                        let _ = i.take_text(cx);
                                    });
                                    this.new_env_val_input.update(cx, |i, cx| {
                                        let _ = i.take_text(cx);
                                    });
                                    this.new_env_secret_input.update(cx, |i, cx| {
                                        drop(SecretValue::new(i.take_text(cx)));
                                    });
                                    this.new_env_sensitive = false;
                                    this.adding_env = false;
                                }
                                cx.notify();
                            }),
                        )),
                )
                .child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_size(px(TEXT_SUPPORTING))
                                .text_color(rgb(palette.muted))
                                .child("Sensitive — keep value in the keyring, never in the file"),
                        )
                        .child(switch(
                            "detail-add-env-sensitive",
                            "Mark environment variable sensitive",
                            is_sensitive,
                            connected,
                            WidgetCtx::new(&sens_sw_focus, sens_sw_focused, palette),
                            view.action_cb(cx, |this, _, cx| {
                                this.new_env_sensitive = !this.new_env_sensitive;
                                this.new_env_val_input.update(cx, |i, cx| {
                                    drop(SecretValue::new(i.take_text(cx)));
                                });
                                this.new_env_secret_input.update(cx, |i, cx| {
                                    drop(SecretValue::new(i.take_text(cx)));
                                });
                                cx.notify();
                            }),
                        )),
                ),
        );
    }

    pane
}

pub(super) fn flat_input_row(
    title: &str,
    description: &str,
    input: gpui::Entity<crowbar_ui::TextInput>,
    palette: UiPalette,
) -> Div {
    div()
        .w_full()
        .px(px(16.0))
        .py(px(6.0))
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
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(palette.text))
                        .child(title.to_string()),
                )
                .child(
                    div()
                        .text_size(px(TEXT_SUPPORTING))
                        .text_color(rgb(palette.muted))
                        .child(description.to_string()),
                ),
        )
        .child(field_column(input))
}

fn field_column(input: gpui::Entity<crowbar_ui::TextInput>) -> Div {
    crate::view::widgets::input_field(input)
        .w(gpui::relative(0.56))
        .min_w(px(204.))
        .max_w(px(440.))
        .flex_none()
}
