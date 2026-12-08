// SPDX-License-Identifier: MIT
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AddStep {
    Kind,
    Identity,
    Settings,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct AddHarnessWizard {
    pub(crate) step: AddStep,
    pub(crate) kind: HarnessKind,
    pub(crate) name: String,
    pub(crate) id: String,
    pub(crate) id_edited: bool,
    pub(crate) accent: String,
    pub(crate) program: String,
    pub(crate) config_dir: String,
    pub(crate) args: Vec<String>,
    pub(crate) env: Vec<(String, String)>,
    pub(crate) sensitive_env: Vec<(String, SecretValue)>,
    pub(crate) error: Option<String>,
}

impl AddHarnessWizard {
    pub(crate) fn new() -> Self {
        let mut wizard = Self {
            step: AddStep::Kind,
            kind: HarnessKind::OpenCode,
            name: String::new(),
            id: String::new(),
            id_edited: false,
            accent: default_accent_for(HarnessKind::OpenCode).into(),
            program: String::new(),
            config_dir: String::new(),
            args: Vec::new(),
            env: Vec::new(),
            sensitive_env: Vec::new(),
            error: None,
        };
        wizard.apply_kind_defaults(HarnessKind::OpenCode);
        wizard
    }

    pub(crate) fn select_kind(&mut self, kind: HarnessKind) {
        self.kind = kind;
        self.accent = default_accent_for(kind).into();
        self.apply_kind_defaults(kind);
        self.error = None;
    }

    fn apply_kind_defaults(&mut self, kind: HarnessKind) {
        match kind {
            HarnessKind::OpenCode => {
                self.program = "/usr/local/bin/opencode".into();
                self.args = vec!["acp".into()];
            }
            HarnessKind::ClaudeCode => {
                self.program = "~/.local/bin/claude".into();
                self.args = Vec::new();
            }
            HarnessKind::Acp => {
                self.program = String::new();
                self.args = Vec::new();
            }
        }
        self.refresh_default_config_dir();
    }

    fn refresh_default_config_dir(&mut self) {
        let slug = self.id.trim();
        self.config_dir = match self.kind {
            HarnessKind::OpenCode | HarnessKind::ClaudeCode if !slug.is_empty() => {
                format!("~/.config/crowbaros/harnesses/{slug}")
            }
            _ => String::new(),
        };
    }

    pub(crate) fn set_name(&mut self, name: String) {
        self.name = name;
        if !self.id_edited {
            self.id = slugify_id(&self.name);
            self.refresh_default_config_dir();
        }
        self.error = None;
    }

    pub(crate) fn set_id(&mut self, id: String) {
        self.id = id;
        self.id_edited = true;
        self.refresh_default_config_dir();
        self.error = None;
    }

    pub(crate) fn set_accent(&mut self, accent: String) {
        self.accent = accent;
        self.error = None;
    }

    pub(crate) fn next_step(&mut self) -> Result<(), String> {
        self.error = None;
        match self.step {
            AddStep::Kind => {
                self.step = AddStep::Identity;
                Ok(())
            }
            AddStep::Identity => {
                let name = self.name.trim();
                let id = self.id.trim();
                if name.is_empty() || name.len() > 80 {
                    let msg = "Enter a name between 1 and 80 characters.".to_string();
                    self.error = Some(msg.clone());
                    return Err(msg);
                }
                if !is_valid_id(id) {
                    let msg =
                        "ID must be 1-64 letters, digits, '-' or '_', starting with a letter or digit.".to_string();
                    self.error = Some(msg.clone());
                    return Err(msg);
                }
                if !is_valid_hex_color(self.accent.trim()) {
                    let msg = "Accent colour must be #RRGGBB.".to_string();
                    self.error = Some(msg.clone());
                    return Err(msg);
                }
                if self.config_dir.trim().is_empty() {
                    self.refresh_default_config_dir();
                }
                self.step = AddStep::Settings;
                Ok(())
            }
            AddStep::Settings => Ok(()),
        }
    }

    pub(crate) fn prev_step(&mut self) {
        self.error = None;
        self.step = match self.step {
            AddStep::Kind => AddStep::Kind,
            AddStep::Identity => AddStep::Kind,
            AddStep::Settings => AddStep::Identity,
        };
    }

    pub(crate) fn build_config(&self) -> Result<(HarnessInstanceConfig, BTreeMap<String, SecretValue>), String> {
        let program = self.program.trim();
        if program.is_empty() {
            return Err("Enter the program path.".into());
        }
        let mut env_map = BTreeMap::new();
        for (k, v) in &self.env {
            let key = k.trim();
            if key.is_empty() {
                continue;
            }
            if key.contains('=') || key.contains('\0') || key.chars().any(char::is_control) {
                return Err(format!("Invalid environment variable name '{key}'."));
            }
            env_map.insert(key.to_string(), v.clone());
        }
        let mut sensitive_names = Vec::new();
        let mut secrets = BTreeMap::new();
        for (k, v) in &self.sensitive_env {
            let key = k.trim();
            if key.is_empty() {
                continue;
            }
            if key.contains('=') || key.contains('\0') || key.chars().any(char::is_control) {
                return Err(format!("Invalid sensitive environment variable name '{key}'."));
            }
            if v.as_str().is_empty() || v.as_str().contains('\0') {
                return Err(format!("Enter a valid value for sensitive variable '{key}'."));
            }
            env_map.remove(key);
            if !sensitive_names.iter().any(|existing| existing == key) {
                sensitive_names.push(key.to_string());
            }
            secrets.insert(key.to_string(), v.clone());
        }
        let config_dir = {
            let d = self.config_dir.trim();
            if d.is_empty() { None } else { Some(d.to_string()) }
        };
        Ok((
            HarnessInstanceConfig {
                id: self.id.trim().to_string(),
                kind: self.kind,
                name: self.name.trim().to_string(),
                accent: self.accent.trim().to_string(),
                enabled: true,
                program: program.to_string(),
                config_dir,
                args: self.args.clone(),
                env: env_map,
                sensitive_env: sensitive_names,
                free_hosted_models: false,
                models: InstanceModelsConfig::default(),
                watch_paths: Vec::new(),
            },
            secrets,
        ))
    }
}

impl Default for AddHarnessWizard {
    fn default() -> Self {
        Self::new()
    }
}

impl LeverSettingsState {
    pub(crate) fn start_add_wizard(&mut self) {
        if !self.connected {
            return;
        }
        self.confirm = None;
        self.refusal_error = None;
        self.add_wizard = Some(AddHarnessWizard::new());
    }

    /// Starts the Add harness wizard, or prompts to discard unsaved edits on
    /// the selected harness first.
    pub(crate) fn request_start_add_wizard(&mut self) -> bool {
        if !self.connected {
            return false;
        }
        if self.draft_is_dirty() {
            self.confirm = Some(PendingConfirm::DiscardUnsavedAdd);
            return false;
        }
        self.start_add_wizard();
        true
    }

    pub(crate) fn cancel_add_wizard(&mut self) {
        self.add_wizard = None;
    }

    pub(crate) fn finish_add_wizard(&mut self, backend: &dyn LeverBackend) -> bool {
        if !self.require_connected() {
            return false;
        }
        let Some(wizard) = self.add_wizard.clone() else {
            return false;
        };
        let (cfg, secrets) = match wizard.build_config() {
            Ok(pair) => pair,
            Err(msg) => {
                if let Some(w) = self.add_wizard.as_mut() {
                    w.error = Some(msg);
                }
                return false;
            }
        };
        self.refusal_error = None;
        match backend.add_instance(cfg, secrets) {
            Ok(created) => {
                let id = created.config.id.clone();
                let name = created.config.name.clone();
                self.upsert_status(created, true);
                self.selected_id = Some(id);
                self.reset_draft_from_selected();
                self.add_wizard = None;
                self.notice = Some(format!("Added harness '{name}'."));
                true
            }
            Err(err) => {
                if let Some(w) = self.add_wizard.as_mut() {
                    w.error = Some(err.message().to_string());
                }
                self.handle_backend_error(err);
                false
            }
        }
    }
}
