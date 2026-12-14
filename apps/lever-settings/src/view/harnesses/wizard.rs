// SPDX-License-Identifier: MIT
use super::detail::flat_input_row;
use super::{ColorStripSpec, render_inline_color_strip};
use crate::state::{AddHarnessWizard, AddStep};
use crate::view::LeverSettingsView;
use crate::view::icons::Icon;
use crate::view::widgets::{
    WidgetCtx, attach_activation_custom_border, ghost_action, ghost_icon_action, harness_icon, subtle_button, switch,
};
use crowbar_protocol::lever::{HarnessKind, SecretValue};
use crowbar_ui::{
    FONT_MONO, RADIUS_CONTROL, TEXT_BODY, TEXT_LABEL, TEXT_SUPPORTING, TEXT_TECHNICAL, TextInput, UiPalette,
};
use gpui::{Context, Div, FontWeight, Role, Window, div, prelude::*, px, rgb};

pub(super) fn render_add_wizard(
    view: &LeverSettingsView,
    wizard: &AddHarnessWizard,
    connected: bool,
    palette: UiPalette,
    window: &mut Window,
    cx: &mut Context<LeverSettingsView>,
) -> Div {
    let (page, instruction) = match wizard.step {
        AddStep::Kind => (
            "kind",
            "Choose a harness. Each instance has its own settings.".to_string(),
        ),
        AddStep::Identity => (
            "identity",
            format!(
                "Give this {} instance a name you’ll recognise in the Model picker.",
                wizard.kind.label()
            ),
        ),
        AddStep::Settings => ("settings", format!("Check how Lever starts {}.", wizard.name)),
    };
    let steps = [
        (AddStep::Kind, "1", "Harness"),
        (AddStep::Identity, "2", "Name and colour"),
        (AddStep::Settings, "3", "Runtime"),
    ];
    let mut stepper = div()
        .w_full()
        .flex_none()
        .p(px(4.))
        .rounded(px(RADIUS_CONTROL))
        .bg(rgb(palette.surface))
        .flex()
        .items_center()
        .gap(px(4.0));
    for (step, num, label) in steps {
        let active = wizard.step == step;
        stepper = stepper.child(
            div()
                .flex_1()
                .h(px(32.0))
                .px(px(10.0))
                .rounded(px(7.0))
                .when(active, |d| d.bg(gpui::rgba(palette.selection_bg())))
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
                        .when(active, |d| d.bg(rgb(palette.accent)))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(10.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(if active { palette.on_accent } else { palette.muted }))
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

    let mut panel = div()
        .flex_1()
        .min_h_0()
        .w_full()
        .max_w(px(800.))
        .flex()
        .flex_col()
        .gap(px(12.0))
        .child(
            div()
                .flex()
                .items_start()
                .flex_none()
                .justify_between()
                .gap(px(12.0))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(4.0))
                        .child(
                            div()
                                .text_size(px(20.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(palette.text))
                                .child("Add harness"),
                        )
                        .child(
                            div()
                                .text_size(px(TEXT_SUPPORTING))
                                .text_color(rgb(palette.muted))
                                .child(instruction),
                        ),
                )
                .child({
                    let close_focus = view.focus_for("add-wizard-close", cx);
                    let close_focused = close_focus.is_focused(window);
                    ghost_icon_action(
                        "add-wizard-close",
                        Icon::Close.draw(16., palette.muted),
                        "Close Add harness",
                        false,
                        true,
                        WidgetCtx::new(&close_focus, close_focused, palette),
                        view.action_cb(cx, |this, window, cx| {
                            this.cancel_wizard(window, cx);
                        }),
                    )
                }),
        )
        .child(stepper);

    let mut body = div().w_full().flex().flex_col();
    match wizard.step {
        AddStep::Kind => {
            let mut list = div().flex().flex_col().gap(px(8.0));
            for kind in HarnessKind::ALL {
                let title = kind.label();
                let desc = match kind {
                    HarnessKind::OpenCode => "Use a separate config folder and sign-in for OpenCode.",
                    HarnessKind::Codex => "Keep Codex settings, sign-in and sessions separate.",
                    HarnessKind::ClaudeCode => "Use a separate config folder and sign-in for Claude Code.",
                    HarnessKind::Antigravity => "Use a separate settings folder. Sign in from a terminal.",
                    HarnessKind::Acp => "Connect a command that speaks the Agent Client Protocol.",
                };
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
                    .py(px(10.0))
                    .rounded(px(RADIUS_CONTROL))
                    .bg(rgb(palette.surface))
                    .when(active, |d| d.bg(gpui::rgba(palette.selection_bg())))
                    .border_1()
                    .border_color(if kind_focused {
                        rgb(palette.focus)
                    } else {
                        gpui::transparent_black().into()
                    })
                    .cursor_pointer()
                    .when(!active, |d| d.hover(move |s| s.bg(rgb(palette.surface_elevated))))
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
                                .child(Icon::Check.draw(13., palette.on_accent)),
                        )
                    });
                list = list.child(attach_activation_custom_border(
                    card,
                    &kind_focus,
                    kind_focused,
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
                        "Use a name that distinguishes this account.",
                        view.wiz_name_input.clone(),
                        palette,
                    ))
                    .child(flat_input_row(
                        "ID",
                        "Permanent identifier in lever.json.",
                        view.wiz_id_input.clone(),
                        palette,
                    ))
                    .child(render_inline_color_strip(
                        view,
                        ColorStripSpec {
                            id_prefix: "wiz-accent",
                            current_hex: &wizard.accent,
                            input: view.wiz_accent_input.clone(),
                            enabled: connected,
                        },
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
                        .px(px(16.0))
                        .py(px(4.0))
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .font_family(FONT_MONO)
                                .text_size(px(TEXT_TECHNICAL))
                                .text_color(rgb(palette.text))
                                .min_w_0()
                                .truncate()
                                .child(format!("{k}={v}")),
                        )
                        .child(ghost_icon_action(
                            rm_id,
                            Icon::Close.draw(16., palette.muted),
                            format!("Remove environment variable {k}"),
                            false,
                            connected,
                            WidgetCtx::new(&rm_focus, rm_focused, palette),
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
                        .px(px(16.0))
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
                                        .min_w_0()
                                        .truncate()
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
                            Icon::Close.draw(16., palette.muted),
                            format!("Remove sensitive variable {k}"),
                            false,
                            connected,
                            WidgetCtx::new(&rm_focus, rm_focused, palette),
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
                    .child(flat_input_row(
                        "Config folder",
                        crate::state::config_folder_hint(wizard.kind),
                        view.wiz_config_dir_input.clone(),
                        palette,
                    ))
                    .child(flat_input_row(
                        "Launch arguments",
                        "Use spaces between arguments.",
                        view.wiz_args_input.clone(),
                        palette,
                    ))
                    .child(
                        div()
                            .w_full()
                            .px(px(16.0))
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
                            .px(px(16.0))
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
                                    .child(
                                        crate::view::widgets::input_field(view.wiz_new_env_key_input.clone())
                                            .w(px(150.0)),
                                    )
                                    .child(
                                        crate::view::widgets::input_field(if wiz_sensitive {
                                            view.wiz_new_env_secret_input.clone()
                                        } else {
                                            view.wiz_new_env_val_input.clone()
                                        })
                                        .flex_1(),
                                    )
                                    .child(ghost_action(
                                        "wiz-add-env",
                                        "+ Add",
                                        false,
                                        connected,
                                        WidgetCtx::new(&wiz_add_env_focus, wiz_add_env_focused, palette),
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
                                                let _ = this.wiz_new_env_key_input.update(cx, TextInput::take_text);
                                                let v = SecretValue::new(
                                                    this.wiz_new_env_secret_input.update(cx, TextInput::take_text),
                                                );
                                                if let Some(w) = this.state.add_wizard.as_mut() {
                                                    w.error = None;
                                                    w.env.retain(|(ek, _)| ek != key);
                                                    w.sensitive_env.retain(|(ek, _)| ek != key);
                                                    w.sensitive_env.push((key.to_string(), v));
                                                }
                                            } else {
                                                let _ = this.wiz_new_env_key_input.update(cx, TextInput::take_text);
                                                let v = this.wiz_new_env_val_input.update(cx, TextInput::take_text);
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
                                            .child("Sensitive · Keep this value in the keyring"),
                                    )
                                    .child(switch(
                                        "wiz-add-env-sensitive",
                                        "Mark new wizard variable sensitive",
                                        wiz_sensitive,
                                        connected,
                                        WidgetCtx::new(&wiz_sens_focus, wiz_sens_focused, palette),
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

    panel = panel.child(
        crate::view::widgets::scrollable(format!("harness-setup-{page}"), window, cx)
            .flex_1()
            .min_h_0()
            .w_full()
            .child(body),
    );
    if let Some(err) = wizard.error.as_deref() {
        panel = panel.child(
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
        .flex_none()
        .pt(px(4.0))
        .flex()
        .items_center()
        .justify_end()
        .gap(px(8.0))
        .child(ghost_action(
            "add-wizard-cancel",
            "Cancel",
            false,
            true,
            WidgetCtx::new(&wiz_cancel_focus, wiz_cancel_focused, palette),
            view.action_cb(cx, |this, window, cx| {
                this.cancel_wizard(window, cx);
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
                WidgetCtx::new(&back_focus, back_focused, palette),
                view.action_cb(cx, |this, window, cx| {
                    if let Some(w) = this.state.add_wizard.as_mut() {
                        w.prev_step();
                    }
                    this.sync_wizard_inputs(cx);
                    this.focus_wizard(window, cx);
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
                WidgetCtx::new(&create_focus, create_focused, palette),
                view.action_cb(cx, |this, window, cx| {
                    this.pull_wizard_inputs(cx);
                    if this.state.finish_add_wizard(this.backend.as_ref()) {
                        this.wiz_new_env_sensitive = false;
                        this.clear_secret_inputs(cx);
                        this.detail = super::Detail::Setup;
                        this.sync_detail_inputs(cx);
                        this.spawn_preload_selected_models(cx);
                        this.focus_harness(window, cx);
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
                WidgetCtx::new(&next_focus, next_focused, palette),
                view.action_cb(cx, |this, window, cx| {
                    this.pull_wizard_inputs(cx);
                    if let Some(w) = this.state.add_wizard.as_mut() {
                        let _ = w.next_step();
                    }
                    this.sync_wizard_inputs(cx);
                    this.focus_wizard(window, cx);
                    cx.notify();
                }),
            )
        });

    panel.child(footer)
}
