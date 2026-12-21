// SPDX-License-Identifier: MIT
use crate::view::LeverSettingsView;
use crate::view::inputs::clear_entry;
use crate::view::widgets::{WidgetCtx, input_field, subtle_button, switch};
use crowbar_protocol::lever::{InstanceState, SecretValue};
use crowbar_ui::{FONT_MONO, TEXT_SUPPORTING, TextInput, UiPalette};
use gpui::{Context, Div, Focusable, Window, div, prelude::*, px, rgb};

#[derive(Clone, Copy)]
pub(super) enum Target {
    Wizard,
    Instance,
}

pub(super) fn variable(key: &str, palette: UiPalette) -> Div {
    div().flex_1().min_w_0().flex().flex_col().gap(px(2.)).child(
        div()
            .truncate()
            .text_ellipsis_middle()
            .font_family(FONT_MONO)
            .text_size(palette.mono.px(TEXT_SUPPORTING))
            .text_color(rgb(palette.text))
            .child(key.to_owned()),
    )
}

pub(super) fn plain(key: &str, value: &str, palette: UiPalette) -> Div {
    variable(key, palette).child(
        div()
            .flex()
            .items_center()
            .gap(px(6.))
            .text_color(rgb(palette.muted))
            .text_size(palette.interface.px(TEXT_SUPPORTING))
            .child(div().flex_none().child("Plain text"))
            .child("·")
            .child(
                crate::view::widgets::mono_value(
                    if value.is_empty() {
                        "Empty value".into()
                    } else {
                        value.to_owned()
                    },
                    palette,
                )
                .truncate()
                .min_w_0()
                .text_ellipsis_middle(),
            ),
    )
}

pub(super) fn entry(
    view: &LeverSettingsView,
    target: Target,
    palette: UiPalette,
    window: &Window,
    cx: &mut Context<LeverSettingsView>,
) -> Div {
    let (prefix, label, key, value, secret, sensitive, locked) = match target {
        Target::Wizard => (
            "wiz",
            "Mark new wizard variable sensitive",
            &view.wiz_new_env_key_input,
            &view.wiz_new_env_val_input,
            &view.wiz_new_env_secret_input,
            view.wiz_new_env_sensitive,
            false,
        ),
        Target::Instance => (
            "detail",
            "Mark environment variable sensitive",
            &view.new_env_key_input,
            &view.new_env_val_input,
            &view.new_env_secret_input,
            view.new_env_sensitive,
            view.state
                .selected_instance()
                .is_some_and(|i| i.keyring_locked || i.state == InstanceState::Locked),
        ),
    };
    let add_id = format!("{prefix}-add-env");
    let add = view.focus_for(&add_id, cx);
    let toggle_id = format!("{prefix}-add-env-sensitive");
    let toggle = view.focus_for(&toggle_id, cx);
    let hint = if locked {
        "Keyring locked · Plain text only"
    } else if sensitive {
        "Only the name goes in lever.json"
    } else {
        "Plain text in lever.json"
    };
    div()
        .w_full()
        .when(matches!(target, Target::Instance), |d| d.px(px(16.)))
        .pt(px(16.))
        .pb(px(8.))
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .text_size(palette.interface.px(crowbar_ui::TEXT_BODY))
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(rgb(palette.text))
                                .child("New variable"),
                        )
                        .child(
                            div()
                                .text_size(palette.interface.px(TEXT_SUPPORTING))
                                .text_color(rgb(palette.muted))
                                .child(hint),
                        ),
                )
                .child(
                    div()
                        .text_size(palette.interface.px(TEXT_SUPPORTING))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(rgb(palette.text))
                        .child("Store in keyring"),
                )
                .child(switch(
                    toggle_id,
                    label,
                    sensitive,
                    view.state.connected && !locked,
                    WidgetCtx::new(&toggle, toggle.is_focused(window), palette),
                    view.action_cb(cx, move |this, _, cx| {
                        match target {
                            Target::Wizard => {
                                if let Some(wizard) = this.state.add_wizard.as_mut() {
                                    wizard.error = None;
                                }
                                this.wiz_new_env_sensitive = !this.wiz_new_env_sensitive;
                                clear_entry(&this.wiz_new_env_val_input, cx);
                                clear_entry(&this.wiz_new_env_secret_input, cx);
                            }
                            Target::Instance => {
                                this.new_env_sensitive = !this.new_env_sensitive;
                                clear_entry(&this.new_env_val_input, cx);
                                clear_entry(&this.new_env_secret_input, cx);
                            }
                        }
                        cx.notify();
                    }),
                )),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(
                    input_field(key.clone())
                        .w(gpui::relative(0.36))
                        .max_w(palette.grow(200.))
                        .min_w(palette.grow(124.)),
                )
                .child(
                    input_field(if sensitive { secret.clone() } else { value.clone() })
                        .flex_1()
                        .min_w_0(),
                )
                .child(subtle_button(
                    add_id,
                    "Add variable",
                    false,
                    false,
                    view.state.connected
                        && !key.read(cx).text().trim().is_empty()
                        && (!sensitive || !secret.read(cx).is_empty()),
                    WidgetCtx::new(&add, add.is_focused(window), palette),
                    view.action_cb(cx, move |this, w, cx| {
                        match target {
                            Target::Wizard => stage(this, w, cx),
                            Target::Instance => save(this, w, cx),
                        }
                        cx.notify();
                    }),
                )),
        )
}

fn save(view: &mut LeverSettingsView, window: &mut Window, cx: &mut Context<LeverSettingsView>) {
    let key = view.new_env_key_input.read(cx).text().to_string();
    if key.trim().is_empty() {
        view.state.refusal_error = Some("Enter a variable name.".into());
        window.focus(&view.new_env_key_input.focus_handle(cx), cx);
        return;
    }
    let saved = if view.new_env_sensitive {
        let v = SecretValue::new(view.new_env_secret_input.read(cx).text().to_string());
        view.state.set_sensitive_env(&key, v, view.backend.as_ref())
    } else {
        let v = view.new_env_val_input.read(cx).text().to_string();
        view.state.add_env_var(&key, v, view.backend.as_ref())
    };
    if saved {
        view.finish_editor(window, cx);
    }
}

fn stage(view: &mut LeverSettingsView, window: &mut Window, cx: &mut Context<LeverSettingsView>) {
    let Some(wizard) = view.state.add_wizard.as_mut() else {
        return;
    };
    let key = view.wiz_new_env_key_input.read(cx).text().trim().to_string();
    if key.is_empty() {
        wizard.error = Some("Enter a variable name.".into());
        window.focus(&view.wiz_new_env_key_input.focus_handle(cx), cx);
        return;
    }
    if view.wiz_new_env_sensitive && view.wiz_new_env_secret_input.read(cx).text().is_empty() {
        wizard.error = Some(format!("Enter a secret value for {key}."));
        window.focus(&view.wiz_new_env_secret_input.focus_handle(cx), cx);
        return;
    }
    clear_entry(&view.wiz_new_env_key_input, cx);
    wizard.error = None;
    wizard.env.retain(|(k, _)| k != &key);
    wizard.sensitive_env.retain(|(k, _)| k != &key);
    if view.wiz_new_env_sensitive {
        let value = SecretValue::new(view.wiz_new_env_secret_input.update(cx, TextInput::take_text));
        wizard.sensitive_env.push((key, value));
    } else {
        let value = view.wiz_new_env_val_input.update(cx, TextInput::take_text);
        wizard.env.push((key, value));
    }
    window.focus(&view.wiz_new_env_key_input.focus_handle(cx), cx);
}
