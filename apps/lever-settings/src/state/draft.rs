// SPDX-License-Identifier: MIT
use super::*;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct InstanceDraft {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) accent: String,
    pub(crate) program: String,
    pub(crate) config_dir: String,
    pub(crate) args: Vec<String>,
    pub(crate) env: Vec<(String, String)>,
}

impl InstanceDraft {
    pub(crate) fn from_config(cfg: &HarnessInstanceConfig) -> Self {
        Self {
            id: cfg.id.clone(),
            name: cfg.name.clone(),
            accent: cfg.accent.clone(),
            program: cfg.program.clone(),
            config_dir: cfg.config_dir.clone().unwrap_or_default(),
            args: cfg.args.clone(),
            env: cfg.env.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
        }
    }

    pub(crate) fn is_dirty_against(&self, cfg: &HarnessInstanceConfig) -> bool {
        let saved = Self::from_config(cfg);
        self != &saved
    }

    /// Merges ONLY the fields modified relative to `origin` onto `latest`, so
    /// unrelated external edits in `lever.json` are preserved instead of
    /// overwritten when saving a draft.
    pub(crate) fn apply_diff_to(
        &self,
        origin: &HarnessInstanceConfig,
        latest: &HarnessInstanceConfig,
    ) -> HarnessInstanceConfig {
        let orig = Self::from_config(origin);
        let mut next = latest.clone();
        if self.name != orig.name {
            next.name = self.name.trim().to_string();
        }
        if self.accent != orig.accent {
            next.accent = self.accent.trim().to_string();
        }
        if self.program != orig.program {
            next.program = self.program.trim().to_string();
        }
        if self.config_dir != orig.config_dir {
            let trimmed = self.config_dir.trim();
            next.config_dir = if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_string())
            };
        }
        if self.args != orig.args {
            next.args.clone_from(&self.args);
        }
        if self.env != orig.env {
            next.env = self
                .env
                .iter()
                .filter(|(k, _)| !k.trim().is_empty())
                .map(|(k, v)| (k.trim().to_string(), v.clone()))
                .collect();
        }
        next
    }
}

/// Formats launch arguments with shell-style quoting so arguments containing
/// spaces, quotes, or backslashes survive editing round-trips losslessly.
pub(crate) fn format_shell_args(args: &[String]) -> String {
    args.iter()
        .map(|arg| {
            if arg.is_empty() {
                "\"\"".to_string()
            } else if arg.chars().any(|c| c.is_whitespace() || matches!(c, '"' | '\'' | '\\')) {
                let mut out = String::with_capacity(arg.len() + 2);
                out.push('"');
                for c in arg.chars() {
                    if matches!(c, '"' | '\\') {
                        out.push('\\');
                    }
                    out.push(c);
                }
                out.push('"');
                out
            } else {
                arg.clone()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Parses shell-style quoted launch arguments (supporting double quotes, single
/// quotes, and backslash escapes).
pub(crate) fn parse_shell_args(raw: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_token = false;
    let mut in_single = false;
    let mut in_double = false;
    let mut chars = raw.chars().peekable();

    while let Some(c) = chars.next() {
        if in_single {
            if c == '\'' {
                in_single = false;
            } else {
                cur.push(c);
            }
        } else if in_double {
            match c {
                '"' => in_double = false,
                '\\' => {
                    if let Some(escaped) = chars.next_if(|&next| matches!(next, '"' | '\\')) {
                        cur.push(escaped);
                    } else {
                        cur.push('\\');
                    }
                }
                _ => cur.push(c),
            }
        } else {
            match c {
                '\'' => {
                    in_single = true;
                    in_token = true;
                }
                '"' => {
                    in_double = true;
                    in_token = true;
                }
                '\\' => {
                    in_token = true;
                    if let Some(next) = chars.next() {
                        cur.push(next);
                    }
                }
                c if c.is_whitespace() => {
                    if in_token {
                        out.push(std::mem::take(&mut cur));
                        in_token = false;
                    }
                }
                _ => {
                    in_token = true;
                    cur.push(c);
                }
            }
        }
    }
    if in_token {
        out.push(cur);
    }
    out
}

impl LeverSettingsState {
    pub(crate) fn set_compaction(&mut self, id: &str, enabled: Option<bool>, backend: &dyn LeverBackend) -> bool {
        if !self.require_connected() {
            return false;
        }
        let Some(mut config) = self.instance(id).map(|inst| inst.config.clone()) else {
            return false;
        };
        if !config.kind.native_background_compaction() && !config.kind.idle_compaction() {
            return false;
        }
        config.background_compaction = enabled;
        self.save_model_preferences(config, backend)
    }

    pub(crate) fn toggle_suggestions(&mut self, id: &str, backend: &dyn LeverBackend) -> bool {
        if !self.require_connected() {
            return false;
        }
        let Some(mut config) = self.instance(id).map(|inst| inst.config.clone()) else {
            return false;
        };
        config.prompt_suggestions = !config.prompt_suggestions;
        self.save_model_preferences(config, backend)
    }

    fn save_model_preferences(
        &mut self,
        config: crowbar_protocol::lever::HarnessInstanceConfig,
        backend: &dyn LeverBackend,
    ) -> bool {
        self.refusal_error = None;
        match backend.update_instance(config) {
            Ok(updated) => {
                self.upsert_status(updated, false);
                true
            }
            Err(err) => {
                self.handle_backend_error(err);
                false
            }
        }
    }

    pub(crate) fn discard_draft(&mut self) {
        self.reset_draft_from_selected();
        self.refusal_error = None;
    }

    pub(crate) fn save_draft(&mut self, backend: &dyn LeverBackend) -> bool {
        if !self.require_connected() {
            return false;
        }
        let (Some(draft), Some(latest)) = (self.draft.clone(), self.selected_instance().cloned()) else {
            return false;
        };
        let origin = self.draft_base.as_ref().unwrap_or(&latest.config);
        let next = draft.apply_diff_to(origin, &latest.config);
        self.refusal_error = None;
        match backend.update_instance(next) {
            Ok(updated) => {
                self.upsert_status(updated, true);
                self.settings_saved("Saved harness settings.".into());
                true
            }
            Err(err) => {
                self.handle_backend_error(err);
                false
            }
        }
    }

    /// Saves ONLY the accent colour on the selected instance without
    /// silently committing unrelated unsaved text edits.
    pub(crate) fn set_draft_accent_and_save(&mut self, hex: &str, backend: &dyn LeverBackend) -> bool {
        if !self.require_connected() {
            return false;
        }
        let Some(current) = self.selected_instance().cloned() else {
            return false;
        };
        let mut next = current.config;
        next.accent = hex.trim().to_string();
        self.refusal_error = None;
        match backend.update_instance(next) {
            Ok(updated) => {
                if let Some(d) = self.draft.as_mut() {
                    d.accent.clone_from(&updated.config.accent);
                }
                if let Some(b) = self.draft_base.as_mut() {
                    b.accent.clone_from(&updated.config.accent);
                }
                self.upsert_status(updated, false);
                self.settings_saved("Saved accent colour.".into());
                true
            }
            Err(err) => {
                self.handle_backend_error(err);
                false
            }
        }
    }

    /// Adds or replaces one environment variable on the selected instance
    /// without committing unrelated unsaved text edits.
    pub(crate) fn add_env_var(&mut self, key: &str, value: String, backend: &dyn LeverBackend) -> bool {
        if !self.require_connected() {
            return false;
        }
        let key = key.trim();
        if key.is_empty() {
            return false;
        }
        let Some(current) = self.selected_instance().cloned() else {
            return false;
        };
        let mut next = current.config;
        next.env.insert(key.to_string(), value);
        self.refusal_error = None;
        match backend.update_instance(next) {
            Ok(updated) => {
                if let Some(d) = self.draft.as_mut() {
                    d.env = updated.config.env.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
                }
                if let Some(b) = self.draft_base.as_mut() {
                    b.env = updated.config.env.clone();
                }
                self.upsert_status(updated, false);
                self.settings_saved(format!("Saved environment variable {key}."));
                true
            }
            Err(err) => {
                self.handle_backend_error(err);
                false
            }
        }
    }

    /// Removes one environment variable from the selected instance without
    /// committing unrelated unsaved text edits.
    pub(crate) fn remove_env_var(&mut self, key: &str, backend: &dyn LeverBackend) -> bool {
        if !self.require_connected() {
            return false;
        }
        let Some(current) = self.selected_instance().cloned() else {
            return false;
        };
        let mut next = current.config;
        if next.env.remove(key).is_none() {
            return false;
        }
        self.refusal_error = None;
        match backend.update_instance(next) {
            Ok(updated) => {
                if let Some(d) = self.draft.as_mut() {
                    d.env = updated.config.env.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
                }
                if let Some(b) = self.draft_base.as_mut() {
                    b.env = updated.config.env.clone();
                }
                self.upsert_status(updated, false);
                self.settings_saved(format!("Removed environment variable {key}."));
                true
            }
            Err(err) => {
                self.handle_backend_error(err);
                false
            }
        }
    }

    /// Saves or replaces a sensitive environment variable in the keyring for
    /// the selected instance without committing unrelated unsaved text edits.
    pub(crate) fn set_sensitive_env(&mut self, key: &str, value: SecretValue, backend: &dyn LeverBackend) -> bool {
        if !self.require_connected() {
            return false;
        }
        let key = key.trim();
        if key.is_empty() {
            self.refusal_error = Some("Enter a variable name.".into());
            return false;
        }
        if value.as_str().is_empty() {
            self.refusal_error = Some(format!("Enter a secret value for {key}."));
            return false;
        }
        let Some(current) = self.selected_instance().cloned() else {
            return false;
        };
        self.refusal_error = None;
        match backend.set_instance_secret(&current.config.id, key, value) {
            Ok(updated) => {
                if let Some(d) = self.draft.as_mut() {
                    d.env = updated.config.env.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
                }
                if let Some(b) = self.draft_base.as_mut() {
                    b.env = updated.config.env.clone();
                    b.sensitive_env.clone_from(&updated.config.sensitive_env);
                }
                self.upsert_status(updated, false);
                self.notice = Some(Notice::Message(format!(
                    "Saved sensitive variable {key} to the keyring."
                )));
                true
            }
            Err(err) => {
                self.handle_backend_error(err);
                false
            }
        }
    }

    /// Removes a sensitive environment variable from the selected instance and
    /// deletes its value from the keyring.
    pub(crate) fn remove_sensitive_env(&mut self, key: &str, backend: &dyn LeverBackend) -> bool {
        if !self.require_connected() {
            return false;
        }
        let Some(current) = self.selected_instance().cloned() else {
            return false;
        };
        if !current.config.sensitive_env.iter().any(|k| k == key) {
            return false;
        }
        self.refusal_error = None;
        match backend.remove_instance_secret(&current.config.id, key) {
            Ok(updated) => {
                if let Some(b) = self.draft_base.as_mut() {
                    b.sensitive_env.clone_from(&updated.config.sensitive_env);
                }
                self.upsert_status(updated, false);
                self.notice = Some(Notice::Message(format!(
                    "Removed sensitive variable {key} from the keyring."
                )));
                true
            }
            Err(err) => {
                self.handle_backend_error(err);
                false
            }
        }
    }
}
