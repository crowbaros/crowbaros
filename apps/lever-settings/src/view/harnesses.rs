// SPDX-License-Identifier: MIT
//! The Harnesses page: left instance list (icon, name, version, state, switch)
//! and right detail panel (chosen instance in full or the 3-step Add harness
//! wizard).

use crate::state::{ACCENT_SWATCHES, AddHarnessWizard, AddStep, LeverSettingsState, parse_hex_color};
use crate::view::LeverSettingsView;
use crate::view::widgets::{
    compact_button, disconnected_banner, field_label, harness_badge, state_pill, toggle_switch,
};
use crowbar_ipc::protocol::{HarnessInstanceStatus, HarnessKind, InstanceState};
use crowbar_ui::{
    ButtonVariant, FONT_MONO, RADIUS_CARD, RADIUS_CONTROL, TEXT_BODY, TEXT_LABEL, TEXT_SECTION, TEXT_SUPPORTING,
    TEXT_TECHNICAL, TEXT_TITLE, UiPalette, badge, card, divider, section_header,
};
use gpui::{Context, Div, FontWeight, IntoElement, Role, Window, div, prelude::*, px, rgb};

pub fn render_harnesses(
    view: &LeverSettingsView,
    state: &LeverSettingsState,
    palette: UiPalette,
    _window: &mut Window,
    cx: &mut Context<LeverSettingsView>,
) -> impl IntoElement {
    let connected = state.connected;

    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(16.0))
        // Page header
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
                        .flex_col()
                        .gap(px(2.0))
                        .child(
                            div()
                                .text_size(px(TEXT_TITLE))
                                .font_weight(FontWeight::BOLD)
                                .text_color(rgb(palette.text))
                                .child("Harnesses"),
                        )
                        .child(
                            div()
                                .text_size(px(TEXT_SUPPORTING))
                                .text_color(rgb(palette.muted))
                                .child("Harnesses Lever can drive for the Agent on this machine."),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(compact_button(
                            "harnesses-check-again",
                            if state.checking { "Checking…" } else { "Check again" },
                            palette,
                            ButtonVariant::Secondary,
                            connected && !state.checking,
                            cx.listener(|this, _, _, cx| {
                                this.state.check_again(this.backend.as_ref());
                                this.sync_detail_inputs(cx);
                                cx.notify();
                            }),
                        ))
                        .child(compact_button(
                            "harnesses-add",
                            "Add harness",
                            palette,
                            ButtonVariant::Primary,
                            connected,
                            cx.listener(|this, _, _, cx| {
                                this.state.start_add_wizard();
                                this.sync_wizard_inputs(cx);
                                cx.notify();
                            }),
                        )),
                ),
        )
        .when(!connected, |d| {
            d.child(disconnected_banner(
                state
                    .connection_error
                    .as_deref()
                    .unwrap_or("Lever is not running. Changes are disabled until Lever starts."),
                palette,
            ))
        })
        // Master-detail split
        .child(
            div()
                .w_full()
                .flex()
                .items_start()
                .gap(px(16.0))
                .child(render_instance_list(state, palette, cx))
                .child(div().flex_1().min_w_0().flex().flex_col().gap(px(16.0)).child(
                    if let Some(wizard) = state.add_wizard.as_ref() {
                        render_add_wizard(view, wizard, connected, palette, cx)
                    } else if let Some(inst) = state.selected_instance() {
                        render_instance_detail(view, state, inst, palette, cx)
                    } else {
                        card(palette).child(div().text_size(px(TEXT_BODY)).text_color(rgb(palette.muted)).child(
                            if connected {
                                "Choose a harness on the left or add a new one."
                            } else {
                                "No harness list is available while Lever is stopped."
                            },
                        ))
                    },
                )),
        )
}

fn render_instance_list(state: &LeverSettingsState, palette: UiPalette, cx: &mut Context<LeverSettingsView>) -> Div {
    let connected = state.connected;
    let mut rail = div().w(px(248.0)).flex_none().flex().flex_col().gap(px(8.0));

    if state.instances.is_empty() {
        rail = rail.child(
            card(palette).child(
                div()
                    .text_size(px(TEXT_SUPPORTING))
                    .text_color(rgb(palette.muted))
                    .child(if connected {
                        "No harnesses configured."
                    } else {
                        "Unavailable while Lever is stopped."
                    }),
            ),
        );
        return rail;
    }

    for inst in &state.instances {
        let id = inst.config.id.clone();
        let selected = state.add_wizard.is_none() && state.selected_id.as_deref() == Some(id.as_str());
        let id_select = id.clone();
        let id_toggle = id.clone();
        let next_enabled = !inst.config.enabled;
        let version_text = inst.version.as_deref().map(|v| format!("v{v}"));

        rail = rail.child(
            div()
                .id(format!("harness-row-{id}"))
                .role(Role::ListItem)
                .aria_label(format!("{}, {}", inst.config.name, crate::state::state_label(inst)))
                .aria_selected(selected)
                .w_full()
                .p(px(12.0))
                .rounded(px(RADIUS_CARD))
                .bg(rgb(if selected {
                    palette.surface_elevated
                } else {
                    palette.surface
                }))
                .border_2()
                .border_color(rgb(if selected { palette.focus } else { palette.line }))
                .cursor_pointer()
                .hover(|s| s.opacity(0.92))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.state.select_instance(&id_select, this.backend.as_ref());
                    this.sync_detail_inputs(cx);
                    cx.notify();
                }))
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .gap(px(10.0))
                        .child(harness_badge(inst.config.kind, &inst.config.accent, 30.0))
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
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(rgb(palette.text))
                                        .truncate()
                                        .child(inst.config.name.clone()),
                                )
                                .when_some(version_text, |d, v| {
                                    d.child(
                                        div()
                                            .font_family(FONT_MONO)
                                            .text_size(px(TEXT_TECHNICAL))
                                            .text_color(rgb(palette.muted))
                                            .child(v),
                                    )
                                }),
                        ),
                )
                .child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(state_pill(inst, palette))
                        .child(toggle_switch(
                            format!("harness-switch-{id}"),
                            format!("Enable {}", inst.config.name),
                            inst.config.enabled,
                            connected,
                            palette,
                            cx.listener(move |this, _, _, cx| {
                                this.state
                                    .toggle_instance_enabled(&id_toggle, next_enabled, this.backend.as_ref());
                                this.sync_detail_inputs(cx);
                                cx.notify();
                            }),
                        )),
                ),
        );
    }

    rail
}

fn render_add_wizard(
    view: &LeverSettingsView,
    wizard: &AddHarnessWizard,
    connected: bool,
    palette: UiPalette,
    cx: &mut Context<LeverSettingsView>,
) -> Div {
    let step_num = match wizard.step {
        AddStep::Kind => 1,
        AddStep::Identity => 2,
        AddStep::Settings => 3,
    };
    let step_title = match wizard.step {
        AddStep::Kind => "Choose a harness kind",
        AddStep::Identity => "Name, ID, and colour",
        AddStep::Settings => "Program, folder, and launch settings",
    };

    let mut body = card(palette).border_color(rgb(palette.focus)).child(
        div()
            .w_full()
            .flex()
            .items_center()
            .justify_between()
            .child(section_header(
                format!("Add harness — Step {step_num} of 3: {step_title}"),
                None,
                palette,
            ))
            .child(compact_button(
                "add-wizard-cancel",
                "Cancel",
                palette,
                ButtonVariant::Ghost,
                true,
                cx.listener(|this, _, _, cx| {
                    this.state.cancel_add_wizard();
                    cx.notify();
                }),
            )),
    );

    match wizard.step {
        AddStep::Kind => {
            let kinds = [
                (
                    HarnessKind::OpenCode,
                    "OpenCode",
                    "Add another OpenCode instance with its own config folder and sign-in.",
                ),
                (
                    HarnessKind::ClaudeCode,
                    "Claude Code",
                    "Add another Claude Code instance with its own config folder and account.",
                ),
                (
                    HarnessKind::Acp,
                    "Agent Client Protocol",
                    "Any program that speaks the Agent Client Protocol by its command line.",
                ),
            ];
            let mut list = div().flex().flex_col().gap(px(10.0));
            for (kind, title, desc) in kinds {
                let active = wizard.kind == kind;
                list = list.child(
                    div()
                        .id(format!("add-kind-{}", kind.as_str()))
                        .role(Role::RadioButton)
                        .aria_label(title)
                        .aria_selected(active)
                        .w_full()
                        .p(px(12.0))
                        .rounded(px(RADIUS_CONTROL))
                        .bg(rgb(if active {
                            palette.surface_elevated
                        } else {
                            palette.canvas
                        }))
                        .border_2()
                        .border_color(rgb(if active { palette.focus } else { palette.line }))
                        .cursor_pointer()
                        .hover(|s| s.opacity(0.9))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(w) = this.state.add_wizard.as_mut() {
                                w.select_kind(kind);
                            }
                            this.sync_wizard_inputs(cx);
                            cx.notify();
                        }))
                        .flex()
                        .items_center()
                        .gap(px(12.0))
                        .child(harness_badge(kind, crate::state::default_accent_for(kind), 32.0))
                        .child(
                            div()
                                .flex_1()
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .child(
                                    div()
                                        .text_size(px(TEXT_LABEL))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(rgb(palette.text))
                                        .child(title),
                                )
                                .child(
                                    div()
                                        .text_size(px(TEXT_SUPPORTING))
                                        .text_color(rgb(palette.muted))
                                        .child(desc),
                                ),
                        ),
                );
            }
            body = body.child(list);
        }
        AddStep::Identity => {
            body = body
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .child(field_label(
                            "Name",
                            Some("Shown in Lever Settings and the Model picker."),
                            palette,
                        ))
                        .child(view.wiz_name_input.clone()),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .child(field_label(
                            "ID",
                            Some("Fixed identifier saved in lever.json and thread records."),
                            palette,
                        ))
                        .child(view.wiz_id_input.clone()),
                )
                .child(render_accent_picker(
                    "wiz-accent",
                    &wizard.accent,
                    view.wiz_accent_input.clone(),
                    connected,
                    palette,
                    cx,
                    |this, hex, cx| {
                        if let Some(w) = this.state.add_wizard.as_mut() {
                            w.set_accent(hex.to_string());
                        }
                        this.sync_wizard_inputs(cx);
                        cx.notify();
                    },
                ));
        }
        AddStep::Settings => {
            let mut args_list = div().flex().flex_wrap().gap(px(6.0));
            for (idx, arg) in wizard.args.iter().enumerate() {
                args_list = args_list.child(
                    div()
                        .px(px(8.0))
                        .py(px(4.0))
                        .rounded(px(6.0))
                        .bg(rgb(palette.canvas))
                        .border_1()
                        .border_color(rgb(palette.line))
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            div()
                                .font_family(FONT_MONO)
                                .text_size(px(TEXT_TECHNICAL))
                                .text_color(rgb(palette.text))
                                .child(arg.clone()),
                        )
                        .child(compact_button(
                            format!("wiz-rm-arg-{idx}"),
                            "×",
                            palette,
                            ButtonVariant::Ghost,
                            connected,
                            cx.listener(move |this, _, _, cx| {
                                if let Some(w) = this.state.add_wizard.as_mut()
                                    && idx < w.args.len()
                                {
                                    w.args.remove(idx);
                                }
                                cx.notify();
                            }),
                        )),
                );
            }

            let mut env_list = div().flex().flex_col().gap(px(6.0));
            for (idx, (k, v)) in wizard.env.iter().enumerate() {
                env_list = env_list.child(
                    div()
                        .w_full()
                        .px(px(10.0))
                        .py(px(6.0))
                        .rounded(px(6.0))
                        .bg(rgb(palette.canvas))
                        .border_1()
                        .border_color(rgb(palette.line))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            div()
                                .font_family(FONT_MONO)
                                .text_size(px(TEXT_TECHNICAL))
                                .text_color(rgb(palette.text))
                                .child(format!("{k}={v}")),
                        )
                        .child(compact_button(
                            format!("wiz-rm-env-{idx}"),
                            "Remove",
                            palette,
                            ButtonVariant::Ghost,
                            connected,
                            cx.listener(move |this, _, _, cx| {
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

            body = body
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .child(field_label(
                            "Program path",
                            Some("Path or executable name on PATH."),
                            palette,
                        ))
                        .child(view.wiz_program_input.clone()),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .child(field_label(
                            "Config folder",
                            Some("Separate folder gives this instance its own sign-in and sessions."),
                            palette,
                        ))
                        .child(view.wiz_config_dir_input.clone()),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .child(field_label("Launch arguments", None, palette))
                        .when(!wizard.args.is_empty(), |d| d.child(args_list))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .child(div().flex_1().child(view.wiz_new_arg_input.clone()))
                                .child(compact_button(
                                    "wiz-add-arg",
                                    "Add arg",
                                    palette,
                                    ButtonVariant::Secondary,
                                    connected,
                                    cx.listener(|this, _, _, cx| {
                                        let val = this.wiz_new_arg_input.update(cx, |i, cx| i.take_text(cx));
                                        let trimmed = val.trim();
                                        if !trimmed.is_empty()
                                            && let Some(w) = this.state.add_wizard.as_mut()
                                        {
                                            w.args.push(trimmed.to_string());
                                        }
                                        cx.notify();
                                    }),
                                )),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .child(field_label(
                            "Environment variables",
                            Some("Plain-text variables passed when starting this harness."),
                            palette,
                        ))
                        .when(!wizard.env.is_empty(), |d| d.child(env_list))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .child(div().w(px(170.0)).child(view.wiz_new_env_key_input.clone()))
                                .child(div().flex_1().child(view.wiz_new_env_val_input.clone()))
                                .child(compact_button(
                                    "wiz-add-env",
                                    "Add variable",
                                    palette,
                                    ButtonVariant::Secondary,
                                    connected,
                                    cx.listener(|this, _, _, cx| {
                                        let k = this.wiz_new_env_key_input.update(cx, |i, cx| i.take_text(cx));
                                        let v = this.wiz_new_env_val_input.update(cx, |i, cx| i.take_text(cx));
                                        let key = k.trim();
                                        if !key.is_empty()
                                            && let Some(w) = this.state.add_wizard.as_mut()
                                        {
                                            w.env.retain(|(ek, _)| ek != key);
                                            w.env.push((key.to_string(), v));
                                        }
                                        cx.notify();
                                    }),
                                )),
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

    let mut nav = div().w_full().pt(px(8.0)).flex().items_center().justify_between();
    nav = nav.child(if wizard.step == AddStep::Kind {
        div()
    } else {
        div().child(compact_button(
            "add-wizard-back",
            "Back",
            palette,
            ButtonVariant::Secondary,
            true,
            cx.listener(|this, _, _, cx| {
                if let Some(w) = this.state.add_wizard.as_mut() {
                    w.prev_step();
                }
                this.sync_wizard_inputs(cx);
                cx.notify();
            }),
        ))
    });
    nav = nav.child(if wizard.step == AddStep::Settings {
        compact_button(
            "add-wizard-create",
            "Add harness",
            palette,
            ButtonVariant::Primary,
            connected,
            cx.listener(|this, _, _, cx| {
                this.pull_wizard_inputs(cx);
                if this.state.finish_add_wizard(this.backend.as_ref()) {
                    this.sync_detail_inputs(cx);
                }
                cx.notify();
            }),
        )
    } else {
        compact_button(
            "add-wizard-next",
            "Next",
            palette,
            ButtonVariant::Primary,
            connected,
            cx.listener(|this, _, _, cx| {
                this.pull_wizard_inputs(cx);
                if let Some(w) = this.state.add_wizard.as_mut() {
                    let _ = w.next_step();
                }
                this.sync_wizard_inputs(cx);
                cx.notify();
            }),
        )
    });

    body.child(divider(palette)).child(nav)
}

fn render_instance_detail(
    view: &LeverSettingsView,
    state: &LeverSettingsState,
    inst: &HarnessInstanceStatus,
    palette: UiPalette,
    cx: &mut Context<LeverSettingsView>,
) -> Div {
    let connected = state.connected;
    let id = inst.config.id.clone();
    let draft = state.draft.as_ref();
    let dirty = state.draft_is_dirty();
    let accent = draft.map(|d| d.accent.as_str()).unwrap_or(inst.config.accent.as_str());
    let can_sign_in = connected
        && inst.config.kind != HarnessKind::Acp
        && inst.config.enabled
        && !matches!(inst.state, InstanceState::NotInstalled | InstanceState::Off);

    let mut stack = div().w_full().flex().flex_col().gap(px(16.0));

    // 1. Overview & status card
    let id_sign_in = id.clone();
    stack = stack.child(
        card(palette)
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
                            .gap(px(12.0))
                            .child(harness_badge(inst.config.kind, accent, 36.0))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(3.0))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(8.0))
                                            .child(
                                                div()
                                                    .text_size(px(TEXT_SECTION))
                                                    .font_weight(FontWeight::BOLD)
                                                    .text_color(rgb(palette.text))
                                                    .child(inst.config.name.clone()),
                                            )
                                            .child(badge(inst.config.kind.label(), palette, false))
                                            .when_some(inst.version.clone(), |d, v| {
                                                d.child(
                                                    div()
                                                        .font_family(FONT_MONO)
                                                        .text_size(px(TEXT_TECHNICAL))
                                                        .text_color(rgb(palette.muted))
                                                        .child(format!("v{v}")),
                                                )
                                            }),
                                    )
                                    .child(state_pill(inst, palette)),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .when(inst.config.kind != HarnessKind::Acp, |d| {
                                d.child(compact_button(
                                    format!("harness-sign-in-{id}"),
                                    "Sign in",
                                    palette,
                                    ButtonVariant::Secondary,
                                    can_sign_in,
                                    cx.listener(move |this, _, _, cx| {
                                        this.state.sign_in(&id_sign_in, this.backend.as_ref());
                                        cx.notify();
                                    }),
                                ))
                            })
                            .child(if inst.builtin {
                                compact_button(
                                    format!("harness-reset-{id}"),
                                    "Reset",
                                    palette,
                                    ButtonVariant::Ghost,
                                    connected,
                                    cx.listener(|this, _, _, cx| {
                                        this.state.request_reset_selected();
                                        cx.notify();
                                    }),
                                )
                            } else {
                                compact_button(
                                    format!("harness-remove-{id}"),
                                    "Remove",
                                    palette,
                                    ButtonVariant::Danger,
                                    connected,
                                    cx.listener(|this, _, _, cx| {
                                        this.state.request_remove_selected();
                                        cx.notify();
                                    }),
                                )
                            }),
                    ),
            )
            .when_some(inst.state_detail.clone(), |c, detail| {
                c.child(
                    div()
                        .text_size(px(TEXT_SUPPORTING))
                        .text_color(rgb(palette.muted))
                        .child(detail),
                )
            })
            .child(
                div()
                    .font_family(FONT_MONO)
                    .text_size(px(TEXT_TECHNICAL))
                    .text_color(rgb(palette.muted))
                    .child(format!("ID: {}", inst.config.id)),
            ),
    );

    // 2. OpenCode free hosted Models card (OpenCode instances only)
    if inst.config.kind == HarnessKind::OpenCode {
        let id_free = id.clone();
        let free_on = inst.config.free_hosted_models;
        stack = stack.child(
            card(palette).child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.0))
                    .child(div().flex_1().min_w_0().child(section_header(
                        "OpenCode free hosted Models",
                        Some("Offer OpenCode's hosted free Models in the picker. Requests go to OpenCode's makers."),
                        palette,
                    )))
                    .child(toggle_switch(
                        format!("harness-free-models-{id}"),
                        "OpenCode free hosted Models",
                        free_on,
                        connected,
                        palette,
                        cx.listener(move |this, _, _, cx| {
                            this.state
                                .toggle_free_hosted_models(&id_free, !free_on, this.backend.as_ref());
                            cx.notify();
                        }),
                    )),
            ),
        );
    }

    // 3. Identity & Launch settings card
    let draft_args = draft.map(|d| d.args.as_slice()).unwrap_or(&inst.config.args);
    let draft_env: Vec<(String, String)> = draft
        .map(|d| d.env.clone())
        .unwrap_or_else(|| inst.config.env.iter().map(|(k, v)| (k.clone(), v.clone())).collect());

    let mut args_chips = div().flex().flex_wrap().gap(px(6.0));
    for (idx, arg) in draft_args.iter().enumerate() {
        args_chips = args_chips.child(
            div()
                .px(px(8.0))
                .py(px(4.0))
                .rounded(px(6.0))
                .bg(rgb(palette.canvas))
                .border_1()
                .border_color(rgb(palette.line))
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(
                    div()
                        .font_family(FONT_MONO)
                        .text_size(px(TEXT_TECHNICAL))
                        .text_color(rgb(palette.text))
                        .child(arg.clone()),
                )
                .child(compact_button(
                    format!("detail-rm-arg-{idx}"),
                    "×",
                    palette,
                    ButtonVariant::Ghost,
                    connected,
                    cx.listener(move |this, _, _, cx| {
                        if let Some(d) = this.state.draft.as_mut()
                            && idx < d.args.len()
                        {
                            d.args.remove(idx);
                        }
                        cx.notify();
                    }),
                )),
        );
    }

    let mut env_rows = div().flex().flex_col().gap(px(6.0));
    for (idx, (k, v)) in draft_env.iter().enumerate() {
        env_rows = env_rows.child(
            div()
                .w_full()
                .px(px(10.0))
                .py(px(6.0))
                .rounded(px(6.0))
                .bg(rgb(palette.canvas))
                .border_1()
                .border_color(rgb(palette.line))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    div()
                        .font_family(FONT_MONO)
                        .text_size(px(TEXT_TECHNICAL))
                        .text_color(rgb(palette.text))
                        .child(format!("{k}={v}")),
                )
                .child(compact_button(
                    format!("detail-rm-env-{idx}"),
                    "Remove",
                    palette,
                    ButtonVariant::Ghost,
                    connected,
                    cx.listener(move |this, _, _, cx| {
                        if let Some(d) = this.state.draft.as_mut()
                            && idx < d.env.len()
                        {
                            d.env.remove(idx);
                        }
                        cx.notify();
                    }),
                )),
        );
    }

    stack = stack.child(
        card(palette)
            .child(section_header(
                "Instance settings",
                Some("Launch changes apply the next time Lever starts a process for this harness."),
                palette,
            ))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(field_label("Name", None, palette))
                    .child(view.name_input.clone()),
            )
            .child(render_accent_picker(
                "detail-accent",
                accent,
                view.accent_input.clone(),
                connected,
                palette,
                cx,
                |this, hex, cx| {
                    this.pull_detail_inputs(cx);
                    this.state.set_draft_accent_and_save(hex, this.backend.as_ref());
                    this.sync_detail_inputs(cx);
                    cx.notify();
                },
            ))
            .child(divider(palette))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(field_label("Program path", None, palette))
                    .child(view.program_input.clone()),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(field_label(
                        "Config folder",
                        Some("Leave blank for the harness's default folder."),
                        palette,
                    ))
                    .child(view.config_dir_input.clone()),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(field_label("Launch arguments", None, palette))
                    .when(!draft_args.is_empty(), |d| d.child(args_chips))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(div().flex_1().child(view.new_arg_input.clone()))
                            .child(compact_button(
                                "detail-add-arg",
                                "Add arg",
                                palette,
                                ButtonVariant::Secondary,
                                connected,
                                cx.listener(|this, _, _, cx| {
                                    let val = this.new_arg_input.update(cx, |i, cx| i.take_text(cx));
                                    let trimmed = val.trim();
                                    if !trimmed.is_empty()
                                        && let Some(d) = this.state.draft.as_mut()
                                    {
                                        d.args.push(trimmed.to_string());
                                    }
                                    cx.notify();
                                }),
                            )),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(field_label(
                        "Environment variables",
                        Some("Plain-text variables passed to this harness."),
                        palette,
                    ))
                    .when(!draft_env.is_empty(), |d| d.child(env_rows))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(div().w(px(160.0)).child(view.new_env_key_input.clone()))
                            .child(div().flex_1().child(view.new_env_val_input.clone()))
                            .child(compact_button(
                                "detail-add-env",
                                "Add variable",
                                palette,
                                ButtonVariant::Secondary,
                                connected,
                                cx.listener(|this, _, _, cx| {
                                    let k = this.new_env_key_input.update(cx, |i, cx| i.take_text(cx));
                                    let v = this.new_env_val_input.update(cx, |i, cx| i.take_text(cx));
                                    let key = k.trim();
                                    if !key.is_empty()
                                        && let Some(d) = this.state.draft.as_mut()
                                    {
                                        d.env.retain(|(ek, _)| ek != key);
                                        d.env.push((key.to_string(), v));
                                    }
                                    cx.notify();
                                }),
                            )),
                    ),
            )
            .child(
                div()
                    .pt(px(4.0))
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(px(8.0))
                    .child(compact_button(
                        "detail-discard",
                        "Discard",
                        palette,
                        ButtonVariant::Ghost,
                        connected && dirty,
                        cx.listener(|this, _, _, cx| {
                            this.state.discard_draft();
                            this.sync_detail_inputs(cx);
                            cx.notify();
                        }),
                    ))
                    .child(compact_button(
                        "detail-save",
                        "Save settings",
                        palette,
                        ButtonVariant::Primary,
                        connected && dirty,
                        cx.listener(|this, _, _, cx| {
                            this.pull_detail_inputs(cx);
                            this.state.save_draft(this.backend.as_ref());
                            this.sync_detail_inputs(cx);
                            cx.notify();
                        }),
                    )),
            ),
    );

    // 4. Models card (hide, star, order, add)
    stack = stack.child(render_models_card(view, state, inst, palette, cx));

    stack
}

fn render_models_card(
    view: &LeverSettingsView,
    state: &LeverSettingsState,
    inst: &HarnessInstanceStatus,
    palette: UiPalette,
    cx: &mut Context<LeverSettingsView>,
) -> Div {
    let connected = state.connected;
    let id = inst.config.id.clone();
    let offer = state.offers.get(&id);
    let hidden = &inst.config.models.hidden;
    let starred = &inst.config.models.starred;

    struct Row {
        id: String,
        name: String,
        provider: Option<String>,
        added: bool,
        starred: bool,
        hidden: bool,
    }

    let mut rows: Vec<Row> = Vec::new();
    if let Some(offer) = offer {
        for m in &offer.models {
            rows.push(Row {
                id: m.id.clone(),
                name: m.name.clone(),
                provider: m.provider_name.clone().or_else(|| m.provider.clone()),
                added: m.added || inst.config.models.added.iter().any(|a| a.id == m.id),
                starred: m.starred || starred.iter().any(|s| s == &m.id),
                hidden: hidden.iter().any(|h| h == &m.id),
            });
        }
    }
    for a in &inst.config.models.added {
        if !rows.iter().any(|r| r.id == a.id) {
            rows.push(Row {
                id: a.id.clone(),
                name: a.name.clone(),
                provider: a.provider_name.clone().or_else(|| a.provider.clone()),
                added: true,
                starred: starred.iter().any(|s| s == &a.id),
                hidden: hidden.iter().any(|h| h == &a.id),
            });
        }
    }

    let id_refresh = id.clone();
    let id_add = id.clone();
    let mut list = div().flex().flex_col().gap(px(6.0));
    let total = rows.len();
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

        list = list.child(
            div()
                .w_full()
                .px(px(10.0))
                .py(px(8.0))
                .rounded(px(8.0))
                .bg(rgb(palette.canvas))
                .border_1()
                .border_color(rgb(palette.line))
                .when(row.hidden, |d| d.opacity(0.6))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .child(
                                    div()
                                        .text_size(px(TEXT_BODY))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(rgb(palette.text))
                                        .truncate()
                                        .child(row.name),
                                )
                                .when(row.added, |d| d.child(badge("Added", palette, false)))
                                .when(row.hidden, |d| d.child(badge("Hidden", palette, false))),
                        )
                        .child(
                            div()
                                .font_family(FONT_MONO)
                                .text_size(px(TEXT_TECHNICAL))
                                .text_color(rgb(palette.muted))
                                .truncate()
                                .child(match row.provider {
                                    Some(p) => format!("{} · {p}", row.id),
                                    None => row.id,
                                }),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(4.0))
                        .child(compact_button(
                            format!("model-star-{idx}"),
                            if row.starred { "★" } else { "☆" },
                            palette,
                            if row.starred {
                                ButtonVariant::Primary
                            } else {
                                ButtonVariant::Ghost
                            },
                            connected,
                            cx.listener(move |this, _, _, cx| {
                                this.state
                                    .toggle_model_starred(&inst_star, &mid_star, this.backend.as_ref());
                                cx.notify();
                            }),
                        ))
                        .child(compact_button(
                            format!("model-hide-{idx}"),
                            if row.hidden { "Show" } else { "Hide" },
                            palette,
                            ButtonVariant::Ghost,
                            connected,
                            cx.listener(move |this, _, _, cx| {
                                this.state
                                    .toggle_model_hidden(&inst_hide, &mid_hide, this.backend.as_ref());
                                cx.notify();
                            }),
                        ))
                        .child(compact_button(
                            format!("model-up-{idx}"),
                            "↑",
                            palette,
                            ButtonVariant::Ghost,
                            connected && idx > 0,
                            cx.listener(move |this, _, _, cx| {
                                this.state.move_model(&inst_up, &mid_up, -1, this.backend.as_ref());
                                cx.notify();
                            }),
                        ))
                        .child(compact_button(
                            format!("model-down-{idx}"),
                            "↓",
                            palette,
                            ButtonVariant::Ghost,
                            connected && idx + 1 < total,
                            cx.listener(move |this, _, _, cx| {
                                this.state.move_model(&inst_down, &mid_down, 1, this.backend.as_ref());
                                cx.notify();
                            }),
                        ))
                        .when(row.added, |d| {
                            d.child(compact_button(
                                format!("model-rm-{idx}"),
                                "×",
                                palette,
                                ButtonVariant::Danger,
                                connected,
                                cx.listener(move |this, _, _, cx| {
                                    this.state.remove_custom_model(&inst_rm, &mid_rm, this.backend.as_ref());
                                    cx.notify();
                                }),
                            ))
                        }),
                ),
        );
    }

    card(palette)
        .child(
            div()
                .w_full()
                .flex()
                .items_center()
                .justify_between()
                .child(section_header(
                    "Models",
                    Some("Star, hide, reorder, or add Models for this harness."),
                    palette,
                ))
                .child(compact_button(
                    format!("models-refresh-{id}"),
                    "Refresh",
                    palette,
                    ButtonVariant::Secondary,
                    connected && inst.config.enabled,
                    cx.listener(move |this, _, _, cx| {
                        this.state.refresh_models_for(&id_refresh, this.backend.as_ref());
                        cx.notify();
                    }),
                )),
        )
        .child(if total == 0 {
            div()
                .text_size(px(TEXT_SUPPORTING))
                .text_color(rgb(palette.muted))
                .child("No Models listed yet. Sign in, switch free hosted Models on, or add a Model ID below.")
        } else {
            list
        })
        .child(divider(palette))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(field_label(
                    "Add Model",
                    Some("Offer a Model ID the harness does not list."),
                    palette,
                ))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(div().flex_1().child(view.new_model_id_input.clone()))
                        .child(div().w(px(150.0)).child(view.new_model_name_input.clone()))
                        .child(div().w(px(120.0)).child(view.new_model_provider_input.clone()))
                        .child(compact_button(
                            "models-add-submit",
                            "Add",
                            palette,
                            ButtonVariant::Secondary,
                            connected,
                            cx.listener(move |this, _, _, cx| {
                                let mid = this.new_model_id_input.update(cx, |i, cx| i.take_text(cx));
                                let name = this.new_model_name_input.update(cx, |i, cx| i.take_text(cx));
                                let prov = this.new_model_provider_input.update(cx, |i, cx| i.take_text(cx));
                                this.state
                                    .add_custom_model(&id_add, &mid, &name, &prov, this.backend.as_ref());
                                cx.notify();
                            }),
                        )),
                ),
        )
}

fn render_accent_picker(
    id_prefix: &'static str,
    current_hex: &str,
    input: gpui::Entity<crowbar_ui::TextInput>,
    enabled: bool,
    palette: UiPalette,
    cx: &mut Context<LeverSettingsView>,
    on_pick: impl Fn(&mut LeverSettingsView, &'static str, &mut Context<LeverSettingsView>) + Copy + 'static,
) -> Div {
    let mut swatches = div().flex().items_center().flex_wrap().gap(px(8.0));
    for (name, hex) in ACCENT_SWATCHES {
        let color_u32 = parse_hex_color(hex).unwrap_or(0x49d7e8);
        let active = current_hex.eq_ignore_ascii_case(hex);
        let hex_val = *hex;
        swatches = swatches.child(
            div()
                .id(format!("{id_prefix}-{name}"))
                .role(Role::RadioButton)
                .aria_label(format!("Accent colour {name}"))
                .aria_selected(active)
                .w(px(26.0))
                .h(px(26.0))
                .rounded_full()
                .bg(rgb(color_u32))
                .border_2()
                .border_color(rgb(if active { palette.text } else { palette.line }))
                .when(enabled, |d| d.cursor_pointer().hover(|s| s.opacity(0.85)))
                .when(!enabled, |d| d.opacity(0.5))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if enabled {
                        on_pick(this, hex_val, cx);
                    }
                })),
        );
    }

    div()
        .flex()
        .flex_col()
        .gap(px(6.0))
        .child(field_label("Accent colour", None, palette))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(12.0))
                .child(swatches)
                .child(div().w(px(110.0)).child(input)),
        )
}
