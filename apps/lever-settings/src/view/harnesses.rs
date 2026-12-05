// SPDX-License-Identifier: MIT
//! The Harnesses page: ONE unified split panel matching T3 Code's quiet,
//! flat, hairline-divided layout (left instance rail + right flat editor or
//! 3-step Add harness wizard) with CrowbarOS's `DESIGN.md` palette.

use crate::state::{ACCENT_SWATCHES, AddHarnessWizard, AddStep, LeverSettingsState, parse_hex_color};
use crate::view::LeverSettingsView;
use crate::view::widgets::{
    accent_u32, disconnected_notice, ghost_action, hairline, harness_icon, status_line, subtle_button, switch,
};
use crowbar_ipc::protocol::{HarnessInstanceStatus, HarnessKind, InstanceState};
use crowbar_ui::{
    FONT_MONO, RADIUS_CARD, RADIUS_CONTROL, TEXT_BODY, TEXT_LABEL, TEXT_SECTION, TEXT_SUPPORTING, TEXT_TECHNICAL,
    UiPalette,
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
                        .child(ghost_action(
                            "harnesses-add-top",
                            "+",
                            false,
                            connected,
                            palette,
                            cx.listener(|this, _, _, cx| {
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
                    palette,
                    cx.listener(|this, _, _, cx| {
                        this.state.check_again(this.backend.as_ref());
                        this.sync_detail_inputs(cx);
                        cx.notify();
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
                .child(render_left_rail(state, palette, cx))
                .child(div().w(px(1.0)).h_full().bg(rgb(palette.line)).opacity(0.45))
                .child(
                    div()
                        .id("harnesses-detail-scroll")
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .overflow_y_scroll()
                        .child(if let Some(wizard) = state.add_wizard.as_ref() {
                            render_add_wizard(view, wizard, connected, palette, cx)
                        } else if let Some(inst) = state.selected_instance() {
                            render_instance_detail(view, state, inst, palette, cx)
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
    state: &LeverSettingsState,
    palette: UiPalette,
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

        rail = rail.child(
            div()
                .id(format!("harness-row-{id}"))
                .role(Role::ListItem)
                .aria_label(format!("{}, {}", inst.config.name, crate::state::state_label(inst)))
                .aria_selected(selected)
                .w_full()
                .px(px(14.0))
                .py(px(12.0))
                .when(selected, |d| d.bg(rgb(palette.surface)))
                .when(!selected, |d| d.hover(move |s| s.bg(rgb(palette.surface))))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.state.select_instance(&id_select, this.backend.as_ref());
                    this.color_picker_open = false;
                    this.adding_env = false;
                    this.adding_model = false;
                    this.sync_detail_inputs(cx);
                    cx.notify();
                }))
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
                        .child(
                            div()
                                .pt(px(2.0))
                                .child(harness_icon(inst.config.kind, &inst.config.accent, 20.0)),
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
                                .child(status_line(inst, palette)),
                        ),
                )
                .child(switch(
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
        );
    }

    // Flat "+ Add harness" row at bottom of list (matching T3 Code)
    if !state.instances.is_empty() {
        rail = rail.child(hairline(palette));
    }
    rail = rail.child(
        div()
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
            .on_click(cx.listener(move |this, _, _, cx| {
                if connected {
                    this.open_add_wizard(cx);
                    cx.notify();
                }
            }))
            .child("+")
            .child("Add harness"),
    );

    rail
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
                    .child(harness_icon(inst.config.kind, accent, 22.0))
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
                        d.child(ghost_action(
                            "detail-discard",
                            "Discard",
                            false,
                            true,
                            palette,
                            cx.listener(|this, _, _, cx| {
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
                            palette,
                            cx.listener(|this, _, _, cx| {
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
                        ghost_action(
                            format!("harness-reset-{id}"),
                            "↺",
                            false,
                            connected,
                            palette,
                            cx.listener(|this, _, _, cx| {
                                this.state.request_reset_selected();
                                cx.notify();
                            }),
                        )
                    } else {
                        ghost_action(
                            format!("harness-remove-{id}"),
                            "Remove",
                            true,
                            connected,
                            palette,
                            cx.listener(|this, _, _, cx| {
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
                    .child(status_line(inst, palette))
                    .when_some(inst.state_detail.clone(), |d, detail| {
                        d.child(
                            div()
                                .text_size(px(TEXT_SUPPORTING))
                                .text_color(rgb(palette.muted))
                                .child(detail),
                        )
                    }),
            )
            .when(inst.config.kind != HarnessKind::Acp, |d| {
                d.child(ghost_action(
                    format!("harness-sign-in-{id}"),
                    "Sign in",
                    false,
                    can_sign_in,
                    palette,
                    cx.listener(move |this, _, _, cx| {
                        this.state.sign_in(&id_sign_in, this.backend.as_ref());
                        cx.notify();
                    }),
                ))
            }),
    );

    // 3. Display name + compact inline accent colour dot (opens swatch strip on click)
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
                        .child(
                            div()
                                .id("detail-accent-trigger")
                                .role(Role::Button)
                                .aria_label("Choose accent colour")
                                .w(px(20.0))
                                .h(px(20.0))
                                .rounded_full()
                                .bg(rgb(accent_color))
                                .border_1()
                                .border_color(rgb(if view.color_picker_open {
                                    palette.text
                                } else {
                                    palette.line
                                }))
                                .when(connected, |d| d.cursor_pointer().hover(|s| s.opacity(0.85)))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if connected {
                                        this.color_picker_open = !this.color_picker_open;
                                        cx.notify();
                                    }
                                })),
                        )
                        .child(div().w(px(220.0)).child(view.name_input.clone())),
                ),
        )
        .when(view.color_picker_open, |d| {
            d.child(render_inline_color_strip(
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
                    this.color_picker_open = false;
                    cx.notify();
                },
            ))
        });

    // 4. OpenCode free hosted Models (flat inline row, OpenCode only)
    if inst.config.kind == HarnessKind::OpenCode {
        let id_free = id.clone();
        let free_on = inst.config.free_hosted_models;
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

    // 6. Environment section (plain text variables; + Add variable reveals inputs inline)
    let draft_env: Vec<(String, String)> = draft
        .map(|d| d.env.clone())
        .unwrap_or_else(|| inst.config.env.iter().map(|(k, v)| (k.clone(), v.clone())).collect());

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
                .child(ghost_action(
                    "detail-toggle-add-env",
                    if view.adding_env { "Cancel" } else { "+ Add variable" },
                    false,
                    connected,
                    palette,
                    cx.listener(|this, _, _, cx| {
                        this.adding_env = !this.adding_env;
                        cx.notify();
                    }),
                )),
        )
        .when(draft_env.is_empty() && !view.adding_env, |d| {
            d.child(
                div()
                    .px(px(20.0))
                    .py(px(6.0))
                    .text_size(px(TEXT_SUPPORTING))
                    .text_color(rgb(palette.muted))
                    .child("No environment variables set."),
            )
        });

    for (idx, (k, v)) in draft_env.iter().enumerate() {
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
                .child(ghost_action(
                    format!("detail-rm-env-{idx}"),
                    "×",
                    false,
                    connected,
                    palette,
                    cx.listener(move |this, _, _, cx| {
                        if let Some(d) = this.state.draft.as_mut()
                            && idx < d.env.len()
                        {
                            d.env.remove(idx);
                            this.state.save_draft(this.backend.as_ref());
                            this.sync_detail_inputs(cx);
                        }
                        cx.notify();
                    }),
                )),
        );
    }

    if view.adding_env {
        pane = pane.child(
            div()
                .w_full()
                .px(px(20.0))
                .py(px(8.0))
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(div().w(px(150.0)).child(view.new_env_key_input.clone()))
                .child(div().flex_1().child(view.new_env_val_input.clone()))
                .child(subtle_button(
                    "detail-add-env",
                    "Add",
                    false,
                    false,
                    connected,
                    palette,
                    cx.listener(|this, _, _, cx| {
                        let k = this.new_env_key_input.update(cx, |i, cx| i.take_text(cx));
                        let v = this.new_env_val_input.update(cx, |i, cx| i.take_text(cx));
                        let key = k.trim();
                        if !key.is_empty() && this.state.draft.is_some() {
                            this.pull_detail_inputs(cx);
                            if let Some(d) = this.state.draft.as_mut() {
                                d.env.retain(|(ek, _)| ek != key);
                                d.env.push((key.to_string(), v));
                            }
                            this.state.save_draft(this.backend.as_ref());
                            this.sync_detail_inputs(cx);
                            this.adding_env = false;
                        }
                        cx.notify();
                    }),
                )),
        );
    }

    // 7. Models section (dense flat rows matching T3 Code Image 2!)
    pane = pane.child(render_models_section(view, state, inst, palette, cx));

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
                added: true,
                starred: starred.iter().any(|s| s == &a.id),
                hidden: hidden.iter().any(|h| h == &a.id),
            });
        }
    }

    let hidden_count = rows.iter().filter(|r| r.hidden).count();
    let total = rows.len();
    let id_refresh = id.clone();
    let id_add = id.clone();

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
                                    format!("{total} models · {hidden_count} hidden")
                                } else {
                                    format!("{total} models")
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
                        format!("models-refresh-{id}"),
                        "Refresh",
                        false,
                        connected && inst.config.enabled,
                        palette,
                        cx.listener(move |this, _, _, cx| {
                            this.state.refresh_models_for(&id_refresh, this.backend.as_ref());
                            cx.notify();
                        }),
                    ))
                    .child(ghost_action(
                        "models-toggle-add",
                        if view.adding_model { "Cancel" } else { "+ Add model" },
                        false,
                        connected,
                        palette,
                        cx.listener(|this, _, _, cx| {
                            this.adding_model = !this.adding_model;
                            cx.notify();
                        }),
                    )),
            ),
    );

    if view.adding_model {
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
                    palette,
                    cx.listener(move |this, _, _, cx| {
                        let mid = this.new_model_id_input.update(cx, |i, cx| i.take_text(cx));
                        let name = this.new_model_name_input.update(cx, |i, cx| i.take_text(cx));
                        if this
                            .state
                            .add_custom_model(&id_add, &mid, &name, "", this.backend.as_ref())
                        {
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
                .child("No Models listed yet. Sign in, switch free hosted Models on, or add a model."),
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
                        .child(
                            div()
                                .id(format!("model-star-{idx}"))
                                .role(Role::Button)
                                .aria_label(if row.starred { "Unstar model" } else { "Star model" })
                                .flex_none()
                                .px(px(2.0))
                                .text_size(px(13.0))
                                .text_color(rgb(if row.starred { palette.accent } else { palette.muted }))
                                .when(connected, |d| d.cursor_pointer().hover(|s| s.opacity(0.8)))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if connected {
                                        this.state
                                            .toggle_model_starred(&inst_star, &mid_star, this.backend.as_ref());
                                        cx.notify();
                                    }
                                }))
                                .child(if row.starred { "★" } else { "☆" }),
                        )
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
                        .child(ghost_action(
                            format!("model-up-{idx}"),
                            "↑",
                            false,
                            connected && idx > 0,
                            palette,
                            cx.listener(move |this, _, _, cx| {
                                this.state.move_model(&inst_up, &mid_up, -1, this.backend.as_ref());
                                cx.notify();
                            }),
                        ))
                        .child(ghost_action(
                            format!("model-down-{idx}"),
                            "↓",
                            false,
                            connected && idx + 1 < total,
                            palette,
                            cx.listener(move |this, _, _, cx| {
                                this.state.move_model(&inst_down, &mid_down, 1, this.backend.as_ref());
                                cx.notify();
                            }),
                        ))
                        .when(row.added, |d| {
                            d.child(ghost_action(
                                format!("model-rm-{idx}"),
                                "×",
                                true,
                                connected,
                                palette,
                                cx.listener(move |this, _, _, cx| {
                                    this.state.remove_custom_model(&inst_rm, &mid_rm, this.backend.as_ref());
                                    cx.notify();
                                }),
                            ))
                        })
                        .child(switch(
                            format!("model-vis-{idx}"),
                            format!("Show model {}", mid_hide),
                            !row.hidden,
                            connected,
                            palette,
                            cx.listener(move |this, _, _, cx| {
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
    cx: &mut Context<LeverSettingsView>,
) -> Div {
    // 3-step pill stepper bar matching T3 Code Image 3: "1 Kind | 2 Identity | 3 Settings"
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
                .child(ghost_action(
                    "add-wizard-close",
                    "×",
                    false,
                    true,
                    palette,
                    cx.listener(|this, _, _, cx| {
                        this.state.cancel_add_wizard();
                        cx.notify();
                    }),
                )),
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
                    "Another Claude Code instance with its own config folder and account.",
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
                list = list.child(
                    div()
                        .id(format!("add-kind-{}", kind.as_str()))
                        .role(Role::RadioButton)
                        .aria_label(title)
                        .aria_selected(active)
                        .w_full()
                        .px(px(14.0))
                        .py(px(12.0))
                        .rounded(px(RADIUS_CONTROL))
                        .bg(rgb(palette.canvas))
                        .border_1()
                        .border_color(rgb(if active { palette.accent } else { palette.line }))
                        .cursor_pointer()
                        .hover(|s| s.opacity(0.92))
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
                        .child(harness_icon(kind, crate::state::default_accent_for(kind), 24.0))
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
                        }),
                );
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
                    )),
            );
        }
        AddStep::Settings => {
            let mut env_list = div().flex().flex_col().gap(px(4.0));
            for (idx, (k, v)) in wizard.env.iter().enumerate() {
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
                        .child(ghost_action(
                            format!("wiz-rm-env-{idx}"),
                            "×",
                            false,
                            connected,
                            palette,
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
                    .when(!wizard.env.is_empty(), |d| d.child(env_list))
                    .child(
                        div()
                            .w_full()
                            .px(px(20.0))
                            .py(px(6.0))
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(div().w(px(150.0)).child(view.wiz_new_env_key_input.clone()))
                            .child(div().flex_1().child(view.wiz_new_env_val_input.clone()))
                            .child(ghost_action(
                                "wiz-add-env",
                                "+ Add",
                                false,
                                connected,
                                palette,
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
            palette,
            cx.listener(|this, _, _, cx| {
                this.state.cancel_add_wizard();
                cx.notify();
            }),
        ))
        .when(wizard.step != AddStep::Kind, |d| {
            d.child(subtle_button(
                "add-wizard-back",
                "Back",
                false,
                false,
                true,
                palette,
                cx.listener(|this, _, _, cx| {
                    if let Some(w) = this.state.add_wizard.as_mut() {
                        w.prev_step();
                    }
                    this.sync_wizard_inputs(cx);
                    cx.notify();
                }),
            ))
        })
        .child(if wizard.step == AddStep::Settings {
            subtle_button(
                "add-wizard-create",
                "Add harness",
                true,
                false,
                connected,
                palette,
                cx.listener(|this, _, _, cx| {
                    this.pull_wizard_inputs(cx);
                    if this.state.finish_add_wizard(this.backend.as_ref()) {
                        this.sync_detail_inputs(cx);
                    }
                    cx.notify();
                }),
            )
        } else {
            subtle_button(
                "add-wizard-next",
                "Continue",
                true,
                false,
                connected,
                palette,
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

    body.child(hairline(palette)).child(footer)
}

fn render_inline_color_strip(
    id_prefix: &'static str,
    current_hex: &str,
    input: gpui::Entity<crowbar_ui::TextInput>,
    enabled: bool,
    palette: UiPalette,
    cx: &mut Context<LeverSettingsView>,
    on_pick: impl Fn(&mut LeverSettingsView, &'static str, &mut Context<LeverSettingsView>) + Copy + 'static,
) -> Div {
    let mut swatches = div().flex().items_center().gap(px(8.0));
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
                .w(px(20.0))
                .h(px(20.0))
                .rounded_full()
                .bg(rgb(color_u32))
                .border_2()
                .border_color(rgb(if active { palette.text } else { palette.canvas }))
                .when(enabled, |d| d.cursor_pointer().hover(|s| s.opacity(0.85)))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if enabled {
                        on_pick(this, hex_val, cx);
                    }
                })),
        );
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
