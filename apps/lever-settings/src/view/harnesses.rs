// SPDX-License-Identifier: MIT
//! The Harnesses page: a unified split panel (left instance rail + right
//! flat editor or 3-step Add harness wizard) using CrowbarOS's `DESIGN.md`
//! palette.

use crate::state::{
    ACCENT_SWATCHES, AddHarnessWizard, AddStep, LeverSettingsState, SensitiveVarState, parse_hex_color,
    sensitive_var_state,
};
use crate::view::LeverSettingsView;
use crate::view::widgets::{
    accent_u32, attach_activation, attach_activation_custom_border, disconnected_notice, ghost_action,
    ghost_icon_action, hairline, harness_icon, has_twin, status_line, subtle_button, switch,
};
use crowbar_ipc::protocol::{HarnessInstanceStatus, HarnessKind, SecretValue};
use crowbar_ui::{
    FONT_MONO, RADIUS_CARD, RADIUS_CONTROL, TEXT_BODY, TEXT_LABEL, TEXT_SECTION, TEXT_SUPPORTING, TEXT_TECHNICAL,
    UiPalette,
};
use gpui::{Context, Div, FontWeight, IntoElement, Role, Window, div, prelude::*, px, rgb};

pub fn render_harnesses(
    view: &LeverSettingsView,
    state: &LeverSettingsState,
    palette: UiPalette,
    window: &mut Window,
    cx: &mut Context<LeverSettingsView>,
) -> impl IntoElement {
    let connected = state.connected;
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
        // Quiet top bar: "Harnesses +" on left, borderless "Check again" on right.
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
                            &add_top_focus,
                            add_top_focused,
                            palette,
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
                    &check_focus,
                    check_focused,
                    palette,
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
        // ONE unified split container (left flat list | right flat detail)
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
                        .child(if let Some(wizard) = state.add_wizard.as_ref() {
                            render_add_wizard(view, wizard, connected, palette, window, cx)
                        } else if let Some(inst) = state.selected_instance() {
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

fn render_left_rail(
    view: &LeverSettingsView,
    state: &LeverSettingsState,
    palette: UiPalette,
    window: &Window,
    cx: &mut Context<LeverSettingsView>,
) -> gpui::Stateful<Div> {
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

    for (idx, inst) in state.instances.iter().enumerate() {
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
                        has_twin(inst, &state.instances),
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
                &sw_focus,
                sw_focused,
                palette,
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

    // Flat "+ Add harness" row at bottom of list
    if !state.instances.is_empty() {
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

fn render_instance_detail(
    view: &LeverSettingsView,
    state: &LeverSettingsState,
    inst: &HarnessInstanceStatus,
    palette: UiPalette,
    window: &Window,
    cx: &mut Context<LeverSettingsView>,
) -> Div {
    let connected = state.connected;
    let id = inst.config.id.clone();
    let draft = state.draft.as_ref();
    let dirty = state.draft_is_dirty();
    let accent = draft.map(|d| d.accent.as_str()).unwrap_or(inst.config.accent.as_str());
    let can_sign_in = connected && crate::state::can_sign_in(inst);
    let installing = state.install.as_ref().filter(|run| run.id == inst.config.id);
    let offer_install = installing.is_some() || crate::state::can_install(inst);
    let install_enabled =
        connected && state.install.is_none() && state.confirm.is_none() && !state.install_lookup_pending();

    let id_sign_in = id.clone();
    let accent_color = accent_u32(accent, inst.config.kind);

    let mut pane = div().w_full().py(px(16.0)).flex().flex_col();

    // 1. Instance Header (icon + name | version + quiet reset/remove + save only when dirty)
    pane = pane.child(
        div()
            .w_full()
            .px(px(20.0))
            .pb(px(12.0))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .child(harness_icon(
                        inst.config.kind,
                        accent,
                        has_twin(inst, &state.instances),
                        22.0,
                        palette.surface,
                        palette,
                    ))
                    .child(
                        div()
                            .text_size(px(TEXT_SECTION))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(palette.text))
                            .child(inst.config.name.clone()),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .when(dirty && connected, |d| {
                        let discard_focus = view.focus_for("detail-discard", cx);
                        let discard_focused = discard_focus.is_focused(window);
                        let save_focus = view.focus_for("detail-save", cx);
                        let save_focused = save_focus.is_focused(window);
                        d.child(ghost_action(
                            "detail-discard",
                            "Discard",
                            false,
                            true,
                            &discard_focus,
                            discard_focused,
                            palette,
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
                            &save_focus,
                            save_focused,
                            palette,
                            view.action_cb(cx, |this, _, cx| {
                                this.pull_detail_inputs(cx);
                                this.state.save_draft(this.backend.as_ref());
                                this.sync_detail_inputs(cx);
                                cx.notify();
                            }),
                        ))
                    })
                    .when_some(inst.version.clone(), |d, v| {
                        d.child(
                            div()
                                .font_family(FONT_MONO)
                                .text_size(px(TEXT_TECHNICAL))
                                .text_color(rgb(palette.muted))
                                .child(format!("v{v}")),
                        )
                    })
                    .child(if inst.builtin {
                        let reset_id = format!("harness-reset-{id}");
                        let reset_focus = view.focus_for(&reset_id, cx);
                        let reset_focused = reset_focus.is_focused(window);
                        ghost_icon_action(
                            reset_id,
                            "↺",
                            format!("Reset {} to defaults", inst.config.name),
                            false,
                            connected,
                            &reset_focus,
                            reset_focused,
                            palette,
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
                            &rm_focus,
                            rm_focused,
                            palette,
                            view.action_cb(cx, |this, _, cx| {
                                this.state.request_remove_selected();
                                cx.notify();
                            }),
                        )
                    }),
            ),
    );

    // 2. Status row (flat, quiet Sign in link on right if applicable)
    pane = pane.child(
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
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(3.0))
                    .child(
                        div()
                            .text_size(px(TEXT_BODY))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(palette.text))
                            .child("Status"),
                    )
                    .child(status_line(inst, state.instance_label(&id), palette))
                    .when_some(installing.and_then(|run| run.latest.clone()), |d, line| {
                        d.child(
                            div()
                                .truncate()
                                .text_size(px(TEXT_SUPPORTING))
                                .text_color(rgb(palette.muted))
                                .child(line),
                        )
                    })
                    .when_some(
                        inst.state_detail.clone().filter(|_| installing.is_none()),
                        |d, detail| {
                            d.child(
                                div()
                                    .text_size(px(TEXT_SUPPORTING))
                                    .text_color(rgb(palette.muted))
                                    .child(detail),
                            )
                        },
                    ),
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
                    &install_focus,
                    install_focused,
                    palette,
                    view.action_cb(cx, move |this, _, cx| {
                        this.spawn_request_install(id_install.clone(), cx);
                    }),
                ))
            })
            .when(inst.config.kind != HarnessKind::Acp && !offer_install, |d| {
                let sign_id = format!("harness-sign-in-{id}");
                let sign_focus = view.focus_for(&sign_id, cx);
                let sign_focused = sign_focus.is_focused(window);
                d.child(ghost_action(
                    sign_id,
                    "Sign in",
                    false,
                    can_sign_in,
                    &sign_focus,
                    sign_focused,
                    palette,
                    view.action_cb(cx, move |this, _, cx| {
                        this.spawn_sign_in(id_sign_in.clone(), cx);
                    }),
                ))
            }),
    );

    // 3. Display name + compact inline accent colour dot (opens swatch strip on click)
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
        connected,
        false,
        view.action_cb(cx, |this, _, cx| {
            this.color_picker_open = !this.color_picker_open;
            cx.notify();
        }),
    );
    pane = pane
        .child(hairline(palette))
        .child(
            div()
                .w_full()
                .px(px(20.0))
                .py(px(10.0))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(16.0))
                .child(
                    div()
                        .text_size(px(TEXT_BODY))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgb(palette.text))
                        .child("Display name"),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(accent_trigger)
                        .child(div().w(px(220.0)).child(view.name_input.clone())),
                ),
        )
        .when(view.color_picker_open, |d| {
            d.child(render_inline_color_strip(
                view,
                "detail-accent",
                accent,
                view.accent_input.clone(),
                connected,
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

    // 4. OpenCode free hosted Models (flat inline row, OpenCode only)
    if inst.config.kind == HarnessKind::OpenCode {
        let id_free = id.clone();
        let free_on = inst.config.free_hosted_models;
        let free_id = format!("harness-free-models-{id}");
        let free_focus = view.focus_for(&free_id, cx);
        let free_focused = free_focus.is_focused(window);
        pane = pane.child(hairline(palette)).child(
            div()
                .w_full()
                .px(px(20.0))
                .py(px(10.0))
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
                    &free_focus,
                    free_focused,
                    palette,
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

    // 5. Runtime section (flat horizontal rows: Program path, Config folder, Launch arguments)
    pane = pane
        .child(
            div()
                .px(px(20.0))
                .pt(px(20.0))
                .pb(px(6.0))
                .text_size(px(TEXT_SECTION))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(palette.text))
                .child("Runtime"),
        )
        .child(flat_input_row(
            "Program path",
            "Path or executable on PATH.",
            view.program_input.clone(),
            palette,
        ))
        .child(hairline(palette))
        .child(flat_input_row(
            "Config folder",
            "Leave blank for the harness's default folder.",
            view.config_dir_input.clone(),
            palette,
        ))
        .child(hairline(palette))
        .child(flat_input_row(
            "Launch arguments",
            "Space-separated arguments passed at start.",
            view.args_input.clone(),
            palette,
        ));

    // 6. Environment section (plain and sensitive variables; + Add variable reveals inputs inline)
    let draft_env: Vec<(String, String)> = draft
        .map(|d| d.env.clone())
        .unwrap_or_else(|| inst.config.env.iter().map(|(k, v)| (k.clone(), v.clone())).collect());
    let sensitive_env = &inst.config.sensitive_env;

    pane = pane
        .child(
            div()
                .px(px(20.0))
                .pt(px(20.0))
                .pb(px(6.0))
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_size(px(TEXT_SECTION))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(palette.text))
                        .child("Environment"),
                )
                .child({
                    let toggle_env_focus = view.focus_for("detail-toggle-add-env", cx);
                    let toggle_env_focused = toggle_env_focus.is_focused(window);
                    ghost_action(
                        "detail-toggle-add-env",
                        if view.adding_env { "Cancel" } else { "+ Add variable" },
                        false,
                        connected,
                        &toggle_env_focus,
                        toggle_env_focused,
                        palette,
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
                        .px(px(20.0))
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
                .px(px(20.0))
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
                    "×",
                    format!("Remove environment variable {k}"),
                    false,
                    connected,
                    &rm_env_focus,
                    rm_env_focused,
                    palette,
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
                .px(px(20.0))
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
                                &edit_btn_focus,
                                edit_btn_focused,
                                palette,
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
                            "×",
                            format!("Remove sensitive variable {key}"),
                            false,
                            connected && !is_locked,
                            &rm_sec_focus,
                            rm_sec_focused,
                            palette,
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
                    .px(px(20.0))
                    .pb(px(8.0))
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(div().flex_1().child(view.edit_secret_input.clone()))
                    .child(subtle_button(
                        save_sec_id,
                        "Save",
                        true,
                        false,
                        connected,
                        &save_sec_focus,
                        save_sec_focused,
                        palette,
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
                .px(px(20.0))
                .py(px(8.0))
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(div().w(px(150.0)).child(view.new_env_key_input.clone()))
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
                            &add_env_focus,
                            add_env_focused,
                            palette,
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
                            &sens_sw_focus,
                            sens_sw_focused,
                            palette,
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

    // 7. Models section (dense flat rows)
    pane = pane.child(render_models_section(view, state, inst, palette, window, cx));

    pane
}

fn flat_input_row(
    title: &str,
    description: &str,
    input: gpui::Entity<crowbar_ui::TextInput>,
    palette: UiPalette,
) -> Div {
    div()
        .w_full()
        .px(px(20.0))
        .py(px(10.0))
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
                        .child(title.to_string()),
                )
                .child(
                    div()
                        .text_size(px(TEXT_SUPPORTING))
                        .text_color(rgb(palette.muted))
                        .child(description.to_string()),
                ),
        )
        .child(div().w(px(230.0)).flex_none().child(input))
}

fn render_models_section(
    view: &LeverSettingsView,
    state: &LeverSettingsState,
    inst: &HarnessInstanceStatus,
    palette: UiPalette,
    window: &Window,
    cx: &mut Context<LeverSettingsView>,
) -> Div {
    let connected = state.connected;
    let id = inst.config.id.clone();
    let rows = state.resolved_models_for(&id);

    let hidden_count = rows.iter().filter(|r| r.hidden).count();
    let total = rows.len();
    let id_refresh = id.clone();
    let id_add = id.clone();
    let refresh_id = format!("models-refresh-{id}");
    let refresh_focus = view.focus_for(&refresh_id, cx);
    let refresh_focused = refresh_focus.is_focused(window);
    let toggle_add_focus = view.focus_for("models-toggle-add", cx);
    let toggle_add_focused = toggle_add_focus.is_focused(window);

    let mut section = div().w_full().pt(px(20.0)).flex().flex_col().child(
        div()
            .px(px(20.0))
            .pb(px(6.0))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .child(
                div()
                    .flex()
                    .items_baseline()
                    .gap(px(8.0))
                    .child(
                        div()
                            .text_size(px(TEXT_SECTION))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(palette.text))
                            .child("Models"),
                    )
                    .when(total > 0, |d| {
                        d.child(
                            div()
                                .text_size(px(TEXT_SUPPORTING))
                                .text_color(rgb(palette.muted))
                                .child(if hidden_count > 0 {
                                    format!("{total} Models · {hidden_count} hidden")
                                } else {
                                    format!("{total} Models")
                                }),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .child(ghost_action(
                        refresh_id,
                        "Refresh",
                        false,
                        connected && inst.config.enabled && inst.state != crowbar_ipc::protocol::InstanceState::Locked,
                        &refresh_focus,
                        refresh_focused,
                        palette,
                        view.action_cb(cx, move |this, _, cx| {
                            this.spawn_refresh_models(id_refresh.clone(), true, cx);
                        }),
                    ))
                    .child(ghost_action(
                        "models-toggle-add",
                        if view.adding_model { "Cancel" } else { "+ Add Model" },
                        false,
                        connected,
                        &toggle_add_focus,
                        toggle_add_focused,
                        palette,
                        view.action_cb(cx, |this, _, cx| {
                            this.adding_model = !this.adding_model;
                            cx.notify();
                        }),
                    )),
            ),
    );

    if view.adding_model {
        let submit_focus = view.focus_for("models-add-submit", cx);
        let submit_focused = submit_focus.is_focused(window);
        section = section.child(
            div()
                .w_full()
                .px(px(20.0))
                .py(px(8.0))
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(div().flex_1().child(view.new_model_id_input.clone()))
                .child(div().w(px(140.0)).child(view.new_model_name_input.clone()))
                .child(subtle_button(
                    "models-add-submit",
                    "Add",
                    false,
                    false,
                    connected,
                    &submit_focus,
                    submit_focused,
                    palette,
                    view.action_cb(cx, move |this, _, cx| {
                        let mid = this.new_model_id_input.read(cx).text().to_string();
                        let name = this.new_model_name_input.read(cx).text().to_string();
                        if this.state.add_custom_model(&id_add, &mid, &name, this.backend.as_ref()) {
                            this.new_model_id_input.update(cx, |i, cx| {
                                let _ = i.take_text(cx);
                            });
                            this.new_model_name_input.update(cx, |i, cx| {
                                let _ = i.take_text(cx);
                            });
                            this.adding_model = false;
                        }
                        cx.notify();
                    }),
                )),
        );
    }

    if total == 0 {
        return section.child(
            div()
                .px(px(20.0))
                .py(px(8.0))
                .text_size(px(TEXT_SUPPORTING))
                .text_color(rgb(palette.muted))
                .child("No Models listed yet. Sign in, switch free hosted Models on, or add a Model."),
        );
    }

    for (idx, row) in rows.into_iter().enumerate() {
        let mid = row.id.clone();
        let inst_star = id.clone();
        let inst_hide = id.clone();
        let inst_up = id.clone();
        let inst_down = id.clone();
        let inst_rm = id.clone();
        let mid_star = mid.clone();
        let mid_hide = mid.clone();
        let mid_up = mid.clone();
        let mid_down = mid.clone();
        let mid_rm = mid.clone();

        let star_id = format!("model-star-{idx}");
        let star_focus = view.focus_for(&star_id, cx);
        let star_focused = star_focus.is_focused(window);
        let up_id = format!("model-up-{idx}");
        let up_focus = view.focus_for(&up_id, cx);
        let up_focused = up_focus.is_focused(window);
        let down_id = format!("model-down-{idx}");
        let down_focus = view.focus_for(&down_id, cx);
        let down_focused = down_focus.is_focused(window);
        let vis_id = format!("model-vis-{idx}");
        let vis_focus = view.focus_for(&vis_id, cx);
        let vis_focused = vis_focus.is_focused(window);

        let star_btn = attach_activation(
            div()
                .id(star_id)
                .role(Role::Button)
                .aria_label(if row.starred {
                    format!("Unstar Model {mid}")
                } else {
                    format!("Star Model {mid}")
                })
                .flex_none()
                .px(px(2.0))
                .rounded(px(4.0))
                .text_size(px(13.0))
                .text_color(rgb(if row.starred { palette.accent } else { palette.muted }))
                .when(connected, |d| d.cursor_pointer().hover(|s| s.opacity(0.8)))
                .child(if row.starred { "★" } else { "☆" }),
            &star_focus,
            star_focused,
            connected,
            false,
            palette,
            view.action_cb(cx, move |this, _, cx| {
                this.state
                    .toggle_model_starred(&inst_star, &mid_star, this.backend.as_ref());
                cx.notify();
            }),
        );

        section = section.child(
            div()
                .w_full()
                .px(px(20.0))
                .py(px(6.0))
                .when(row.hidden, |d| d.opacity(0.55))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(10.0))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(star_btn)
                        .child(
                            div()
                                .text_size(px(TEXT_BODY))
                                .text_color(rgb(palette.text))
                                .truncate()
                                .child(row.name),
                        )
                        .child(
                            div()
                                .font_family(FONT_MONO)
                                .text_size(px(TEXT_TECHNICAL))
                                .text_color(rgb(palette.muted))
                                .truncate()
                                .child(row.id),
                        ),
                )
                .child(
                    div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(px(4.0))
                        .child(ghost_icon_action(
                            up_id,
                            "↑",
                            format!("Move Model {mid} up"),
                            false,
                            connected && idx > 0,
                            &up_focus,
                            up_focused,
                            palette,
                            view.action_cb(cx, move |this, _, cx| {
                                this.state.move_model(&inst_up, &mid_up, -1, this.backend.as_ref());
                                cx.notify();
                            }),
                        ))
                        .child(ghost_icon_action(
                            down_id,
                            "↓",
                            format!("Move Model {mid} down"),
                            false,
                            connected && idx + 1 < total,
                            &down_focus,
                            down_focused,
                            palette,
                            view.action_cb(cx, move |this, _, cx| {
                                this.state.move_model(&inst_down, &mid_down, 1, this.backend.as_ref());
                                cx.notify();
                            }),
                        ))
                        .when(row.added, |d| {
                            let rm_id = format!("model-rm-{idx}");
                            let rm_focus = view.focus_for(&rm_id, cx);
                            let rm_focused = rm_focus.is_focused(window);
                            d.child(ghost_icon_action(
                                rm_id,
                                "×",
                                format!("Remove added Model {mid}"),
                                true,
                                connected,
                                &rm_focus,
                                rm_focused,
                                palette,
                                view.action_cb(cx, move |this, _, cx| {
                                    this.state.remove_custom_model(&inst_rm, &mid_rm, this.backend.as_ref());
                                    cx.notify();
                                }),
                            ))
                        })
                        .child(switch(
                            vis_id,
                            format!("Show Model {}", mid_hide),
                            !row.hidden,
                            connected,
                            &vis_focus,
                            vis_focused,
                            palette,
                            view.action_cb(cx, move |this, _, cx| {
                                this.state
                                    .toggle_model_hidden(&inst_hide, &mid_hide, this.backend.as_ref());
                                cx.notify();
                            }),
                        )),
                ),
        );
    }

    section
}

fn render_add_wizard(
    view: &LeverSettingsView,
    wizard: &AddHarnessWizard,
    connected: bool,
    palette: UiPalette,
    window: &Window,
    cx: &mut Context<LeverSettingsView>,
) -> Div {
    // 3-step pill stepper bar: "1 Kind | 2 Identity | 3 Settings"
    let steps = [
        (AddStep::Kind, "1", "Kind"),
        (AddStep::Identity, "2", "Identity"),
        (AddStep::Settings, "3", "Settings"),
    ];
    let mut stepper = div()
        .w_full()
        .p(px(3.0))
        .rounded(px(RADIUS_CONTROL))
        .bg(rgb(palette.canvas))
        .border_1()
        .border_color(rgb(palette.line))
        .flex()
        .items_center()
        .gap(px(4.0));
    for (step, num, label) in steps {
        let active = wizard.step == step;
        stepper = stepper.child(
            div()
                .flex_1()
                .h(px(30.0))
                .px(px(10.0))
                .rounded(px(7.0))
                .when(active, |d| d.bg(rgb(palette.surface_elevated)))
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(
                    div()
                        .w(px(18.0))
                        .h(px(18.0))
                        .rounded_full()
                        .border_1()
                        .border_color(rgb(if active { palette.accent } else { palette.line }))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(10.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(if active { palette.accent } else { palette.muted }))
                        .child(num),
                )
                .child(
                    div()
                        .text_size(px(TEXT_SUPPORTING))
                        .font_weight(if active {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::NORMAL
                        })
                        .text_color(rgb(if active { palette.text } else { palette.muted }))
                        .child(label),
                ),
        );
    }

    let mut body = div()
        .w_full()
        .p(px(20.0))
        .flex()
        .flex_col()
        .gap(px(16.0))
        .child(
            div()
                .flex()
                .items_start()
                .justify_between()
                .gap(px(12.0))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(
                            div()
                                .text_size(px(16.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(palette.text))
                                .child("Add harness"),
                        )
                        .child(
                            div()
                                .text_size(px(TEXT_SUPPORTING))
                                .text_color(rgb(palette.muted))
                                .child("Add another harness instance or an Agent Client Protocol command."),
                        ),
                )
                .child({
                    let close_focus = view.focus_for("add-wizard-close", cx);
                    let close_focused = close_focus.is_focused(window);
                    ghost_icon_action(
                        "add-wizard-close",
                        "×",
                        "Close Add harness",
                        false,
                        true,
                        &close_focus,
                        close_focused,
                        palette,
                        view.action_cb(cx, |this, _, cx| {
                            this.state.cancel_add_wizard();
                            cx.notify();
                        }),
                    )
                }),
        )
        .child(stepper);

    match wizard.step {
        AddStep::Kind => {
            let kinds = [
                (
                    HarnessKind::OpenCode,
                    "OpenCode",
                    "Another OpenCode instance with its own config folder and sign-in.",
                ),
                (
                    HarnessKind::ClaudeCode,
                    "Claude Code",
                    "Another Claude Code instance with its own config folder and sign-in.",
                ),
                (
                    HarnessKind::Acp,
                    "Agent Client Protocol",
                    "Any program that speaks the Agent Client Protocol by its command line.",
                ),
            ];
            let mut list = div().flex().flex_col().gap(px(8.0));
            for (kind, title, desc) in kinds {
                let active = wizard.kind == kind;
                let kind_id = format!("add-kind-{}", kind.as_str());
                let kind_focus = view.focus_for(&kind_id, cx);
                let kind_focused = kind_focus.is_focused(window);
                let card = div()
                    .id(kind_id)
                    .role(Role::RadioButton)
                    .aria_label(title)
                    .aria_selected(active)
                    .w_full()
                    .px(px(14.0))
                    .py(px(12.0))
                    .rounded(px(RADIUS_CONTROL))
                    .bg(rgb(palette.canvas))
                    .border_1()
                    .border_color(rgb(if kind_focused {
                        palette.focus
                    } else if active {
                        palette.accent
                    } else {
                        palette.line
                    }))
                    .cursor_pointer()
                    .hover(|s| s.opacity(0.92))
                    .flex()
                    .items_center()
                    .gap(px(12.0))
                    .child(harness_icon(
                        kind,
                        crate::state::default_accent_for(kind),
                        false,
                        24.0,
                        palette.canvas,
                        palette,
                    ))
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
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(rgb(palette.text))
                                    .child(title),
                            )
                            .child(
                                div()
                                    .text_size(px(TEXT_SUPPORTING))
                                    .text_color(rgb(palette.muted))
                                    .child(desc),
                            ),
                    )
                    .when(active, |d| {
                        d.child(
                            div()
                                .flex_none()
                                .w(px(18.0))
                                .h(px(18.0))
                                .rounded_full()
                                .bg(rgb(palette.accent))
                                .text_color(rgb(palette.on_accent))
                                .text_size(px(11.0))
                                .font_weight(FontWeight::BOLD)
                                .flex()
                                .items_center()
                                .justify_center()
                                .child("✓"),
                        )
                    });
                list = list.child(attach_activation_custom_border(
                    card,
                    &kind_focus,
                    true,
                    false,
                    view.action_cb(cx, move |this, _, cx| {
                        if let Some(w) = this.state.add_wizard.as_mut() {
                            w.select_kind(kind);
                        }
                        this.sync_wizard_inputs(cx);
                        cx.notify();
                    }),
                ));
            }
            body = body.child(list);
        }
        AddStep::Identity => {
            body = body.child(
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .child(flat_input_row(
                        "Name",
                        "Shown in Lever Settings and the Model picker.",
                        view.wiz_name_input.clone(),
                        palette,
                    ))
                    .child(hairline(palette))
                    .child(flat_input_row(
                        "ID",
                        "Fixed identifier saved in lever.json.",
                        view.wiz_id_input.clone(),
                        palette,
                    ))
                    .child(hairline(palette))
                    .child(render_inline_color_strip(
                        view,
                        "wiz-accent",
                        &wizard.accent,
                        view.wiz_accent_input.clone(),
                        connected,
                        palette,
                        window,
                        cx,
                        |this, hex, cx| {
                            if let Some(w) = this.state.add_wizard.as_mut() {
                                w.set_accent(hex.to_string());
                            }
                            this.sync_wizard_inputs(cx);
                            cx.notify();
                        },
                    )),
            );
        }
        AddStep::Settings => {
            let mut env_list = div().flex().flex_col().gap(px(4.0));
            for (idx, (k, v)) in wizard.env.iter().enumerate() {
                let rm_id = format!("wiz-rm-env-{idx}");
                let rm_focus = view.focus_for(&rm_id, cx);
                let rm_focused = rm_focus.is_focused(window);
                env_list = env_list.child(
                    div()
                        .w_full()
                        .px(px(20.0))
                        .py(px(4.0))
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .font_family(FONT_MONO)
                                .text_size(px(TEXT_TECHNICAL))
                                .text_color(rgb(palette.text))
                                .child(format!("{k}={v}")),
                        )
                        .child(ghost_icon_action(
                            rm_id,
                            "×",
                            format!("Remove environment variable {k}"),
                            false,
                            connected,
                            &rm_focus,
                            rm_focused,
                            palette,
                            view.action_cb(cx, move |this, _, cx| {
                                if let Some(w) = this.state.add_wizard.as_mut()
                                    && idx < w.env.len()
                                {
                                    w.env.remove(idx);
                                }
                                cx.notify();
                            }),
                        )),
                );
            }

            for (idx, (k, _)) in wizard.sensitive_env.iter().enumerate() {
                let rm_id = format!("wiz-rm-secret-{idx}");
                let rm_focus = view.focus_for(&rm_id, cx);
                let rm_focused = rm_focus.is_focused(window);
                env_list = env_list.child(
                    div()
                        .w_full()
                        .px(px(20.0))
                        .py(px(4.0))
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .child(
                                    div()
                                        .font_family(FONT_MONO)
                                        .text_size(px(TEXT_TECHNICAL))
                                        .text_color(rgb(palette.text))
                                        .child(k.clone()),
                                )
                                .child(
                                    div()
                                        .text_size(px(TEXT_SUPPORTING))
                                        .text_color(rgb(palette.muted))
                                        .child("Sensitive · keyring"),
                                ),
                        )
                        .child(ghost_icon_action(
                            rm_id,
                            "×",
                            format!("Remove sensitive variable {k}"),
                            false,
                            connected,
                            &rm_focus,
                            rm_focused,
                            palette,
                            view.action_cb(cx, move |this, _, cx| {
                                if let Some(w) = this.state.add_wizard.as_mut()
                                    && idx < w.sensitive_env.len()
                                {
                                    w.sensitive_env.remove(idx);
                                }
                                cx.notify();
                            }),
                        )),
                );
            }

            let wiz_add_env_focus = view.focus_for("wiz-add-env", cx);
            let wiz_add_env_focused = wiz_add_env_focus.is_focused(window);
            let wiz_sens_focus = view.focus_for("wiz-add-env-sensitive", cx);
            let wiz_sens_focused = wiz_sens_focus.is_focused(window);
            let wiz_sensitive = view.wiz_new_env_sensitive;
            body = body.child(
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .child(flat_input_row(
                        "Program path",
                        "Path or executable name on PATH.",
                        view.wiz_program_input.clone(),
                        palette,
                    ))
                    .child(hairline(palette))
                    .child(flat_input_row(
                        "Config folder",
                        "Separate folder keeps its sign-in and sessions apart.",
                        view.wiz_config_dir_input.clone(),
                        palette,
                    ))
                    .child(hairline(palette))
                    .child(flat_input_row(
                        "Launch arguments",
                        "Space-separated arguments passed at start.",
                        view.wiz_args_input.clone(),
                        palette,
                    ))
                    .child(hairline(palette))
                    .child(
                        div()
                            .w_full()
                            .px(px(20.0))
                            .pt(px(10.0))
                            .pb(px(4.0))
                            .text_size(px(TEXT_BODY))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(palette.text))
                            .child("Environment variables"),
                    )
                    .when(!wizard.env.is_empty() || !wizard.sensitive_env.is_empty(), |d| {
                        d.child(env_list)
                    })
                    .child(
                        div()
                            .w_full()
                            .px(px(20.0))
                            .py(px(6.0))
                            .flex()
                            .flex_col()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .w_full()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(div().w(px(150.0)).child(view.wiz_new_env_key_input.clone()))
                                    .child(div().flex_1().child(if wiz_sensitive {
                                        view.wiz_new_env_secret_input.clone()
                                    } else {
                                        view.wiz_new_env_val_input.clone()
                                    }))
                                    .child(ghost_action(
                                        "wiz-add-env",
                                        "+ Add",
                                        false,
                                        connected,
                                        &wiz_add_env_focus,
                                        wiz_add_env_focused,
                                        palette,
                                        view.action_cb(cx, |this, _, cx| {
                                            let k = this.wiz_new_env_key_input.read(cx).text().to_string();
                                            let key = k.trim();
                                            if key.is_empty() {
                                                return;
                                            }
                                            if this.wiz_new_env_sensitive {
                                                if this.wiz_new_env_secret_input.read(cx).text().is_empty() {
                                                    if let Some(w) = this.state.add_wizard.as_mut() {
                                                        w.error = Some(format!("Enter a secret value for {key}."));
                                                    }
                                                    cx.notify();
                                                    return;
                                                }
                                                let _ = this.wiz_new_env_key_input.update(cx, |i, cx| i.take_text(cx));
                                                let v = SecretValue::new(
                                                    this.wiz_new_env_secret_input.update(cx, |i, cx| i.take_text(cx)),
                                                );
                                                if let Some(w) = this.state.add_wizard.as_mut() {
                                                    w.error = None;
                                                    w.env.retain(|(ek, _)| ek != key);
                                                    w.sensitive_env.retain(|(ek, _)| ek != key);
                                                    w.sensitive_env.push((key.to_string(), v));
                                                }
                                            } else {
                                                let _ = this.wiz_new_env_key_input.update(cx, |i, cx| i.take_text(cx));
                                                let v = this.wiz_new_env_val_input.update(cx, |i, cx| i.take_text(cx));
                                                if let Some(w) = this.state.add_wizard.as_mut() {
                                                    w.error = None;
                                                    w.sensitive_env.retain(|(ek, _)| ek != key);
                                                    w.env.retain(|(ek, _)| ek != key);
                                                    w.env.push((key.to_string(), v));
                                                }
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
                                            .child("Sensitive — keep value in the keyring"),
                                    )
                                    .child(switch(
                                        "wiz-add-env-sensitive",
                                        "Mark new wizard variable sensitive",
                                        wiz_sensitive,
                                        connected,
                                        &wiz_sens_focus,
                                        wiz_sens_focused,
                                        palette,
                                        view.action_cb(cx, |this, _, cx| {
                                            this.wiz_new_env_sensitive = !this.wiz_new_env_sensitive;
                                            this.wiz_new_env_val_input.update(cx, |i, cx| {
                                                drop(SecretValue::new(i.take_text(cx)));
                                            });
                                            this.wiz_new_env_secret_input.update(cx, |i, cx| {
                                                drop(SecretValue::new(i.take_text(cx)));
                                            });
                                            cx.notify();
                                        }),
                                    )),
                            ),
                    ),
            );
        }
    }

    if let Some(err) = wizard.error.as_deref() {
        body = body.child(
            div()
                .text_size(px(TEXT_SUPPORTING))
                .text_color(rgb(palette.danger))
                .child(err.to_string()),
        );
    }

    let wiz_cancel_focus = view.focus_for("add-wizard-cancel", cx);
    let wiz_cancel_focused = wiz_cancel_focus.is_focused(window);
    let footer = div()
        .w_full()
        .pt(px(8.0))
        .flex()
        .items_center()
        .justify_end()
        .gap(px(8.0))
        .child(ghost_action(
            "add-wizard-cancel",
            "Cancel",
            false,
            true,
            &wiz_cancel_focus,
            wiz_cancel_focused,
            palette,
            view.action_cb(cx, |this, _, cx| {
                this.state.cancel_add_wizard();
                this.wiz_new_env_sensitive = false;
                this.clear_secret_inputs(cx);
                cx.notify();
            }),
        ))
        .when(wizard.step != AddStep::Kind, |d| {
            let back_focus = view.focus_for("add-wizard-back", cx);
            let back_focused = back_focus.is_focused(window);
            d.child(subtle_button(
                "add-wizard-back",
                "Back",
                false,
                false,
                true,
                &back_focus,
                back_focused,
                palette,
                view.action_cb(cx, |this, _, cx| {
                    if let Some(w) = this.state.add_wizard.as_mut() {
                        w.prev_step();
                    }
                    this.sync_wizard_inputs(cx);
                    cx.notify();
                }),
            ))
        })
        .child(if wizard.step == AddStep::Settings {
            let create_focus = view.focus_for("add-wizard-create", cx);
            let create_focused = create_focus.is_focused(window);
            subtle_button(
                "add-wizard-create",
                "Add harness",
                true,
                false,
                connected,
                &create_focus,
                create_focused,
                palette,
                view.action_cb(cx, |this, _, cx| {
                    this.pull_wizard_inputs(cx);
                    if this.state.finish_add_wizard(this.backend.as_ref()) {
                        this.wiz_new_env_sensitive = false;
                        this.clear_secret_inputs(cx);
                        this.sync_detail_inputs(cx);
                        this.spawn_preload_selected_models(cx);
                    }
                    cx.notify();
                }),
            )
        } else {
            let next_focus = view.focus_for("add-wizard-next", cx);
            let next_focused = next_focus.is_focused(window);
            subtle_button(
                "add-wizard-next",
                "Continue",
                true,
                false,
                connected,
                &next_focus,
                next_focused,
                palette,
                view.action_cb(cx, |this, _, cx| {
                    this.pull_wizard_inputs(cx);
                    if let Some(w) = this.state.add_wizard.as_mut() {
                        let _ = w.next_step();
                    }
                    this.sync_wizard_inputs(cx);
                    cx.notify();
                }),
            )
        });

    body.child(hairline(palette)).child(footer)
}

#[allow(clippy::too_many_arguments)]
fn render_inline_color_strip(
    view: &LeverSettingsView,
    id_prefix: &'static str,
    current_hex: &str,
    input: gpui::Entity<crowbar_ui::TextInput>,
    enabled: bool,
    palette: UiPalette,
    window: &Window,
    cx: &mut Context<LeverSettingsView>,
    on_pick: impl Fn(&mut LeverSettingsView, &'static str, &mut Context<LeverSettingsView>) + Copy + 'static,
) -> Div {
    let mut swatches = div().flex().items_center().gap(px(8.0));
    for (name, hex) in ACCENT_SWATCHES {
        let color_u32 = parse_hex_color(hex).unwrap_or(0x49d7e8);
        let active = current_hex.eq_ignore_ascii_case(hex);
        let hex_val = *hex;
        let sw_id = format!("{id_prefix}-{name}");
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
            .border_color(rgb(if sw_focused && enabled {
                palette.focus
            } else if active {
                palette.text
            } else {
                palette.canvas
            }))
            .when(enabled, |d| d.cursor_pointer().hover(|s| s.opacity(0.85)));
        swatches = swatches.child(attach_activation_custom_border(
            dot,
            &sw_focus,
            enabled,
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
                .child(div().w(px(96.0)).child(input)),
        )
}
