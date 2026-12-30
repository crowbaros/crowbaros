// SPDX-License-Identifier: MIT
use super::*;
use crate::state::{format_shell_args, parse_shell_args};

pub(super) fn make_input(
    label: &'static str,
    placeholder: &str,
    max_len: usize,
    mono: bool,
    palette: UiPalette,
    cx: &mut Context<LeverSettingsView>,
) -> Entity<TextInput> {
    cx.new(|cx| {
        let input = TextInput::new(placeholder, max_len, cx).with_aria_label(label);
        styled_input(input, mono, palette)
    })
}

pub(super) fn make_masked_input(
    placeholder: &str,
    max_len: usize,
    palette: UiPalette,
    cx: &mut Context<LeverSettingsView>,
) -> Entity<TextInput> {
    cx.new(|cx| {
        styled_input(
            TextInput::new_masked(placeholder, max_len, cx).with_aria_label(placeholder.to_owned()),
            true,
            palette,
        )
    })
}

fn field_palette(mut palette: UiPalette) -> UiPalette {
    use crowbar_ui::crowbar_theme::contrast_ratio;

    if !palette.is_dark
        && contrast_ratio(palette.surface_elevated, palette.muted) >= 4.5
        && contrast_ratio(palette.surface_elevated, palette.text) >= 4.5
    {
        palette.canvas = palette.surface_elevated;
    }
    for opacity in [0.76, 0.84, 0.92] {
        let ink = u32::from(rgb(palette.canvas).blend(rgb(palette.muted).opacity(opacity))) >> 8;
        if contrast_ratio(palette.canvas, ink) >= 4.5 {
            palette.muted = ink;
            break;
        }
    }
    palette
}

pub(super) fn styled_input(mut input: TextInput, mono: bool, palette: UiPalette) -> TextInput {
    input.set_monospace(mono);
    input.set_palette(field_palette(palette));
    input
        .with_style(crowbar_ui::TextInputStyle::Bare)
        .with_text_size(if mono {
            crowbar_ui::TEXT_SUPPORTING
        } else {
            crowbar_ui::TEXT_BODY
        })
        .with_line_height(20.)
        .with_submit_cancel_keys(false)
        .with_inner_padding(9.)
}

fn format_args(args: &[String]) -> String {
    format_shell_args(args)
}

fn parse_args(raw: &str) -> Vec<String> {
    parse_shell_args(raw)
}

#[derive(PartialEq, Eq)]
pub(super) enum Editor {
    Accent,
    Model,
    Variable,
    Replace(String),
}

pub(super) struct Editing {
    instance: crowbar_protocol::lever::HarnessInstanceConfig,
    editor: Editor,
    trigger: FocusHandle,
}

pub(super) fn clear_entry(input: &Entity<TextInput>, cx: &mut Context<LeverSettingsView>) {
    if !input.read(cx).text().is_empty() {
        drop(crowbar_protocol::lever::SecretValue::new(
            input.update(cx, TextInput::take_text),
        ));
    }
}

impl LeverSettingsView {
    pub(super) fn editor(&self) -> Option<&Editor> {
        self.editing.as_ref().map(|active| &active.editor)
    }

    pub(super) fn toggle_editor(&mut self, editor: Editor, window: &mut Window, cx: &mut Context<Self>) {
        if self.editor() == Some(&editor) {
            self.finish_editor(window, cx);
            return;
        }
        self.discard_editor(cx);
        let Some(instance) = self.state.selected_instance() else {
            return;
        };
        let input = match &editor {
            Editor::Accent => &self.accent_input,
            Editor::Variable => &self.new_env_key_input,
            Editor::Model => &self.new_model_id_input,
            Editor::Replace(_) => &self.edit_secret_input,
        };
        self.editing = Some(Editing {
            instance: instance.config.clone(),
            editor,
            trigger: window.focused(cx).unwrap_or_else(|| self.root_focus.clone()),
        });
        window.focus(&input.focus_handle(cx), cx);
    }

    pub(crate) fn focus_for(&self, key: impl AsRef<str>, cx: &mut Context<Self>) -> FocusHandle {
        self.focus_pool.borrow_mut().handle(key.as_ref().to_string(), cx)
    }

    pub(super) fn focus_provider(&self, window: &mut Window, cx: &mut Context<Self>) {
        if self.providers.draft.is_some() {
            window.focus(&self.provider_name_input.focus_handle(cx), cx);
        } else {
            window.focus(&self.focus_for("providers-add-openai-images", cx), cx);
        }
    }

    pub(super) fn focus_detail(&self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus_for(self.detail.tab_key(), cx), cx);
    }

    pub(super) fn reconcile_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.state.connected {
            self.clear_wizard_entry(cx);
        }
        let Some(active) = self.editing.as_ref() else { return };
        let valid = self.state.connected
            && self.state.selected_instance().is_some_and(|inst| {
                crate::state::same_launch(&active.instance, &inst.config)
                    && match &active.editor {
                        Editor::Model => !self.state.chooses_own_model(&inst.config.id),
                        Editor::Replace(key) => {
                            inst.config.sensitive_env.contains(key)
                                && crate::state::sensitive_var_state(inst, key)
                                    != crate::state::SensitiveVarState::Locked
                        }
                        Editor::Variable if self.new_env_sensitive => {
                            !inst.keyring_locked && inst.state != crowbar_protocol::lever::InstanceState::Locked
                        }
                        _ => true,
                    }
            });
        if !valid {
            let editing_field = [
                &self.edit_secret_input,
                &self.new_env_key_input,
                &self.new_env_val_input,
                &self.new_env_secret_input,
                &self.new_model_id_input,
                &self.new_model_name_input,
                &self.accent_input,
            ]
            .iter()
            .any(|input| input.focus_handle(cx).is_focused(window));
            if editing_field && self.state.selected_instance().is_some() {
                self.focus_detail(window, cx);
            }
            self.discard_editor(cx);
        }
    }

    pub(super) fn finish_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(active) = self.editing.as_ref() {
            window.focus(&active.trigger, cx);
        }
        self.discard_editor(cx);
    }

    pub(super) fn discard_editor(&mut self, cx: &mut Context<Self>) {
        let Some(active) = self.editing.take() else { return };
        match active.editor {
            Editor::Accent => {}
            Editor::Model => {
                clear_entry(&self.new_model_id_input, cx);
                clear_entry(&self.new_model_name_input, cx);
            }
            Editor::Variable => {
                clear_entry(&self.new_env_key_input, cx);
                clear_entry(&self.new_env_val_input, cx);
                clear_entry(&self.new_env_secret_input, cx);
                self.new_env_sensitive = false;
            }
            Editor::Replace(_) => clear_entry(&self.edit_secret_input, cx),
        }
    }

    pub(super) fn clear_wizard_entry(&mut self, cx: &mut Context<Self>) {
        self.wiz_new_env_sensitive = false;
        clear_entry(&self.wiz_new_env_key_input, cx);
        clear_entry(&self.wiz_new_env_val_input, cx);
        clear_entry(&self.wiz_new_env_secret_input, cx);
    }

    fn all_inputs(&self) -> [&Entity<TextInput>; 29] {
        [
            &self.name_input,
            &self.accent_input,
            &self.program_input,
            &self.config_dir_input,
            &self.args_input,
            &self.new_env_key_input,
            &self.new_env_val_input,
            &self.new_env_secret_input,
            &self.edit_secret_input,
            &self.project_folder_input,
            &self.home_address,
            &self.image_folder_input,
            &self.action_name_input,
            &self.action_command_input,
            &self.new_model_id_input,
            &self.new_model_name_input,
            &self.wiz_name_input,
            &self.wiz_id_input,
            &self.wiz_accent_input,
            &self.wiz_program_input,
            &self.wiz_config_dir_input,
            &self.wiz_args_input,
            &self.wiz_new_env_key_input,
            &self.wiz_new_env_val_input,
            &self.wiz_new_env_secret_input,
            &self.provider_name_input,
            &self.provider_base_url_input,
            &self.provider_model_id_input,
            &self.provider_secret_input,
        ]
    }

    pub(crate) fn sync_input_palettes(&self, cx: &mut Context<Self>) {
        let p = field_palette(self.palette);
        for input in self.all_inputs() {
            input.update(cx, |i, cx| {
                i.set_palette(p);
                cx.notify();
            });
        }
    }

    pub(super) fn sync_input_disabled(&self, cx: &mut Context<Self>) {
        let disabled = !self.state.connected;
        for input in self.all_inputs() {
            input.update(cx, |i, cx| {
                i.set_disabled(disabled);
                cx.notify();
            });
        }
        self.sync_action_disabled(cx);
        self.sync_provider_disabled(cx);
    }

    pub(super) fn sync_action_disabled(&self, cx: &mut Context<Self>) {
        let disabled = !self.state.connected || self.projects.actions.saving;
        for input in [&self.action_name_input, &self.action_command_input] {
            input.update(cx, |i, cx| {
                i.set_disabled(disabled);
                cx.notify();
            });
        }
    }

    pub(super) fn sync_provider_disabled(&self, cx: &mut Context<Self>) {
        let disabled = !self.state.connected
            || !self.providers.connected
            || self.providers.saving
            || self.providers.error.is_some();
        for input in [
            &self.provider_name_input,
            &self.provider_model_id_input,
            &self.provider_base_url_input,
            &self.provider_secret_input,
        ] {
            input.update(cx, |i, cx| {
                i.set_disabled(disabled);
                cx.notify();
            });
        }
    }

    pub(super) fn pull_provider_inputs(&mut self, cx: &mut Context<Self>) {
        let state = &mut self.providers;
        let Some(draft) = state.draft.as_mut() else { return };
        let base = self.provider_base_url_input.read(cx).text();
        let name = self.provider_name_input.read(cx).text();
        let model = self.provider_model_id_input.read(cx).text();
        let mut pending = !self.provider_secret_input.read(cx).is_empty();
        if draft.base_url.as_deref() == Some(base)
            && name == draft.name
            && draft.default_model.as_deref() == Some(model)
            && pending == state.secret_pending
        {
            return;
        }
        let previous = draft.effective_base_url().to_owned();
        draft.base_url = Some(base.into());
        let address_changed = draft.effective_base_url() != previous;
        if address_changed {
            state.secret_clear = false;
            let original = state
                .draft_base
                .as_ref()
                .filter(|saved| draft.effective_base_url() == saved.effective_base_url());
            draft.allow_insecure_http = original.is_some_and(|saved| saved.allow_insecure_http);
            draft.api_key_secret = original.map_or_else(
                || Some(crowbar_protocol::lever::DEFAULT_PROVIDER_SECRET_NAME.into()),
                |saved| saved.api_key_secret.clone(),
            );
        }
        draft.name = name.into();
        draft.default_model = Some(model.into());
        if address_changed && pending {
            clear_entry(&self.provider_secret_input, cx);
            pending = false;
        }
        state.secret_pending = pending;
        if pending {
            state.secret_clear = false;
        }
        self.state.notice = None;
        cx.notify();
    }

    pub(super) fn sync_provider_inputs(&self, cx: &mut Context<Self>) {
        clear_entry(&self.provider_secret_input, cx);
        if let Some(p) = self.providers.draft.as_ref() {
            for (input, value) in [
                (&self.provider_name_input, p.name.as_str()),
                (&self.provider_base_url_input, p.base_url.as_deref().unwrap_or_default()),
                (
                    &self.provider_model_id_input,
                    p.default_model.as_deref().unwrap_or_default(),
                ),
            ] {
                if input.read(cx).text() != value {
                    input.update(cx, |i, cx| i.set_text(value, cx));
                }
            }
        }
    }

    pub(crate) fn sync_detail_inputs(&self, cx: &mut Context<Self>) {
        if let Some(d) = self.state.draft.as_ref() {
            let name = d.name.clone();
            let accent = d.accent.clone();
            let config_dir = d.config_dir.clone();
            let args = format_args(&d.args);
            self.name_input.update(cx, |i, cx| {
                if i.text() != name {
                    i.set_text(name, cx);
                }
            });
            self.accent_input.update(cx, |i, cx| {
                if i.text() != accent {
                    i.set_text(accent, cx);
                }
            });
            self.sync_program_input(cx);
            self.config_dir_input.update(cx, |i, cx| {
                if i.text() != config_dir {
                    i.set_text(config_dir, cx);
                }
            });
            self.args_input.update(cx, |i, cx| {
                if i.text() != args {
                    i.set_text(args, cx);
                }
            });
        }
    }

    pub(super) fn sync_program_input(&self, cx: &mut Context<Self>) {
        if let Some(draft) = self.state.draft.as_ref() {
            self.program_input.update(cx, |input, cx| {
                if input.text() != draft.program {
                    input.set_text(draft.program.clone(), cx);
                }
            });
        }
    }

    pub(crate) fn pull_detail_inputs(&mut self, cx: &mut Context<Self>) -> bool {
        let name = self.name_input.read(cx).text().to_string();
        let accent = self.accent_input.read(cx).text().to_string();
        let program = self.program_input.read(cx).text().to_string();
        let config_dir = self.config_dir_input.read(cx).text().to_string();
        let args = parse_args(self.args_input.read(cx).text());
        let Some(d) = self.state.draft.as_mut() else {
            return false;
        };
        let changed = d.name != name
            || d.accent != accent
            || d.program != program
            || d.config_dir != config_dir
            || d.args != args;
        d.name = name;
        d.accent = accent;
        d.program = program;
        d.config_dir = config_dir;
        d.args = args;
        changed
    }

    pub(crate) fn sync_wizard_inputs(&self, cx: &mut Context<Self>) {
        if let Some(w) = self.state.add_wizard.as_ref() {
            let name = w.name.clone();
            let id = w.id.clone();
            let accent = w.accent.clone();
            let program = w.program.clone();
            let config_dir = w.config_dir.clone();
            let args = format_args(&w.args);
            self.wiz_name_input.update(cx, |i, cx| {
                if i.text() != name {
                    i.set_text(name, cx);
                }
            });
            self.wiz_id_input.update(cx, |i, cx| {
                if i.text() != id {
                    i.set_text(id, cx);
                }
            });
            self.wiz_accent_input.update(cx, |i, cx| {
                if i.text() != accent {
                    i.set_text(accent, cx);
                }
            });
            self.wiz_program_input.update(cx, |i, cx| {
                if i.text() != program {
                    i.set_text(program, cx);
                }
            });
            self.wiz_config_dir_input.update(cx, |i, cx| {
                if i.text() != config_dir {
                    i.set_text(config_dir, cx);
                }
            });
            self.wiz_args_input.update(cx, |i, cx| {
                if i.text() != args {
                    i.set_text(args, cx);
                }
            });
        }
    }

    pub(crate) fn pull_wizard_inputs(&mut self, cx: &mut Context<Self>) {
        let accent = self.wiz_accent_input.read(cx).text().to_string();
        let program = self.wiz_program_input.read(cx).text().to_string();
        let config_dir = self.wiz_config_dir_input.read(cx).text().to_string();
        let args = parse_args(self.wiz_args_input.read(cx).text());
        if let Some(w) = self.state.add_wizard.as_mut() {
            w.accent = accent;
            w.program = program;
            w.config_dir = config_dir;
            w.args = args;
        }
    }
}

#[test]
fn field_hints_remain_readable_and_quieter_than_values_in_every_builtin_theme() {
    use crowbar_ui::crowbar_theme::{builtin::builtin_themes, contrast_ratio};

    for theme in builtin_themes() {
        let base = UiPalette::from_theme(&theme);
        let field = field_palette(base);
        let hint = contrast_ratio(field.canvas, field.muted);
        let value = contrast_ratio(field.canvas, field.text);
        assert!(hint >= 4.5 && hint < value, "{} {hint} {value}", theme.id);
        if !base.is_dark {
            assert_eq!(field.canvas, base.surface_elevated, "{}", theme.id);
        }
        if theme.id.starts_with("nullkeel-") {
            assert!(hint < contrast_ratio(field.canvas, base.muted), "{}", theme.id);
        }
    }
}
