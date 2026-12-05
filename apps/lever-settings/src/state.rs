// SPDX-License-Identifier: MIT
//! Displayless state machine for Lever Settings: all three pages (`Harnesses`,
//! `Threads`, `General`), the three-step Add harness wizard, Models
//! customization, live file reload, Lever-stopped lockout, and refusal
//! reporting.

use crate::backend::{BackendError, LeverBackend};
use crate::drawer_place::DrawerPlace;
use crowbar_ipc::protocol::{
    AddedModel, EffortInfo, HarnessInstanceConfig, HarnessInstanceStatus, HarnessKind, InstanceModelsConfig,
    InstanceState, InstancesSnapshot, LastPick, NewThreadStart, Offer, StatusInfo,
};
use std::collections::BTreeMap;

pub const ACCENT_SWATCHES: &[(&str, &str)] = &[
    ("Ice", "#49D7E8"),
    ("Terracotta", "#D97757"),
    ("Mint", "#5EC287"),
    ("Amber", "#E5B567"),
    ("Iris", "#9B8AFB"),
    ("Coral", "#E06C75"),
    ("Steel", "#6D8191"),
    ("Teal", "#56B6C2"),
];

pub const STARTING_MODES: &[(&str, &str)] = &[("ask-first", "Ask first"), ("full-access", "Full access")];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PageId {
    Harnesses,
    Threads,
    General,
}

impl PageId {
    pub const ALL: [Self; 3] = [Self::Harnesses, Self::Threads, Self::General];

    pub fn label(self) -> &'static str {
        match self {
            Self::Harnesses => "Harnesses",
            Self::Threads => "Threads",
            Self::General => "General",
        }
    }

    pub fn from_arg(raw: &str) -> Option<Self> {
        let cleaned = raw
            .trim()
            .strip_prefix("crowbar-lever-settings://")
            .unwrap_or(raw.trim())
            .trim_matches('/')
            .to_ascii_lowercase();
        match cleaned.as_str() {
            "harnesses" | "harness" => Some(Self::Harnesses),
            "threads" | "thread" => Some(Self::Threads),
            "general" => Some(Self::General),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AddStep {
    Kind,
    Identity,
    Settings,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AddHarnessWizard {
    pub step: AddStep,
    pub kind: HarnessKind,
    pub name: String,
    pub id: String,
    pub id_edited: bool,
    pub accent: String,
    pub program: String,
    pub config_dir: String,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
    pub error: Option<String>,
}

impl AddHarnessWizard {
    pub fn new() -> Self {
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
            error: None,
        };
        wizard.apply_kind_defaults(HarnessKind::OpenCode);
        wizard
    }

    pub fn select_kind(&mut self, kind: HarnessKind) {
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

    pub fn set_name(&mut self, name: String) {
        self.name = name;
        if !self.id_edited {
            self.id = slugify_id(&self.name);
            self.refresh_default_config_dir();
        }
        self.error = None;
    }

    pub fn set_id(&mut self, id: String) {
        self.id = id;
        self.id_edited = true;
        self.refresh_default_config_dir();
        self.error = None;
    }

    pub fn set_accent(&mut self, accent: String) {
        self.accent = accent;
        self.error = None;
    }

    pub fn next_step(&mut self) -> Result<(), String> {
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

    pub fn prev_step(&mut self) {
        self.error = None;
        self.step = match self.step {
            AddStep::Kind => AddStep::Kind,
            AddStep::Identity => AddStep::Kind,
            AddStep::Settings => AddStep::Identity,
        };
    }

    pub fn build_config(&self) -> Result<HarnessInstanceConfig, String> {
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
        let config_dir = {
            let d = self.config_dir.trim();
            if d.is_empty() { None } else { Some(d.to_string()) }
        };
        Ok(HarnessInstanceConfig {
            id: self.id.trim().to_string(),
            kind: self.kind,
            name: self.name.trim().to_string(),
            accent: self.accent.trim().to_string(),
            enabled: true,
            program: program.to_string(),
            config_dir,
            args: self.args.clone(),
            env: env_map,
            sensitive_env: Vec::new(),
            free_hosted_models: false,
            models: InstanceModelsConfig::default(),
            watch_paths: Vec::new(),
        })
    }
}

impl Default for AddHarnessWizard {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstanceDraft {
    pub id: String,
    pub name: String,
    pub accent: String,
    pub program: String,
    pub config_dir: String,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
}

impl InstanceDraft {
    pub fn from_config(cfg: &HarnessInstanceConfig) -> Self {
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

    pub fn is_dirty_against(&self, cfg: &HarnessInstanceConfig) -> bool {
        let saved = Self::from_config(cfg);
        self != &saved
    }

    pub fn apply_to(&self, base: &HarnessInstanceConfig) -> HarnessInstanceConfig {
        let mut next = base.clone();
        next.name = self.name.trim().to_string();
        next.accent = self.accent.trim().to_string();
        next.program = self.program.trim().to_string();
        next.config_dir = {
            let trimmed = self.config_dir.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_string())
            }
        };
        next.args = self.args.clone();
        next.env = self
            .env
            .iter()
            .filter(|(k, _)| !k.trim().is_empty())
            .map(|(k, v)| (k.trim().to_string(), v.clone()))
            .collect();
        next
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PendingConfirm {
    RemoveInstance { id: String, name: String },
    ResetInstance { id: String, name: String },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedModel {
    pub id: String,
    pub name: String,
    pub added: bool,
    pub starred: bool,
    pub hidden: bool,
}

#[derive(Clone, Debug)]
pub struct LeverSettingsState {
    pub page: PageId,
    pub connected: bool,
    pub connection_error: Option<String>,
    pub lever_version: Option<String>,
    pub settings_path: Option<String>,
    pub settings_error: Option<String>,
    pub instances: Vec<HarnessInstanceStatus>,
    pub selected_id: Option<String>,
    pub draft: Option<InstanceDraft>,
    pub new_thread: NewThreadStart,
    pub last_pick: LastPick,
    pub offers: BTreeMap<String, Offer>,
    pub efforts: BTreeMap<(String, String), Vec<EffortInfo>>,
    pub drawer_place: DrawerPlace,
    pub checking: bool,
    pub refusal_error: Option<String>,
    pub notice: Option<String>,
    pub add_wizard: Option<AddHarnessWizard>,
    pub confirm: Option<PendingConfirm>,
}

impl Default for LeverSettingsState {
    fn default() -> Self {
        Self::new(PageId::Harnesses)
    }
}

impl LeverSettingsState {
    pub fn new(initial_page: PageId) -> Self {
        Self {
            page: initial_page,
            connected: false,
            connection_error: None,
            lever_version: None,
            settings_path: None,
            settings_error: None,
            instances: Vec::new(),
            selected_id: None,
            draft: None,
            new_thread: NewThreadStart::default(),
            last_pick: LastPick::default(),
            offers: BTreeMap::new(),
            efforts: BTreeMap::new(),
            drawer_place: DrawerPlace::default(),
            checking: false,
            refusal_error: None,
            notice: None,
            add_wizard: None,
            confirm: None,
        }
    }

    pub fn load_initial(&mut self, backend: &dyn LeverBackend) {
        self.drawer_place = backend.read_drawer_place();
        match (backend.status(), backend.instances()) {
            (Ok(status), Ok(snapshot)) => {
                self.apply_connected(status, snapshot);
                self.preload_selected_models(backend);
            }
            (Err(err), _) | (_, Err(err)) => {
                self.apply_disconnected(err.to_string());
            }
        }
    }

    pub fn apply_connected(&mut self, status: StatusInfo, snapshot: InstancesSnapshot) {
        self.connected = true;
        self.connection_error = None;
        self.lever_version = Some(status.lever_version);
        self.apply_snapshot(snapshot);
    }

    pub fn apply_disconnected(&mut self, message: String) {
        self.connected = false;
        self.connection_error = Some(message);
        self.checking = false;
        self.confirm = None;
        self.add_wizard = None;
    }

    pub fn apply_snapshot(&mut self, snapshot: InstancesSnapshot) {
        let was_dirty = self
            .draft
            .as_ref()
            .zip(self.selected_instance())
            .is_some_and(|(d, inst)| d.is_dirty_against(&inst.config));

        self.settings_path = snapshot.settings_path;
        self.settings_error = snapshot.settings_error;
        self.new_thread = snapshot.new_thread;
        self.last_pick = snapshot.last_pick;
        self.instances = snapshot.instances;

        let still_present = self
            .selected_id
            .as_deref()
            .is_some_and(|id| self.instances.iter().any(|i| i.config.id == id));
        if !still_present {
            self.selected_id = self.instances.first().map(|i| i.config.id.clone());
            self.draft = self.selected_instance().map(|i| InstanceDraft::from_config(&i.config));
        } else if !was_dirty {
            self.draft = self.selected_instance().map(|i| InstanceDraft::from_config(&i.config));
        }
    }

    pub fn apply_offer(&mut self, mut offer: Offer) {
        if let Some(id) = offer.instance.clone() {
            // Lever's `Event::Models` broadcasts omit hidden Models; preserve
            // any previously known hidden Models so they remain visible and
            // unhideable in Lever Settings.
            if let Some(inst) = self.instance(&id)
                && let Some(prev) = self.offers.get(&id)
            {
                let hidden = &inst.config.models.hidden;
                for m in &prev.models {
                    if hidden.iter().any(|h| h == &m.id) && !offer.models.iter().any(|cur| cur.id == m.id) {
                        offer.models.push(m.clone());
                    }
                }
            }
            self.offers.insert(id, offer);
        }
    }

    /// Computes the live Model list for `id`, reflecting external changes in
    /// `inst.config.models` (order, starred, hidden, added/removed) immediately.
    pub fn resolved_models_for(&self, id: &str) -> Vec<ResolvedModel> {
        let Some(inst) = self.instance(id) else {
            return Vec::new();
        };
        let cfg = &inst.config.models;
        let mut rows: Vec<ResolvedModel> = Vec::new();
        if let Some(offer) = self.offers.get(id) {
            for m in &offer.models {
                if m.added && !cfg.added.iter().any(|a| a.id == m.id) {
                    continue;
                }
                rows.push(ResolvedModel {
                    id: m.id.clone(),
                    name: m.name.clone(),
                    added: cfg.added.iter().any(|a| a.id == m.id),
                    starred: cfg.starred.iter().any(|s| s == &m.id),
                    hidden: cfg.hidden.iter().any(|h| h == &m.id),
                });
            }
        }
        for a in &cfg.added {
            if !rows.iter().any(|r| r.id == a.id) {
                rows.push(ResolvedModel {
                    id: a.id.clone(),
                    name: a.name.clone(),
                    added: true,
                    starred: cfg.starred.iter().any(|s| s == &a.id),
                    hidden: cfg.hidden.iter().any(|h| h == &a.id),
                });
            }
        }
        if !cfg.order.is_empty() {
            rows.sort_by_key(|r| cfg.order.iter().position(|o| o == &r.id).unwrap_or(usize::MAX));
        }
        rows
    }

    pub fn apply_drawer_place(&mut self, place: DrawerPlace) {
        self.drawer_place = place;
    }

    pub fn selected_instance(&self) -> Option<&HarnessInstanceStatus> {
        let id = self.selected_id.as_deref()?;
        self.instances.iter().find(|i| i.config.id == id)
    }

    pub fn instance(&self, id: &str) -> Option<&HarnessInstanceStatus> {
        self.instances.iter().find(|i| i.config.id == id)
    }

    pub fn select_instance(&mut self, id: &str, backend: &dyn LeverBackend) {
        if self.instances.iter().any(|i| i.config.id == id) {
            self.selected_id = Some(id.to_string());
            self.draft = self.selected_instance().map(|i| InstanceDraft::from_config(&i.config));
            self.add_wizard = None;
            self.confirm = None;
            self.refusal_error = None;
            self.preload_selected_models(backend);
        }
    }

    pub fn set_page(&mut self, page: PageId, backend: &dyn LeverBackend) {
        self.page = page;
        self.confirm = None;
        if page == PageId::Threads && self.connected {
            self.preload_threads_data(backend);
        } else if page == PageId::Harnesses && self.connected {
            self.preload_selected_models(backend);
        } else if page == PageId::General {
            self.drawer_place = backend.read_drawer_place();
        }
    }

    pub fn preload_selected_models(&mut self, backend: &dyn LeverBackend) {
        if !self.connected {
            return;
        }
        let Some(inst) = self.selected_instance() else {
            return;
        };
        if !inst.config.enabled || matches!(inst.state, InstanceState::NotInstalled | InstanceState::Off) {
            return;
        }
        let id = inst.config.id.clone();
        if let Ok(offer) = backend.models(&id, false, true) {
            self.offers.insert(id, offer);
        }
    }

    pub fn preload_threads_data(&mut self, backend: &dyn LeverBackend) {
        if !self.connected {
            return;
        }
        let target_id = self.new_thread.instance.clone().or_else(|| {
            self.instances
                .iter()
                .find(|i| i.config.enabled)
                .map(|i| i.config.id.clone())
        });
        if let Some(id) = target_id {
            if let Ok(offer) = backend.models(&id, false, false) {
                self.offers.insert(id.clone(), offer);
            }
            if let Some(model) = self.new_thread.model.clone()
                && let Ok(efforts) = backend.efforts(&id, &model)
            {
                self.efforts.insert((id, model), efforts);
            }
        }
    }

    pub fn draft_is_dirty(&self) -> bool {
        self.draft
            .as_ref()
            .zip(self.selected_instance())
            .is_some_and(|(d, i)| d.is_dirty_against(&i.config))
    }

    pub fn discard_draft(&mut self) {
        self.draft = self.selected_instance().map(|i| InstanceDraft::from_config(&i.config));
        self.refusal_error = None;
    }

    fn require_connected(&mut self) -> bool {
        if !self.connected {
            self.refusal_error = None;
            return false;
        }
        true
    }

    fn handle_backend_error(&mut self, err: BackendError) {
        match err {
            BackendError::Disconnected(msg) => self.apply_disconnected(msg),
            BackendError::Refused { message, .. } | BackendError::Transport(message) => {
                self.refusal_error = Some(message);
            }
        }
    }

    fn upsert_status(&mut self, updated: HarnessInstanceStatus) {
        if let Some(existing) = self.instances.iter_mut().find(|i| i.config.id == updated.config.id) {
            *existing = updated.clone();
        } else {
            self.instances.push(updated.clone());
        }
        if self.selected_id.as_deref() == Some(updated.config.id.as_str()) {
            self.draft = Some(InstanceDraft::from_config(&updated.config));
        }
    }

    pub fn toggle_instance_enabled(&mut self, id: &str, enabled: bool, backend: &dyn LeverBackend) -> bool {
        if !self.require_connected() {
            return false;
        }
        let Some(current) = self.instance(id).cloned() else {
            return false;
        };
        let name = current.config.name.clone();
        let mut next = current.config;
        next.enabled = enabled;
        self.refusal_error = None;
        match backend.update_instance(next) {
            Ok(status) => {
                self.upsert_status(status);
                self.notice = Some(if enabled {
                    format!("Switched {name} on.")
                } else {
                    format!("Switched {name} off.")
                });
                true
            }
            Err(err) => {
                self.handle_backend_error(err);
                false
            }
        }
    }

    pub fn toggle_free_hosted_models(&mut self, id: &str, enabled: bool, backend: &dyn LeverBackend) -> bool {
        if !self.require_connected() {
            return false;
        }
        self.refusal_error = None;
        match backend.set_free_models(id, enabled) {
            Ok(()) => {
                if let Some(inst) = self.instances.iter_mut().find(|i| i.config.id == id) {
                    inst.config.free_hosted_models = enabled;
                }
                if let Ok(offer) = backend.models(id, true, true) {
                    self.offers.insert(id.to_string(), offer);
                }
                self.notice = Some(if enabled {
                    "OpenCode free hosted Models switched on.".into()
                } else {
                    "OpenCode free hosted Models switched off.".into()
                });
                true
            }
            Err(err) => {
                self.handle_backend_error(err);
                false
            }
        }
    }

    pub fn save_draft(&mut self, backend: &dyn LeverBackend) -> bool {
        if !self.require_connected() {
            return false;
        }
        let (Some(draft), Some(base)) = (self.draft.clone(), self.selected_instance().cloned()) else {
            return false;
        };
        let next = draft.apply_to(&base.config);
        self.refusal_error = None;
        match backend.update_instance(next) {
            Ok(updated) => {
                self.upsert_status(updated);
                self.notice = Some("Saved harness settings.".into());
                true
            }
            Err(err) => {
                self.handle_backend_error(err);
                false
            }
        }
    }

    pub fn set_draft_accent_and_save(&mut self, hex: &str, backend: &dyn LeverBackend) -> bool {
        if !self.require_connected() {
            return false;
        }
        if let Some(draft) = self.draft.as_mut() {
            draft.accent = hex.to_string();
        }
        self.save_draft(backend)
    }

    pub fn toggle_model_hidden(&mut self, instance_id: &str, model_id: &str, backend: &dyn LeverBackend) -> bool {
        self.mutate_models(instance_id, backend, |models| {
            if let Some(pos) = models.hidden.iter().position(|m| m == model_id) {
                models.hidden.remove(pos);
            } else {
                models.hidden.push(model_id.to_string());
            }
        })
    }

    pub fn toggle_model_starred(&mut self, instance_id: &str, model_id: &str, backend: &dyn LeverBackend) -> bool {
        self.mutate_models(instance_id, backend, |models| {
            if let Some(pos) = models.starred.iter().position(|m| m == model_id) {
                models.starred.remove(pos);
            } else {
                models.starred.push(model_id.to_string());
            }
        })
    }

    pub fn move_model(&mut self, instance_id: &str, model_id: &str, delta: isize, backend: &dyn LeverBackend) -> bool {
        let mut order: Vec<String> = self.visible_model_ids(instance_id);
        let Some(pos) = order.iter().position(|m| m == model_id) else {
            return false;
        };
        let next_pos = (pos as isize + delta).clamp(0, order.len().saturating_sub(1) as isize) as usize;
        if next_pos == pos {
            return false;
        }
        let item = order.remove(pos);
        order.insert(next_pos, item);
        self.mutate_models(instance_id, backend, |models| {
            models.order = order;
        })
    }

    pub fn add_custom_model(
        &mut self,
        instance_id: &str,
        model_id: &str,
        name: &str,
        backend: &dyn LeverBackend,
    ) -> bool {
        if !self.require_connected() {
            return false;
        }
        let id = model_id.trim();
        if id.is_empty() {
            self.refusal_error = Some("Enter a Model ID to add.".into());
            return false;
        }
        let display = if name.trim().is_empty() {
            id.to_string()
        } else {
            name.trim().to_string()
        };
        let added = AddedModel {
            id: id.to_string(),
            name: display,
            provider: None,
            provider_name: None,
        };
        self.mutate_models(instance_id, backend, |models| {
            models.added.retain(|m| m.id != added.id);
            models.added.push(added);
        })
    }

    pub fn remove_custom_model(&mut self, instance_id: &str, model_id: &str, backend: &dyn LeverBackend) -> bool {
        self.mutate_models(instance_id, backend, |models| {
            models.added.retain(|m| m.id != model_id);
            models.hidden.retain(|m| m != model_id);
            models.starred.retain(|m| m != model_id);
            models.order.retain(|m| m != model_id);
        })
    }

    fn visible_model_ids(&self, instance_id: &str) -> Vec<String> {
        let mut ids: Vec<String> = Vec::new();
        if let Some(offer) = self.offers.get(instance_id) {
            for m in &offer.models {
                if !ids.contains(&m.id) {
                    ids.push(m.id.clone());
                }
            }
        }
        if let Some(inst) = self.instance(instance_id) {
            for m in &inst.config.models.added {
                if !ids.contains(&m.id) {
                    ids.push(m.id.clone());
                }
            }
            for id in &inst.config.models.hidden {
                if !ids.contains(id) {
                    ids.push(id.clone());
                }
            }
            if !inst.config.models.order.is_empty() {
                let mut ordered = Vec::new();
                for o in &inst.config.models.order {
                    if ids.contains(o) && !ordered.contains(o) {
                        ordered.push(o.clone());
                    }
                }
                for id in ids {
                    if !ordered.contains(&id) {
                        ordered.push(id);
                    }
                }
                return ordered;
            }
        }
        ids
    }

    fn mutate_models<F>(&mut self, instance_id: &str, backend: &dyn LeverBackend, edit: F) -> bool
    where
        F: FnOnce(&mut InstanceModelsConfig),
    {
        if !self.require_connected() {
            return false;
        }
        let Some(current) = self.instance(instance_id).cloned() else {
            return false;
        };
        let mut next = current.config;
        edit(&mut next.models);
        self.refusal_error = None;
        match backend.update_instance(next) {
            Ok(updated) => {
                self.upsert_status(updated);
                if let Ok(offer) = backend.models(instance_id, false, true) {
                    self.offers.insert(instance_id.to_string(), offer);
                }
                true
            }
            Err(err) => {
                self.handle_backend_error(err);
                false
            }
        }
    }

    pub fn refresh_models_for(&mut self, instance_id: &str, backend: &dyn LeverBackend) -> bool {
        if !self.require_connected() {
            return false;
        }
        self.refusal_error = None;
        match backend.models(instance_id, true, true) {
            Ok(offer) => {
                self.offers.insert(instance_id.to_string(), offer);
                self.notice = Some("Refreshed Models.".into());
                true
            }
            Err(err) => {
                self.handle_backend_error(err);
                false
            }
        }
    }

    pub fn check_again(&mut self, backend: &dyn LeverBackend) -> bool {
        if !self.require_connected() {
            return false;
        }
        self.checking = true;
        self.refusal_error = None;
        let res = backend.check_instances(None);
        self.checking = false;
        match res {
            Ok(snapshot) => {
                self.apply_snapshot(snapshot);
                self.preload_selected_models(backend);
                self.notice = Some("Checked all harnesses.".into());
                true
            }
            Err(err) => {
                self.handle_backend_error(err);
                false
            }
        }
    }

    pub fn sign_in(&mut self, instance_id: &str, backend: &dyn LeverBackend) -> bool {
        if !self.require_connected() {
            return false;
        }
        let Some(inst) = self.instance(instance_id) else {
            return false;
        };
        let kind = inst.config.kind;
        let name = inst.config.name.clone();
        if kind == HarnessKind::Acp {
            self.refusal_error = Some("Agent Client Protocol commands have no sign-in flow.".into());
            return false;
        }
        self.refusal_error = None;
        match backend.launch_sign_in(instance_id) {
            Ok(()) => {
                self.notice = Some(format!(
                    "Opened sign-in terminal for {name}. Lever will re-check when it closes."
                ));
                true
            }
            Err(err) => {
                self.handle_backend_error(err);
                false
            }
        }
    }

    pub fn start_add_wizard(&mut self) {
        if !self.connected {
            return;
        }
        self.confirm = None;
        self.refusal_error = None;
        self.add_wizard = Some(AddHarnessWizard::new());
    }

    pub fn cancel_add_wizard(&mut self) {
        self.add_wizard = None;
    }

    pub fn finish_add_wizard(&mut self, backend: &dyn LeverBackend) -> bool {
        if !self.require_connected() {
            return false;
        }
        let Some(wizard) = self.add_wizard.clone() else {
            return false;
        };
        let cfg = match wizard.build_config() {
            Ok(c) => c,
            Err(msg) => {
                if let Some(w) = self.add_wizard.as_mut() {
                    w.error = Some(msg);
                }
                return false;
            }
        };
        self.refusal_error = None;
        match backend.add_instance(cfg) {
            Ok(created) => {
                let id = created.config.id.clone();
                let name = created.config.name.clone();
                self.upsert_status(created);
                self.selected_id = Some(id.clone());
                self.draft = self.selected_instance().map(|i| InstanceDraft::from_config(&i.config));
                self.add_wizard = None;
                self.notice = Some(format!("Added harness '{name}'."));
                self.preload_selected_models(backend);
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

    pub fn request_remove_selected(&mut self) {
        if !self.connected {
            return;
        }
        if let Some(inst) = self.selected_instance()
            && !inst.builtin
        {
            self.confirm = Some(PendingConfirm::RemoveInstance {
                id: inst.config.id.clone(),
                name: inst.config.name.clone(),
            });
        }
    }

    pub fn request_reset_selected(&mut self) {
        if !self.connected {
            return;
        }
        if let Some(inst) = self.selected_instance()
            && inst.builtin
        {
            self.confirm = Some(PendingConfirm::ResetInstance {
                id: inst.config.id.clone(),
                name: inst.config.name.clone(),
            });
        }
    }

    pub fn cancel_confirm(&mut self) {
        self.confirm = None;
    }

    pub fn execute_confirm(&mut self, backend: &dyn LeverBackend) -> bool {
        if !self.require_connected() {
            return false;
        }
        let Some(confirm) = self.confirm.take() else {
            return false;
        };
        self.refusal_error = None;
        match confirm {
            PendingConfirm::RemoveInstance { id, name } => match backend.remove_instance(&id) {
                Ok(()) => {
                    self.instances.retain(|i| i.config.id != id);
                    self.offers.remove(&id);
                    if self.new_thread.instance.as_deref() == Some(id.as_str()) {
                        self.new_thread.instance = None;
                        self.new_thread.model = None;
                        self.new_thread.effort = None;
                    }
                    if self.selected_id.as_deref() == Some(id.as_str()) {
                        self.selected_id = self.instances.first().map(|i| i.config.id.clone());
                        self.draft = self.selected_instance().map(|i| InstanceDraft::from_config(&i.config));
                    }
                    self.notice = Some(format!("Removed harness '{name}'."));
                    true
                }
                Err(err) => {
                    self.handle_backend_error(err);
                    false
                }
            },
            PendingConfirm::ResetInstance { id, name } => match backend.reset_instance(&id) {
                Ok(reset) => {
                    self.upsert_status(reset);
                    self.notice = Some(format!("Reset '{name}' to its default settings."));
                    true
                }
                Err(err) => {
                    self.handle_backend_error(err);
                    false
                }
            },
        }
    }

    pub fn set_new_thread_instance(&mut self, instance: Option<String>, backend: &dyn LeverBackend) -> bool {
        if !self.require_connected() {
            return false;
        }
        let mut next = self.new_thread.clone();
        if next.instance != instance {
            next.instance = instance.clone();
            next.model = None;
            next.effort = None;
        }
        let ok = self.save_new_thread(next, backend);
        if ok
            && let Some(id) = instance
            && let Ok(offer) = backend.models(&id, false, false)
        {
            self.offers.insert(id, offer);
        }
        ok
    }

    pub fn set_new_thread_model(&mut self, model: Option<String>, backend: &dyn LeverBackend) -> bool {
        if !self.require_connected() {
            return false;
        }
        let mut next = self.new_thread.clone();
        if next.model != model {
            next.model = model.clone();
            next.effort = None;
        }
        let ok = self.save_new_thread(next, backend);
        if ok
            && let (Some(inst), Some(m)) = (self.new_thread.instance.clone(), model)
            && let Ok(levels) = backend.efforts(&inst, &m)
        {
            self.efforts.insert((inst, m), levels);
        }
        ok
    }

    pub fn set_new_thread_effort(&mut self, effort: Option<String>, backend: &dyn LeverBackend) -> bool {
        if !self.require_connected() {
            return false;
        }
        let mut next = self.new_thread.clone();
        next.effort = effort;
        self.save_new_thread(next, backend)
    }

    pub fn set_new_thread_mode(&mut self, mode: Option<String>, backend: &dyn LeverBackend) -> bool {
        if !self.require_connected() {
            return false;
        }
        let mut next = self.new_thread.clone();
        next.mode = mode;
        self.save_new_thread(next, backend)
    }

    fn save_new_thread(&mut self, next: NewThreadStart, backend: &dyn LeverBackend) -> bool {
        self.refusal_error = None;
        match backend.set_new_thread(next) {
            Ok(saved) => {
                self.new_thread = saved;
                self.notice = Some("Saved new-thread defaults.".into());
                true
            }
            Err(err) => {
                self.handle_backend_error(err);
                false
            }
        }
    }

    pub fn set_drawer_popped(&mut self, popped: bool, backend: &dyn LeverBackend) -> bool {
        if !self.require_connected() {
            return false;
        }
        let next = DrawerPlace {
            popped,
            fraction: self.drawer_place.fraction,
        };
        self.save_drawer_place(next, backend)
    }

    pub fn set_drawer_fraction(&mut self, fraction: Option<f64>, backend: &dyn LeverBackend) -> bool {
        if !self.require_connected() {
            return false;
        }
        let next = DrawerPlace {
            popped: self.drawer_place.popped,
            fraction,
        };
        self.save_drawer_place(next, backend)
    }

    fn save_drawer_place(&mut self, next: DrawerPlace, backend: &dyn LeverBackend) -> bool {
        self.refusal_error = None;
        match backend.write_drawer_place(next) {
            Ok(()) => {
                self.drawer_place = next;
                self.notice = Some("Saved Agent's surface settings.".into());
                true
            }
            Err(err) => {
                self.handle_backend_error(err);
                false
            }
        }
    }

    /// Handles `Escape`: cancels an inline confirmation or Add wizard first;
    /// returns `true` if the window itself should close.
    pub fn handle_escape(&mut self) -> bool {
        if self.confirm.is_some() {
            self.confirm = None;
            return false;
        }
        if self.add_wizard.is_some() {
            self.add_wizard = None;
            return false;
        }
        true
    }
}

pub fn default_accent_for(kind: HarnessKind) -> &'static str {
    match kind {
        HarnessKind::OpenCode => "#49D7E8",
        HarnessKind::ClaudeCode => "#D97757",
        HarnessKind::Acp => "#6D8191",
    }
}

pub fn state_label(status: &HarnessInstanceStatus) -> String {
    match status.state {
        InstanceState::Off => "Off".into(),
        InstanceState::NotInstalled => "Not installed".into(),
        InstanceState::NotSignedIn => "Not signed in".into(),
        InstanceState::SignedIn => match status.signed_in_as.as_deref() {
            Some(who) if !who.trim().is_empty() => format!("Signed in as {who}"),
            _ => "Signed in".into(),
        },
        InstanceState::Ready => "Ready".into(),
        InstanceState::Locked => "Locked".into(),
        InstanceState::UnsupportedVersion => "Unsupported version".into(),
    }
}

pub fn parse_hex_color(raw: &str) -> Option<u32> {
    let hex = raw.trim().strip_prefix('#')?;
    if hex.len() != 6 {
        return None;
    }
    u32::from_str_radix(hex, 16).ok()
}

pub fn is_valid_hex_color(raw: &str) -> bool {
    parse_hex_color(raw).is_some()
}

pub fn is_valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id.as_bytes()[0].is_ascii_alphanumeric()
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

pub fn slugify_id(name: &str) -> String {
    let mut out = String::new();
    let mut prev_dash = false;
    for ch in name.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !out.is_empty() && !prev_dash && matches!(ch, ' ' | '-' | '_' | '.' | '/') {
            out.push('-');
            prev_dash = true;
        }
        if out.len() >= 64 {
            break;
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crowbar_ipc::protocol::ModelInfo;
    use std::sync::Mutex;

    struct FakeBackend {
        inner: Mutex<FakeInner>,
    }

    struct FakeInner {
        connected: bool,
        lever_version: String,
        snapshot: InstancesSnapshot,
        offers: BTreeMap<String, Offer>,
        efforts: BTreeMap<(String, String), Vec<EffortInfo>>,
        drawer: DrawerPlace,
        sign_ins: Vec<String>,
        checks: usize,
        writes: usize,
        next_refusal: Option<(String, String)>,
    }

    impl FakeBackend {
        fn with_defaults() -> Self {
            let mut offers = BTreeMap::new();
            offers.insert(
                "opencode".into(),
                Offer {
                    instance: Some("opencode".into()),
                    supported: true,
                    models: vec![
                        ModelInfo {
                            id: "openai/gpt-5".into(),
                            name: "GPT-5".into(),
                            provider: Some("openai".into()),
                            provider_name: Some("OpenAI".into()),
                            starred: false,
                            added: false,
                        },
                        ModelInfo {
                            id: "anthropic/claude-sonnet".into(),
                            name: "Claude Sonnet".into(),
                            provider: Some("anthropic".into()),
                            provider_name: Some("Anthropic".into()),
                            starred: false,
                            added: false,
                        },
                    ],
                    default_model: Some("openai/gpt-5".into()),
                    free_hosted_models: false,
                    modes: vec![],
                    steering: true,
                },
            );
            let mut efforts = BTreeMap::new();
            efforts.insert(
                ("opencode".into(), "openai/gpt-5".into()),
                vec![
                    EffortInfo {
                        id: "low".into(),
                        name: "Low".into(),
                    },
                    EffortInfo {
                        id: "high".into(),
                        name: "High".into(),
                    },
                ],
            );
            Self {
                inner: Mutex::new(FakeInner {
                    connected: true,
                    lever_version: "0.4.2".into(),
                    snapshot: InstancesSnapshot {
                        instances: vec![
                            HarnessInstanceStatus {
                                config: HarnessInstanceConfig {
                                    id: "opencode".into(),
                                    kind: HarnessKind::OpenCode,
                                    name: "OpenCode".into(),
                                    accent: "#49D7E8".into(),
                                    enabled: true,
                                    program: "/usr/local/bin/opencode".into(),
                                    config_dir: None,
                                    args: vec!["acp".into()],
                                    env: BTreeMap::new(),
                                    sensitive_env: vec![],
                                    free_hosted_models: false,
                                    models: InstanceModelsConfig::default(),
                                    watch_paths: vec![],
                                },
                                builtin: true,
                                state: InstanceState::SignedIn,
                                version: Some("2.1.0".into()),
                                signed_in_as: Some("person@example.org".into()),
                                state_detail: None,
                            },
                            HarnessInstanceStatus {
                                config: HarnessInstanceConfig {
                                    id: "claude-code".into(),
                                    kind: HarnessKind::ClaudeCode,
                                    name: "Claude Code".into(),
                                    accent: "#D97757".into(),
                                    enabled: false,
                                    program: "~/.local/bin/claude".into(),
                                    config_dir: None,
                                    args: vec![],
                                    env: BTreeMap::new(),
                                    sensitive_env: vec![],
                                    free_hosted_models: false,
                                    models: InstanceModelsConfig::default(),
                                    watch_paths: vec![],
                                },
                                builtin: true,
                                state: InstanceState::NotInstalled,
                                version: None,
                                signed_in_as: None,
                                state_detail: None,
                            },
                        ],
                        new_thread: NewThreadStart::default(),
                        last_pick: LastPick::default(),
                        settings_path: Some("/home/person/.config/crowbaros/lever.json".into()),
                        settings_error: None,
                    },
                    offers,
                    efforts,
                    drawer: DrawerPlace::default(),
                    sign_ins: vec![],
                    checks: 0,
                    writes: 0,
                    next_refusal: None,
                }),
            }
        }

        fn refuse_next(&self, code: &str, message: &str) {
            self.inner.lock().unwrap().next_refusal = Some((code.into(), message.into()));
        }

        fn set_connected(&self, connected: bool) {
            self.inner.lock().unwrap().connected = connected;
        }

        fn take_refusal(inner: &mut FakeInner) -> Result<(), BackendError> {
            if !inner.connected {
                return Err(BackendError::Disconnected("Lever is not running.".into()));
            }
            if let Some((code, message)) = inner.next_refusal.take() {
                return Err(BackendError::Refused { code, message });
            }
            Ok(())
        }
    }

    impl LeverBackend for FakeBackend {
        fn status(&self) -> Result<StatusInfo, BackendError> {
            let mut inner = self.inner.lock().unwrap();
            Self::take_refusal(&mut inner)?;
            Ok(StatusInfo {
                lever_version: inner.lever_version.clone(),
                harness_started: false,
                harnesses: vec![],
                free_hosted_models: false,
                models_chosen: true,
                default_mode: Some("ask-first".into()),
                new_thread: inner.snapshot.new_thread.clone(),
                last_pick: inner.snapshot.last_pick.clone(),
                settings_path: None,
                settings_error: inner.snapshot.settings_error.clone(),
            })
        }

        fn instances(&self) -> Result<InstancesSnapshot, BackendError> {
            let mut inner = self.inner.lock().unwrap();
            Self::take_refusal(&mut inner)?;
            Ok(inner.snapshot.clone())
        }

        fn check_instances(&self, _id: Option<&str>) -> Result<InstancesSnapshot, BackendError> {
            let mut inner = self.inner.lock().unwrap();
            Self::take_refusal(&mut inner)?;
            inner.checks += 1;
            Ok(inner.snapshot.clone())
        }

        fn add_instance(&self, instance: HarnessInstanceConfig) -> Result<HarnessInstanceStatus, BackendError> {
            let mut inner = self.inner.lock().unwrap();
            Self::take_refusal(&mut inner)?;
            if inner.snapshot.instances.iter().any(|i| i.config.id == instance.id) {
                return Err(BackendError::Refused {
                    code: "already-exists".into(),
                    message: format!("A harness instance with ID '{}' already exists.", instance.id),
                });
            }
            inner.writes += 1;
            let status = HarnessInstanceStatus {
                state: match instance.kind {
                    HarnessKind::Acp => InstanceState::Ready,
                    _ => InstanceState::NotSignedIn,
                },
                config: instance,
                builtin: false,
                version: None,
                signed_in_as: None,
                state_detail: None,
            };
            inner.snapshot.instances.push(status.clone());
            Ok(status)
        }

        fn update_instance(&self, instance: HarnessInstanceConfig) -> Result<HarnessInstanceStatus, BackendError> {
            let mut inner = self.inner.lock().unwrap();
            Self::take_refusal(&mut inner)?;
            inner.writes += 1;
            let Some(slot) = inner.snapshot.instances.iter_mut().find(|i| i.config.id == instance.id) else {
                return Err(BackendError::Refused {
                    code: "no-instance".into(),
                    message: format!("There is no harness instance '{}'.", instance.id),
                });
            };
            slot.config = instance;
            if !slot.config.enabled {
                slot.state = InstanceState::Off;
            }
            Ok(slot.clone())
        }

        fn remove_instance(&self, id: &str) -> Result<(), BackendError> {
            let mut inner = self.inner.lock().unwrap();
            Self::take_refusal(&mut inner)?;
            let Some(pos) = inner.snapshot.instances.iter().position(|i| i.config.id == id) else {
                return Err(BackendError::Refused {
                    code: "no-instance".into(),
                    message: format!("There is no harness instance '{id}'."),
                });
            };
            if inner.snapshot.instances[pos].builtin {
                return Err(BackendError::Refused {
                    code: "refused".into(),
                    message: "Built-in harness instances cannot be removed. Switch it off or reset it instead.".into(),
                });
            }
            inner.writes += 1;
            inner.snapshot.instances.remove(pos);
            Ok(())
        }

        fn reset_instance(&self, id: &str) -> Result<HarnessInstanceStatus, BackendError> {
            let mut inner = self.inner.lock().unwrap();
            Self::take_refusal(&mut inner)?;
            inner.writes += 1;
            let slot = inner
                .snapshot
                .instances
                .iter_mut()
                .find(|i| i.config.id == id)
                .ok_or_else(|| BackendError::Refused {
                    code: "no-instance".into(),
                    message: format!("There is no harness instance '{id}'."),
                })?;
            slot.config.name = if id == "opencode" {
                "OpenCode".into()
            } else {
                "Claude Code".into()
            };
            Ok(slot.clone())
        }

        fn set_free_models(&self, instance: &str, enabled: bool) -> Result<(), BackendError> {
            let mut inner = self.inner.lock().unwrap();
            Self::take_refusal(&mut inner)?;
            let slot = inner
                .snapshot
                .instances
                .iter_mut()
                .find(|i| i.config.id == instance)
                .ok_or_else(|| BackendError::Refused {
                    code: "no-instance".into(),
                    message: format!("There is no harness instance '{instance}'."),
                })?;
            if slot.config.kind != HarnessKind::OpenCode {
                return Err(BackendError::Refused {
                    code: "unsupported".into(),
                    message: format!(
                        "Harness '{}' does not have OpenCode free hosted Models.",
                        slot.config.name
                    ),
                });
            }
            slot.config.free_hosted_models = enabled;
            inner.writes += 1;
            Ok(())
        }

        fn models(&self, instance: &str, _refresh: bool, _include_hidden: bool) -> Result<Offer, BackendError> {
            let mut inner = self.inner.lock().unwrap();
            Self::take_refusal(&mut inner)?;
            Ok(inner.offers.get(instance).cloned().unwrap_or(Offer {
                instance: Some(instance.into()),
                supported: true,
                models: vec![],
                default_model: None,
                free_hosted_models: false,
                modes: vec![],
                steering: false,
            }))
        }

        fn efforts(&self, instance: &str, model: &str) -> Result<Vec<EffortInfo>, BackendError> {
            let mut inner = self.inner.lock().unwrap();
            Self::take_refusal(&mut inner)?;
            Ok(inner
                .efforts
                .get(&(instance.into(), model.into()))
                .cloned()
                .unwrap_or_default())
        }

        fn set_new_thread(&self, new_thread: NewThreadStart) -> Result<NewThreadStart, BackendError> {
            let mut inner = self.inner.lock().unwrap();
            Self::take_refusal(&mut inner)?;
            if new_thread.mode.as_deref() == Some("plan") {
                return Err(BackendError::Refused {
                    code: "invalid-request".into(),
                    message: "New threads can start in ask-first or full-access.".into(),
                });
            }
            inner.writes += 1;
            inner.snapshot.new_thread = new_thread.clone();
            Ok(new_thread)
        }

        fn launch_sign_in(&self, instance_id: &str) -> Result<(), BackendError> {
            let mut inner = self.inner.lock().unwrap();
            Self::take_refusal(&mut inner)?;
            inner.sign_ins.push(instance_id.to_string());
            Ok(())
        }

        fn read_drawer_place(&self) -> DrawerPlace {
            self.inner.lock().unwrap().drawer
        }

        fn write_drawer_place(&self, place: DrawerPlace) -> Result<(), BackendError> {
            let mut inner = self.inner.lock().unwrap();
            inner.writes += 1;
            inner.drawer = place;
            Ok(())
        }
    }

    #[test]
    fn harnesses_page_edits_models_toggles_sign_in_and_check_again() {
        let backend = FakeBackend::with_defaults();
        let mut state = LeverSettingsState::new(PageId::Harnesses);
        state.load_initial(&backend);

        assert!(state.connected);
        assert_eq!(state.selected_id.as_deref(), Some("opencode"));
        assert_eq!(state.lever_version.as_deref(), Some("0.4.2"));
        assert_eq!(
            state.settings_path.as_deref(),
            Some("/home/person/.config/crowbaros/lever.json")
        );

        // Toggle OpenCode free hosted Models.
        assert!(state.toggle_free_hosted_models("opencode", true, &backend));
        assert!(state.instance("opencode").unwrap().config.free_hosted_models);

        // Edit draft fields & save.
        {
            let d = state.draft.as_mut().unwrap();
            d.name = "Personal OpenCode".into();
            d.env.push(("CUSTOM_ENDPOINT".into(), "https://example.org".into()));
            d.args.push("--verbose".into());
        }
        assert!(state.draft_is_dirty());
        assert!(state.save_draft(&backend));
        assert!(!state.draft_is_dirty());
        assert_eq!(state.instance("opencode").unwrap().config.name, "Personal OpenCode");

        // Model customization: star, hide, reorder, add, remove.
        assert!(state.toggle_model_starred("opencode", "openai/gpt-5", &backend));
        assert_eq!(
            state.instance("opencode").unwrap().config.models.starred,
            vec!["openai/gpt-5"]
        );
        assert!(state.toggle_model_hidden("opencode", "anthropic/claude-sonnet", &backend));
        assert_eq!(
            state.instance("opencode").unwrap().config.models.hidden,
            vec!["anthropic/claude-sonnet"]
        );
        assert!(state.move_model("opencode", "anthropic/claude-sonnet", -1, &backend));
        assert_eq!(
            state.instance("opencode").unwrap().config.models.order[0],
            "anthropic/claude-sonnet"
        );
        assert!(state.add_custom_model("opencode", "local/qwen", "Local Qwen", &backend));
        assert_eq!(state.instance("opencode").unwrap().config.models.added.len(), 1);
        assert!(state.remove_custom_model("opencode", "local/qwen", &backend));
        assert!(state.instance("opencode").unwrap().config.models.added.is_empty());

        // Sign in and Check again.
        assert!(state.sign_in("opencode", &backend));
        assert_eq!(backend.inner.lock().unwrap().sign_ins, vec!["opencode"]);
        assert!(state.check_again(&backend));
        assert_eq!(backend.inner.lock().unwrap().checks, 1);

        // Toggle instance off.
        assert!(state.toggle_instance_enabled("opencode", false, &backend));
        assert!(!state.instance("opencode").unwrap().config.enabled);
    }

    #[test]
    fn add_harness_three_steps_and_confirmed_removal() {
        let backend = FakeBackend::with_defaults();
        let mut state = LeverSettingsState::new(PageId::Harnesses);
        state.load_initial(&backend);

        state.start_add_wizard();
        {
            let w = state.add_wizard.as_mut().unwrap();
            assert_eq!(w.step, AddStep::Kind);
            w.select_kind(HarnessKind::ClaudeCode);
            assert!(w.next_step().is_ok());
            assert_eq!(w.step, AddStep::Identity);
            w.set_name("Claude Work".into());
            assert_eq!(w.id, "claude-work");
            assert_eq!(w.config_dir, "~/.config/crowbaros/harnesses/claude-work");
            w.set_accent("#5EC287".into());
            assert!(w.next_step().is_ok());
            assert_eq!(w.step, AddStep::Settings);
            w.env.push(("ANTHROPIC_BASE_URL".into(), "https://example.org".into()));
        }
        assert!(state.finish_add_wizard(&backend));
        assert!(state.add_wizard.is_none());
        assert_eq!(state.selected_id.as_deref(), Some("claude-work"));
        assert!(!state.selected_instance().unwrap().builtin);

        // Escape cancels confirm before closing window.
        state.request_remove_selected();
        assert!(matches!(state.confirm, Some(PendingConfirm::RemoveInstance { .. })));
        assert!(!state.handle_escape());
        assert!(state.confirm.is_none());
        assert!(state.instance("claude-work").is_some());

        // Confirm actually removes added instance.
        state.request_remove_selected();
        assert!(state.execute_confirm(&backend));
        assert!(state.instance("claude-work").is_none());
        assert_eq!(state.selected_id.as_deref(), Some("opencode"));

        // Built-in instance cannot initiate remove, only reset.
        state.request_remove_selected();
        assert!(state.confirm.is_none());
        state.request_reset_selected();
        assert!(matches!(state.confirm, Some(PendingConfirm::ResetInstance { .. })));
        assert!(state.execute_confirm(&backend));
    }

    #[test]
    fn threads_and_general_pages_update_state_and_persist() {
        let backend = FakeBackend::with_defaults();
        let mut state = LeverSettingsState::new(PageId::Threads);
        state.load_initial(&backend);
        state.set_page(PageId::Threads, &backend);

        assert!(state.set_new_thread_instance(Some("opencode".into()), &backend));
        assert!(state.set_new_thread_model(Some("openai/gpt-5".into()), &backend));
        assert!(state.set_new_thread_effort(Some("high".into()), &backend));
        assert!(state.set_new_thread_mode(Some("full-access".into()), &backend));
        assert_eq!(state.new_thread.instance.as_deref(), Some("opencode"));
        assert_eq!(state.new_thread.model.as_deref(), Some("openai/gpt-5"));
        assert_eq!(state.new_thread.effort.as_deref(), Some("high"));
        assert_eq!(state.new_thread.mode.as_deref(), Some("full-access"));
        assert_eq!(
            state
                .efforts
                .get(&("opencode".into(), "openai/gpt-5".into()))
                .map(Vec::len),
            Some(2)
        );

        state.set_page(PageId::General, &backend);
        assert!(state.set_drawer_popped(true, &backend));
        assert!(state.set_drawer_fraction(Some(0.48), &backend));
        assert_eq!(
            backend.read_drawer_place(),
            DrawerPlace {
                popped: true,
                fraction: Some(0.48),
            }
        );
    }

    #[test]
    fn external_model_config_changes_and_filtered_broadcasts_sync_live() {
        let backend = FakeBackend::with_defaults();
        let mut state = LeverSettingsState::new(PageId::Harnesses);
        state.load_initial(&backend);
        assert!(state.toggle_model_starred("opencode", "openai/gpt-5", &backend));
        assert!(state.toggle_model_hidden("opencode", "anthropic/claude-sonnet", &backend));
        assert!(state.add_custom_model("opencode", "local/qwen", "Local Qwen", &backend));

        // Simulate an external broadcast of Event::Models (which omits hidden models).
        let mut filtered = backend.models("opencode", false, false).unwrap();
        filtered.models.retain(|m| m.id != "anthropic/claude-sonnet");
        state.apply_offer(filtered);
        let rows = state.resolved_models_for("opencode");
        assert!(
            rows.iter().any(|r| r.id == "anthropic/claude-sonnet" && r.hidden),
            "hidden Model must remain visible in Lever Settings after broadcast: {rows:?}"
        );

        // Simulate editing lever.json externally: reorder, unstar, and remove added model.
        let mut snap = backend.instances().unwrap();
        let oc = snap.instances.iter_mut().find(|i| i.config.id == "opencode").unwrap();
        oc.config.models.starred.clear();
        oc.config.models.added.clear();
        oc.config.models.order = vec!["anthropic/claude-sonnet".into(), "openai/gpt-5".into()];
        state.apply_snapshot(snap);

        let updated = state.resolved_models_for("opencode");
        assert_eq!(updated[0].id, "anthropic/claude-sonnet");
        assert_eq!(updated[1].id, "openai/gpt-5");
        assert!(updated.iter().all(|r| !r.starred), "external unstar must reflect live");
        assert!(
            !updated.iter().any(|r| r.id == "local/qwen"),
            "externally removed added Model must disappear live"
        );
    }

    #[test]
    fn with_lever_stopped_window_says_so_and_changes_nothing() {
        let backend = FakeBackend::with_defaults();
        backend.set_connected(false);
        let mut state = LeverSettingsState::new(PageId::Harnesses);
        state.load_initial(&backend);

        assert!(!state.connected);
        assert!(state.connection_error.is_some());
        assert!(!state.toggle_instance_enabled("opencode", false, &backend));
        assert!(!state.toggle_free_hosted_models("opencode", true, &backend));
        assert!(!state.check_again(&backend));
        assert!(!state.set_new_thread_mode(Some("full-access".into()), &backend));
        assert!(!state.set_drawer_popped(true, &backend));
        assert!(!state.set_drawer_fraction(Some(0.48), &backend));
        state.start_add_wizard();
        assert!(state.add_wizard.is_none());
        assert_eq!(backend.inner.lock().unwrap().writes, 0);
    }

    #[test]
    fn every_lever_refusal_is_surfaced_without_corrupting_state() {
        let backend = FakeBackend::with_defaults();
        let mut state = LeverSettingsState::new(PageId::Harnesses);
        state.load_initial(&backend);

        for (code, msg) in [
            (
                "settings-error",
                "Fix Lever's settings file before changing settings: bad json",
            ),
            ("already-exists", "A harness instance with ID 'work' already exists."),
            ("no-instance", "There is no harness instance 'ghost'."),
            ("refused", "Built-in harness instances cannot be removed."),
            ("invalid-request", "Invalid accent colour 'blue'."),
            (
                "unsupported",
                "Harness 'Claude Code' does not have OpenCode free hosted Models.",
            ),
            ("storage-error", "Could not write settings file: disk full"),
        ] {
            backend.refuse_next(code, msg);
            assert!(!state.toggle_instance_enabled("opencode", false, &backend));
            assert_eq!(state.refusal_error.as_deref(), Some(msg));
            assert!(state.instance("opencode").unwrap().config.enabled);
        }

        // ACP sign-in refused locally.
        state.start_add_wizard();
        {
            let w = state.add_wizard.as_mut().unwrap();
            w.select_kind(HarnessKind::Acp);
            w.next_step().unwrap();
            w.set_name("Custom ACP".into());
            w.next_step().unwrap();
            w.program = "/usr/local/bin/my-acp".into();
        }
        assert!(state.finish_add_wizard(&backend));
        assert!(!state.sign_in("custom-acp", &backend));
        assert!(state.refusal_error.as_deref().unwrap().contains("no sign-in"));
    }

    #[test]
    fn external_snapshot_updates_window_live_without_restart() {
        let backend = FakeBackend::with_defaults();
        let mut state = LeverSettingsState::new(PageId::Harnesses);
        state.load_initial(&backend);

        let mut external = backend.instances().unwrap();
        external.instances[0].config.name = "Edited On Disk".into();
        external.settings_error = Some("invalid JSON at line 4".into());
        state.apply_snapshot(external);

        assert_eq!(state.instance("opencode").unwrap().config.name, "Edited On Disk");
        assert_eq!(state.draft.as_ref().unwrap().name, "Edited On Disk");
        assert_eq!(state.settings_error.as_deref(), Some("invalid JSON at line 4"));
    }

    #[test]
    fn page_arg_parses_plain_and_uri_forms() {
        assert_eq!(PageId::from_arg("harnesses"), Some(PageId::Harnesses));
        assert_eq!(
            PageId::from_arg("crowbar-lever-settings://harnesses"),
            Some(PageId::Harnesses)
        );
        assert_eq!(
            PageId::from_arg("crowbar-lever-settings://threads/"),
            Some(PageId::Threads)
        );
        assert_eq!(PageId::from_arg("general"), Some(PageId::General));
        assert_eq!(PageId::from_arg("unknown"), None);
    }
}
