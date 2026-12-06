// SPDX-License-Identifier: MIT
//! Displayless state machine for Lever Settings: all three pages (`Harnesses`,
//! `Threads`, `General`), the three-step Add harness wizard, Models
//! customization, live file reload, Lever-stopped lockout, and refusal
//! reporting.

use crate::backend::{BackendError, LeverBackend};
use crate::drawer_place::DrawerPlace;
use crowbar_actions::vendor_apps::VendorAppDetails;
use crowbar_ipc::protocol::{
    AddedModel, EffortInfo, HarnessInstanceConfig, HarnessInstanceStatus, HarnessKind, InstanceModelsConfig,
    InstanceState, InstancesSnapshot, LastPick, NewThreadStart, Offer, SecretValue, StatusInfo, TitleModel,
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

/// Display state of one declared sensitive environment variable in Lever Settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SensitiveVarState {
    Set,
    NotSet,
    Locked,
}

impl SensitiveVarState {
    pub fn label(self) -> &'static str {
        match self {
            Self::Set => "Set in keyring",
            Self::NotSet => "Not set",
            Self::Locked => "Locked",
        }
    }
}

/// Returns whether a sensitive environment variable on `inst` is set in the
/// keyring, not set, or locked.
pub fn sensitive_var_state(inst: &HarnessInstanceStatus, key: &str) -> SensitiveVarState {
    if inst.keyring_locked || inst.state == InstanceState::Locked {
        SensitiveVarState::Locked
    } else if inst.sensitive_env_set.iter().any(|k| k == key) {
        SensitiveVarState::Set
    } else {
        SensitiveVarState::NotSet
    }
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
    pub sensitive_env: Vec<(String, SecretValue)>,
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
            sensitive_env: Vec::new(),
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

    pub fn build_config(&self) -> Result<(HarnessInstanceConfig, BTreeMap<String, SecretValue>), String> {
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

    /// Merges ONLY the fields modified relative to `origin` onto `latest`, so
    /// unrelated external edits in `lever.json` are preserved instead of
    /// overwritten when saving a draft.
    pub fn apply_diff_to(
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
            next.args = self.args.clone();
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
pub fn format_shell_args(args: &[String]) -> String {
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
pub fn parse_shell_args(raw: &str) -> Vec<String> {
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
                    if let Some(&next) = chars.peek() {
                        if matches!(next, '"' | '\\') {
                            cur.push(chars.next().unwrap());
                        } else {
                            cur.push('\\');
                        }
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

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PendingConfirm {
    RemoveInstance {
        id: String,
        name: String,
    },
    ResetInstance {
        id: String,
        name: String,
    },
    DiscardUnsavedClose,
    DiscardUnsavedSwitch {
        target_id: String,
        target_name: String,
    },
    DiscardUnsavedAdd,
    /// Install a harness by its vendor-app recipe, from `origin`. A recipe
    /// that `needs_root` raises an ask for its root acts.
    Install {
        id: String,
        name: String,
        recipe: String,
        origin: String,
        needs_root: bool,
    },
    /// Close the window while an install runs, which stops it.
    StopInstallClose {
        name: String,
    },
}

/// A harness install going on: the `vendor-apps install` action for its
/// recipe, and the latest line of its output.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstallRun {
    pub id: String,
    pub name: String,
    pub recipe: String,
    pub latest: Option<String>,
    /// Output after the last line break, kept until its line ends.
    pub partial: String,
}

/// Where the `claude-code` recipe puts the program.
const CLAUDE_CODE_PROGRAM: &str = "~/.local/bin/claude";

/// The vendor-app recipe that installs an instance's program, where
/// CrowbarOS ships one and it puts the program where the instance looks.
/// OpenCode comes with Base, and an Agent Client Protocol command is the
/// person's own.
pub fn install_recipe_for(config: &HarnessInstanceConfig) -> Option<&'static str> {
    match config.kind {
        HarnessKind::ClaudeCode if is_program(&config.program, CLAUDE_CODE_PROGRAM) => Some("claude-code"),
        HarnessKind::ClaudeCode | HarnessKind::OpenCode | HarnessKind::Acp => None,
    }
}

/// Whether `program` names `home_path`, written from `~` or in full.
fn is_program(program: &str, home_path: &str) -> bool {
    let program = program.trim();
    if program == home_path {
        return true;
    }
    let Some(rest) = home_path.strip_prefix("~/") else {
        return false;
    };
    std::env::var_os("HOME")
        .filter(|home| !home.is_empty())
        .is_some_and(|home| std::path::Path::new(program) == std::path::Path::new(&home).join(rest))
}

/// Whether the window offers Install: a recipe installs the instance's
/// program and the program was not found at Lever's last look.
pub fn can_install(inst: &HarnessInstanceStatus) -> bool {
    install_recipe_for(&inst.config).is_some() && (!inst.installed || inst.state == InstanceState::NotInstalled)
}

/// Whether the instance has a sign-in to offer: it is on, installed, and
/// not an Agent Client Protocol command.
pub fn can_sign_in(inst: &HarnessInstanceStatus) -> bool {
    inst.config.kind != HarnessKind::Acp
        && inst.config.enabled
        && !matches!(inst.state, InstanceState::NotInstalled | InstanceState::Off)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SnapshotDiff {
    pub draft_changed: bool,
    pub selected_offer_stale: bool,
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
    pub draft_base: Option<HarnessInstanceConfig>,
    pub new_thread: NewThreadStart,
    pub last_pick: LastPick,
    pub titles: TitleModel,
    pub offers: BTreeMap<String, Offer>,
    pub efforts: BTreeMap<(String, String), Vec<EffortInfo>>,
    pub drawer_place: DrawerPlace,
    pub checking: bool,
    pub snapshot_seq: u64,
    pub refusal_error: Option<String>,
    pub notice: Option<String>,
    pub add_wizard: Option<AddHarnessWizard>,
    pub confirm: Option<PendingConfirm>,
    pub install: Option<InstallRun>,
    /// Whether a look was asked for while another ran.
    pub queued_look: bool,
    /// Whether `vendor-apps show` is being asked about a recipe.
    pub install_lookup: bool,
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
            draft_base: None,
            new_thread: NewThreadStart::default(),
            last_pick: LastPick::default(),
            titles: TitleModel::default(),
            offers: BTreeMap::new(),
            efforts: BTreeMap::new(),
            drawer_place: DrawerPlace::default(),
            checking: false,
            snapshot_seq: 0,
            refusal_error: None,
            notice: None,
            add_wizard: None,
            confirm: None,
            install: None,
            queued_look: false,
            install_lookup: false,
        }
    }

    pub fn load_initial(&mut self, backend: &dyn LeverBackend) {
        self.drawer_place = backend.read_drawer_place();
        match (backend.status(), backend.instances()) {
            (Ok(status), Ok(snapshot)) => {
                self.apply_connected(status, snapshot);
                self.preload_selected_models(backend);
                if self.page == PageId::Threads {
                    self.preload_threads_data(backend);
                    self.preload_title_models(backend);
                }
            }
            (Err(err), _) | (_, Err(err)) => {
                self.apply_disconnected(err.to_string());
            }
        }
    }

    pub fn apply_connected(&mut self, status: StatusInfo, snapshot: InstancesSnapshot) -> SnapshotDiff {
        self.connected = true;
        self.connection_error = None;
        self.lever_version = Some(status.lever_version);
        self.apply_snapshot(snapshot)
    }

    pub fn apply_disconnected(&mut self, message: String) {
        self.connected = false;
        self.connection_error = Some(message);
        self.checking = false;
        self.queued_look = false;
        self.snapshot_seq = self.snapshot_seq.wrapping_add(1);
        self.confirm = None;
        self.add_wizard = None;
    }

    fn reset_draft_from_selected(&mut self) {
        let cfg = self.selected_instance().map(|i| i.config.clone());
        self.draft = cfg.as_ref().map(InstanceDraft::from_config);
        self.draft_base = cfg;
    }

    pub fn apply_snapshot(&mut self, snapshot: InstancesSnapshot) -> SnapshotDiff {
        // Receiving a live snapshot on the healthy watch stream proves Lever is up.
        self.connected = true;
        self.connection_error = None;
        self.snapshot_seq = self.snapshot_seq.wrapping_add(1);
        let was_dirty = self.draft_is_dirty();
        let prev_selected_id = self.selected_id.clone();
        let prev_selected = self.selected_instance().cloned();

        self.settings_path = snapshot.settings_path;
        self.settings_error = snapshot.settings_error;
        self.new_thread = snapshot.new_thread;
        self.last_pick = snapshot.last_pick;
        self.titles = snapshot.titles;
        self.instances = snapshot.instances;

        let still_present = self
            .selected_id
            .as_deref()
            .is_some_and(|id| self.instances.iter().any(|i| i.config.id == id));
        let draft_changed = if !still_present {
            self.selected_id = self.instances.first().map(|i| i.config.id.clone());
            self.reset_draft_from_selected();
            true
        } else if !was_dirty {
            let next_cfg = self.selected_instance().map(|i| &i.config);
            let prev_cfg = prev_selected.as_ref().map(|i| &i.config);
            let changed = prev_cfg != next_cfg || self.draft.is_none();
            self.reset_draft_from_selected();
            changed
        } else {
            false
        };

        // An Install confirm goes once Lever finds nothing left to install.
        if let Some(PendingConfirm::Install { id, .. }) = self.confirm.as_ref()
            && !self.instance(id).is_some_and(can_install)
        {
            self.confirm = None;
        }

        let next_selected = self.selected_instance();
        let selected_offer_stale = match (prev_selected.as_ref(), next_selected) {
            (_, None) => false,
            (None, Some(_)) => true,
            (Some(old), Some(new)) => {
                prev_selected_id.as_deref() != Some(new.config.id.as_str())
                    || !self.offers.contains_key(&new.config.id)
                    || old.config.enabled != new.config.enabled
                    || old.config.models != new.config.models
                    || old.config.free_hosted_models != new.config.free_hosted_models
                    || old.config.program != new.config.program
                    || old.config.config_dir != new.config.config_dir
                    || old.config.args != new.config.args
                    || old.config.env != new.config.env
                    || old.state != new.state
            }
        };

        SnapshotDiff {
            draft_changed,
            selected_offer_stale,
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

    #[cfg(test)]
    pub fn select_instance(&mut self, id: &str, backend: &dyn LeverBackend) {
        if self.instances.iter().any(|i| i.config.id == id) {
            self.selected_id = Some(id.to_string());
            self.reset_draft_from_selected();
            self.add_wizard = None;
            self.confirm = None;
            self.refusal_error = None;
            self.preload_selected_models(backend);
        }
    }

    /// Selects `id` without blocking on a synchronous Models fetch; returns
    /// `true` when the active selection changed so the UI can sync inputs and
    /// preload Models asynchronously. Clicking the already-selected harness is
    /// a no-op (preserving unsaved edits); switching to a different harness with
    /// unsaved edits asks for confirmation first.
    pub fn select_instance_local(&mut self, id: &str) -> bool {
        let Some(target) = self.instance(id) else {
            return false;
        };
        if self.selected_id.as_deref() == Some(id) && self.add_wizard.is_none() {
            return false;
        }
        if self.connected && self.draft_is_dirty() {
            self.confirm = Some(PendingConfirm::DiscardUnsavedSwitch {
                target_id: target.config.id.clone(),
                target_name: target.config.name.clone(),
            });
            return false;
        }
        self.selected_id = Some(id.to_string());
        self.reset_draft_from_selected();
        self.add_wizard = None;
        self.confirm = None;
        self.refusal_error = None;
        true
    }

    pub fn selected_models_fetch_target(&self) -> Option<String> {
        if !self.connected {
            return None;
        }
        let inst = self.selected_instance()?;
        if !inst.config.enabled
            || matches!(
                inst.state,
                InstanceState::NotInstalled | InstanceState::Off | InstanceState::Locked
            )
        {
            return None;
        }
        Some(inst.config.id.clone())
    }

    pub fn threads_fetch_target(&self) -> Option<(String, Option<String>)> {
        if !self.connected {
            return None;
        }
        let id = self.new_thread.instance.clone().or_else(|| {
            self.instances
                .iter()
                .find(|i| i.config.enabled)
                .map(|i| i.config.id.clone())
        })?;
        Some((id, self.new_thread.model.clone()))
    }

    /// Which harness instance and Model write a thread's title. A saved
    /// instance that no longer exists reads as the thread's own harness, and
    /// so does a Model saved with no instance.
    pub fn effective_titles(&self) -> TitleModel {
        match self.titles.instance.as_deref() {
            Some(id) if self.instance(id).is_some() => self.titles.clone(),
            _ => TitleModel::default(),
        }
    }

    /// The instance whose Models the Titles group lists, when it can offer any.
    pub fn titles_fetch_target(&self) -> Option<String> {
        if !self.connected {
            return None;
        }
        let id = self.effective_titles().instance?;
        let inst = self.instance(&id)?;
        if !inst.config.enabled
            || matches!(
                inst.state,
                InstanceState::NotInstalled | InstanceState::Off | InstanceState::Locked
            )
        {
            return None;
        }
        Some(id)
    }

    pub fn set_page_local(&mut self, page: PageId, backend: &dyn LeverBackend) {
        self.page = page;
        self.confirm = None;
        if page == PageId::General {
            self.drawer_place = backend.read_drawer_place();
        }
    }

    pub fn set_page(&mut self, page: PageId, backend: &dyn LeverBackend) {
        self.set_page_local(page, backend);
        if page == PageId::Threads && self.connected {
            self.preload_threads_data(backend);
            self.preload_title_models(backend);
        } else if page == PageId::Harnesses && self.connected {
            self.preload_selected_models(backend);
        }
    }

    pub fn preload_selected_models(&mut self, backend: &dyn LeverBackend) {
        let Some(id) = self.selected_models_fetch_target() else {
            return;
        };
        if let Ok(offer) = backend.models(&id, false, true) {
            self.offers.insert(id, offer);
        }
    }

    pub fn preload_threads_data(&mut self, backend: &dyn LeverBackend) {
        let Some((id, model)) = self.threads_fetch_target() else {
            return;
        };
        // Always fetch with include_hidden=true so Threads never overwrites and
        // drops hidden Models from Harnesses' offer cache.
        if let Ok(offer) = backend.models(&id, false, true) {
            self.offers.insert(id.clone(), offer);
        }
        if let Some(model) = model
            && let Ok(efforts) = backend.efforts(&id, &model)
        {
            self.efforts.insert((id, model), efforts);
        }
    }

    pub fn preload_title_models(&mut self, backend: &dyn LeverBackend) {
        let Some(id) = self.titles_fetch_target() else {
            return;
        };
        if let Ok(offer) = backend.models(&id, false, true) {
            self.offers.insert(id, offer);
        }
    }

    pub fn draft_is_dirty(&self) -> bool {
        let Some(draft) = self.draft.as_ref() else {
            return false;
        };
        let Some(base) = self
            .draft_base
            .as_ref()
            .or_else(|| self.selected_instance().map(|i| &i.config))
        else {
            return false;
        };
        draft.is_dirty_against(base)
    }

    pub fn discard_draft(&mut self) {
        self.reset_draft_from_selected();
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

    fn upsert_status(&mut self, updated: HarnessInstanceStatus, reset_draft: bool) {
        self.snapshot_seq = self.snapshot_seq.wrapping_add(1);
        let is_selected = self.selected_id.as_deref() == Some(updated.config.id.as_str());
        let was_dirty = is_selected && self.draft_is_dirty();
        if let Some(existing) = self.instances.iter_mut().find(|i| i.config.id == updated.config.id) {
            *existing = updated.clone();
        } else {
            self.instances.push(updated.clone());
        }
        if is_selected && (reset_draft || !was_dirty) {
            self.draft = Some(InstanceDraft::from_config(&updated.config));
            self.draft_base = Some(updated.config);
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
                self.upsert_status(status, false);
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
                self.snapshot_seq = self.snapshot_seq.wrapping_add(1);
                if let Some(inst) = self.instances.iter_mut().find(|i| i.config.id == id) {
                    inst.config.free_hosted_models = enabled;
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
        let (Some(draft), Some(latest)) = (self.draft.clone(), self.selected_instance().cloned()) else {
            return false;
        };
        let origin = self.draft_base.as_ref().unwrap_or(&latest.config);
        let next = draft.apply_diff_to(origin, &latest.config);
        self.refusal_error = None;
        match backend.update_instance(next) {
            Ok(updated) => {
                self.upsert_status(updated, true);
                self.notice = Some("Saved harness settings.".into());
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
    pub fn set_draft_accent_and_save(&mut self, hex: &str, backend: &dyn LeverBackend) -> bool {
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
                    d.accent = updated.config.accent.clone();
                }
                if let Some(b) = self.draft_base.as_mut() {
                    b.accent = updated.config.accent.clone();
                }
                self.upsert_status(updated, false);
                self.notice = Some("Saved accent colour.".into());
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
    pub fn add_env_var(&mut self, key: &str, value: String, backend: &dyn LeverBackend) -> bool {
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
                self.notice = Some(format!("Saved environment variable {key}."));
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
    pub fn remove_env_var(&mut self, key: &str, backend: &dyn LeverBackend) -> bool {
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
                self.notice = Some(format!("Removed environment variable {key}."));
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
    pub fn set_sensitive_env(&mut self, key: &str, value: SecretValue, backend: &dyn LeverBackend) -> bool {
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
                    b.sensitive_env = updated.config.sensitive_env.clone();
                }
                self.upsert_status(updated, false);
                self.notice = Some(format!("Saved sensitive variable {key} to the keyring."));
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
    pub fn remove_sensitive_env(&mut self, key: &str, backend: &dyn LeverBackend) -> bool {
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
                    b.sensitive_env = updated.config.sensitive_env.clone();
                }
                self.upsert_status(updated, false);
                self.notice = Some(format!("Removed sensitive variable {key} from the keyring."));
                true
            }
            Err(err) => {
                self.handle_backend_error(err);
                false
            }
        }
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
        let mut order: Vec<String> = self
            .resolved_models_for(instance_id)
            .into_iter()
            .map(|r| r.id)
            .collect();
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
                self.upsert_status(updated, false);
                true
            }
            Err(err) => {
                self.handle_backend_error(err);
                false
            }
        }
    }

    #[cfg(test)]
    pub fn refresh_models_for(&mut self, instance_id: &str, backend: &dyn LeverBackend) -> bool {
        if !self.require_connected() {
            return false;
        }
        self.refusal_error = None;
        let res = backend.models(instance_id, true, true);
        self.apply_models_result(instance_id, res, true)
    }

    pub fn apply_models_result(
        &mut self,
        instance_id: &str,
        res: Result<Offer, BackendError>,
        notify_on_ok: bool,
    ) -> bool {
        match res {
            Ok(offer) => {
                self.offers.insert(instance_id.to_string(), offer);
                if notify_on_ok {
                    self.notice = Some("Refreshed Models.".into());
                }
                true
            }
            Err(BackendError::Disconnected(msg)) => {
                // Watch stream owns `connected` liveness; a slow Models refresh
                // timeout must not falsely disable editing while Lever is up.
                if notify_on_ok {
                    self.refusal_error = Some(msg);
                }
                false
            }
            Err(err) => {
                if notify_on_ok {
                    self.handle_backend_error(err);
                }
                false
            }
        }
    }

    pub fn apply_efforts_result(&mut self, instance_id: &str, model: &str, res: Result<Vec<EffortInfo>, BackendError>) {
        if let Ok(levels) = res {
            self.efforts
                .insert((instance_id.to_string(), model.to_string()), levels);
        }
    }

    #[cfg(test)]
    pub fn begin_check_again(&mut self) -> Option<u64> {
        self.begin_check(false)
    }

    /// Starts a look. One the person asked for clears the error shown; a
    /// silent one leaves it, since it may say why the last act failed.
    fn begin_check(&mut self, silent: bool) -> Option<u64> {
        if !self.require_connected() || self.checking {
            return None;
        }
        self.checking = true;
        if !silent {
            self.refusal_error = None;
        }
        Some(self.snapshot_seq)
    }

    /// Starts a look at every instance. While another runs, the look is
    /// queued to follow it, and None is returned. Only silent looks are
    /// queued: Check again is disabled while a look runs.
    pub fn begin_look(&mut self, silent: bool) -> Option<u64> {
        if self.connected && self.checking {
            self.queued_look = true;
            return None;
        }
        self.begin_check(silent)
    }

    /// Whether a look was queued while another ran, once that one has ended.
    pub fn take_queued_look(&mut self) -> bool {
        !self.checking && std::mem::take(&mut self.queued_look)
    }

    pub fn apply_check_result(
        &mut self,
        start_seq: u64,
        res: Result<InstancesSnapshot, BackendError>,
        silent: bool,
    ) -> Option<SnapshotDiff> {
        self.checking = false;
        // Never let a late background check re-enable writes after the watcher
        // has already reported Lever disconnected.
        if !self.connected {
            return None;
        }
        match res {
            Ok(snapshot) => {
                // If a newer live `Watch` snapshot or local save arrived while
                // the probe was in flight, keep the newer state instead of
                // rolling it back.
                if self.snapshot_seq != start_seq {
                    if !silent {
                        self.notice = Some("Checked all harnesses.".into());
                    }
                    return None;
                }
                let diff = self.apply_snapshot(snapshot);
                if !silent {
                    self.notice = Some("Checked all harnesses.".into());
                }
                Some(diff)
            }
            Err(BackendError::Disconnected(msg)) => {
                // The dedicated watch socket owns `connected` liveness. A slow
                // probe timeout must not falsely disable edits while Lever is
                // still healthy; report the error without marking offline.
                if !silent {
                    self.refusal_error = Some(msg);
                }
                None
            }
            Err(err) => {
                if !silent {
                    self.handle_backend_error(err);
                }
                None
            }
        }
    }

    #[cfg(test)]
    pub fn check_again(&mut self, backend: &dyn LeverBackend) -> bool {
        let Some(seq) = self.begin_check_again() else {
            return false;
        };
        let res = backend.check_instances(None);
        let applied = self.apply_check_result(seq, res, false).is_some();
        if applied {
            self.preload_selected_models(backend);
        }
        applied
    }

    pub fn prepare_sign_in(&mut self, instance_id: &str) -> Option<(String, String)> {
        if !self.require_connected() {
            return None;
        }
        let inst = self.instance(instance_id)?;
        let kind = inst.config.kind;
        let name = inst.config.name.clone();
        if kind == HarnessKind::Acp {
            self.refusal_error = Some("Agent Client Protocol commands have no sign-in flow.".into());
            return None;
        }
        self.refusal_error = None;
        Some((instance_id.to_string(), name))
    }

    pub fn apply_sign_in_result(&mut self, name: &str, res: Result<(), BackendError>) -> bool {
        match res {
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

    #[cfg(test)]
    pub fn sign_in(&mut self, instance_id: &str, backend: &dyn LeverBackend) -> bool {
        let Some((id, name)) = self.prepare_sign_in(instance_id) else {
            return false;
        };
        let res = backend.launch_sign_in(&id);
        self.apply_sign_in_result(&name, res)
    }

    /// Starts an Install: returns the recipe whose `vendor-apps show` gives
    /// the origin the confirm names. None while another install runs, or
    /// when the instance has nothing to install.
    pub fn request_install(&mut self, instance_id: &str) -> Option<String> {
        if !self.require_connected() || self.install.is_some() || self.install_lookup || self.confirm.is_some() {
            return None;
        }
        let inst = self.instance(instance_id)?;
        if !can_install(inst) {
            return None;
        }
        let recipe = install_recipe_for(&inst.config)?;
        self.refusal_error = None;
        self.install_lookup = true;
        Some(recipe.to_string())
    }

    /// Whether Install waits on `vendor-apps show`.
    pub fn install_lookup_pending(&self) -> bool {
        self.install_lookup
    }

    /// What an instance's row says of it: its state, or that it installs.
    pub fn instance_label(&self, instance_id: &str) -> String {
        if self.install.as_ref().is_some_and(|run| run.id == instance_id) {
            return "Installing…".into();
        }
        self.instance(instance_id).map(state_label).unwrap_or_default()
    }

    /// Asks the person to confirm an install, naming where it downloads
    /// from, once `vendor-apps show` has said.
    pub fn apply_install_details(&mut self, instance_id: &str, res: Result<VendorAppDetails, BackendError>) {
        self.install_lookup = false;
        // The answer may come late: ask nothing over another question, once
        // Lever is gone, or once there is nothing left to install.
        let shown = self.page == PageId::Harnesses
            && self.add_wizard.is_none()
            && self.selected_id.as_deref() == Some(instance_id);
        if self.confirm.is_some() || self.install.is_some() || !self.connected || !shown {
            return;
        }
        let Some(inst) = self.instance(instance_id).filter(|inst| can_install(inst)) else {
            return;
        };
        let name = inst.config.name.clone();
        match res {
            Ok(details) => {
                let origin = details.origin.unwrap_or_else(|| match details.recipe_path.as_deref() {
                    Some(path) => format!("the address in {path}"),
                    None => format!("the address in the {} recipe", details.name),
                });
                self.confirm = Some(PendingConfirm::Install {
                    id: instance_id.to_string(),
                    name,
                    recipe: details.name,
                    origin,
                    // Root acts for removing ask nothing at install.
                    needs_root: !details.root_packages.is_empty() || !details.root_install.is_empty(),
                });
            }
            Err(err) => {
                self.refusal_error = Some(format!("Could not read the recipe for {name}: {}", err.message()));
            }
        }
    }

    /// Takes a chunk of the install's output, keeping its latest whole line.
    pub fn apply_install_output(&mut self, chunk: &str) {
        let Some(run) = self.install.as_mut() else {
            return;
        };
        run.partial.push_str(chunk);
        let Some(end) = run.partial.rfind(['\n', '\r']) else {
            return;
        };
        let rest = run.partial.split_off(end + 1);
        if let Some(line) = run.partial.split(['\n', '\r']).map(str::trim).rfind(|l| !l.is_empty()) {
            run.latest = Some(line.to_string());
        }
        run.partial = rest;
    }

    /// Ends the install. A failure says what went wrong and switches
    /// nothing on. A finished install switches the instance on. Returns
    /// whether Lever is then to look at every instance again.
    pub fn apply_install_result(&mut self, res: Result<(), BackendError>, backend: &dyn LeverBackend) -> bool {
        let Some(run) = self.install.take() else {
            return false;
        };
        if matches!(self.confirm, Some(PendingConfirm::StopInstallClose { .. })) {
            self.confirm = None;
        }
        let name = run.name;
        if let Err(err) = res {
            self.refusal_error = Some(format!("{name} was not installed: {}", err.message()));
            // A failed install rolls back what it placed, which a look made
            // meanwhile may have seen.
            return self.connected;
        }
        if !self.connected {
            self.notice = Some(format!(
                "Installed {name}. Lever is not running, so it was not switched on."
            ));
            return false;
        }
        let Some(current) = self.instance(&run.id).cloned() else {
            // Removed meanwhile: another instance may still run the program.
            self.notice = Some(format!("Installed {name}."));
            return true;
        };
        if current.config.enabled {
            self.notice = Some(format!("Installed {name}."));
            return true;
        }
        let mut next = current.config;
        next.enabled = true;
        match backend.update_instance(next) {
            Ok(status) => self.upsert_status(status, false),
            Err(err) => {
                self.handle_backend_error(err);
                self.notice = Some(format!("Installed {name}, but could not switch it on."));
                return self.connected;
            }
        }
        self.notice = Some(format!("Installed {name} and switched it on."));
        true
    }

    pub fn start_add_wizard(&mut self) {
        if !self.connected {
            return;
        }
        self.confirm = None;
        self.refusal_error = None;
        self.add_wizard = Some(AddHarnessWizard::new());
    }

    /// Starts the Add harness wizard, or prompts to discard unsaved edits on
    /// the selected harness first.
    pub fn request_start_add_wizard(&mut self) -> bool {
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
        let Some(confirm) = self.confirm.take() else {
            return false;
        };
        match confirm {
            PendingConfirm::DiscardUnsavedClose => {
                self.discard_draft();
                true
            }
            PendingConfirm::StopInstallClose { .. } => true,
            PendingConfirm::DiscardUnsavedSwitch { target_id, .. } => {
                if self.instances.iter().any(|i| i.config.id == target_id) {
                    self.selected_id = Some(target_id);
                    self.reset_draft_from_selected();
                    self.add_wizard = None;
                    self.refusal_error = None;
                    true
                } else {
                    false
                }
            }
            PendingConfirm::DiscardUnsavedAdd => {
                self.discard_draft();
                self.start_add_wizard();
                true
            }
            PendingConfirm::RemoveInstance { id, name } => {
                if !self.require_connected() {
                    return false;
                }
                self.refusal_error = None;
                match backend.remove_instance(&id) {
                    Ok(()) => {
                        self.snapshot_seq = self.snapshot_seq.wrapping_add(1);
                        self.instances.retain(|i| i.config.id != id);
                        self.offers.remove(&id);
                        if self.new_thread.instance.as_deref() == Some(id.as_str()) {
                            self.new_thread.instance = None;
                            self.new_thread.model = None;
                            self.new_thread.effort = None;
                        }
                        if self.titles.instance.as_deref() == Some(id.as_str()) {
                            self.titles = TitleModel::default();
                        }
                        if self.selected_id.as_deref() == Some(id.as_str()) {
                            self.selected_id = self.instances.first().map(|i| i.config.id.clone());
                            self.reset_draft_from_selected();
                        }
                        self.notice = Some(format!("Removed harness '{name}'."));
                        true
                    }
                    Err(err) => {
                        self.handle_backend_error(err);
                        false
                    }
                }
            }
            PendingConfirm::Install { id, name, recipe, .. } => {
                // Lever may have looked again since the confirm opened.
                let still_needed = self.instance(&id).is_some_and(can_install);
                if !self.require_connected() || self.install.is_some() {
                    return false;
                }
                if !still_needed {
                    self.notice = Some(format!("{name} is already installed."));
                    return false;
                }
                self.refusal_error = None;
                self.notice = None;
                self.install = Some(InstallRun {
                    id,
                    name,
                    recipe,
                    latest: None,
                    partial: String::new(),
                });
                true
            }
            PendingConfirm::ResetInstance { id, name } => {
                if !self.require_connected() {
                    return false;
                }
                self.refusal_error = None;
                match backend.reset_instance(&id) {
                    Ok(reset) => {
                        self.offers.remove(&id);
                        self.upsert_status(reset, true);
                        self.notice = Some(format!("Reset '{name}' to its default settings."));
                        true
                    }
                    Err(err) => {
                        self.handle_backend_error(err);
                        false
                    }
                }
            }
        }
    }

    pub fn set_new_thread_instance(&mut self, instance: Option<String>, backend: &dyn LeverBackend) -> bool {
        if !self.require_connected() {
            return false;
        }
        let mut next = self.new_thread.clone();
        if next.instance != instance {
            next.instance = instance;
            next.model = None;
            next.effort = None;
        }
        self.save_new_thread(next, backend)
    }

    pub fn set_new_thread_model(&mut self, model: Option<String>, backend: &dyn LeverBackend) -> bool {
        if !self.require_connected() {
            return false;
        }
        let mut next = self.new_thread.clone();
        if next.model != model {
            next.model = model;
            next.effort = None;
        }
        self.save_new_thread(next, backend)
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
                self.snapshot_seq = self.snapshot_seq.wrapping_add(1);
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

    /// Picks the harness instance that writes thread titles. `None` is the
    /// thread's own harness, which clears the Model too, as does a different
    /// instance.
    pub fn set_titles_instance(&mut self, instance: Option<String>, backend: &dyn LeverBackend) -> bool {
        if !self.require_connected() {
            return false;
        }
        let mut next = self.effective_titles();
        if instance.is_none() || next.instance != instance {
            next.instance = instance;
            next.model = None;
        }
        self.save_titles(next, backend)
    }

    /// Picks the Model that writes thread titles on the chosen instance.
    /// `None` leaves the choice to Lever. Lever takes a Model only with an
    /// instance, so with the thread's own harness chosen this sends nothing.
    pub fn set_titles_model(&mut self, model: Option<String>, backend: &dyn LeverBackend) -> bool {
        if !self.require_connected() {
            return false;
        }
        let mut next = self.effective_titles();
        if next.instance.is_none() {
            return false;
        }
        next.model = model;
        self.save_titles(next, backend)
    }

    fn save_titles(&mut self, next: TitleModel, backend: &dyn LeverBackend) -> bool {
        self.refusal_error = None;
        match backend.set_title_model(next) {
            Ok(saved) => {
                self.snapshot_seq = self.snapshot_seq.wrapping_add(1);
                self.titles = saved;
                self.notice = Some("Saved thread title settings.".into());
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
    /// if unsaved edits exist on Harnesses, asks before discarding; otherwise
    /// returns `true` to close the window.
    pub fn handle_escape(&mut self) -> bool {
        if self.confirm.is_some() {
            self.confirm = None;
            return false;
        }
        if self.add_wizard.is_some() {
            self.add_wizard = None;
            return false;
        }
        self.request_close()
    }

    /// Whether closing now drops edits: unsaved edits Lever could still
    /// take. Read as the close confirm shows, so edits made after it asked
    /// count too.
    pub fn close_discards_edits(&self) -> bool {
        self.connected && self.draft_is_dirty()
    }

    /// Requests closing the window. While an install runs it asks first,
    /// since closing stops it. Otherwise it asks when there are unsaved
    /// draft edits while connected (DESIGN.md unsaved-close pattern). When
    /// disconnected from Lever, edits cannot be saved, so closing discards
    /// them without blocking the window from closing.
    pub fn request_close(&mut self) -> bool {
        if let Some(run) = self.install.as_ref() {
            self.confirm = Some(PendingConfirm::StopInstallClose { name: run.name.clone() });
            return false;
        }
        if self.connected && self.draft_is_dirty() {
            self.confirm = Some(PendingConfirm::DiscardUnsavedClose);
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
        InstanceState::Off if !status.installed => "Off, not installed".into(),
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

    /// What Lever's look says of an instance: off when switched off, not
    /// installed with no program, and otherwise as last seen.
    fn look(slot: &mut HarnessInstanceStatus) {
        slot.state = if !slot.config.enabled {
            InstanceState::Off
        } else if !slot.installed {
            InstanceState::NotInstalled
        } else if matches!(slot.state, InstanceState::Off | InstanceState::NotInstalled) {
            InstanceState::NotSignedIn
        } else {
            slot.state
        };
    }

    /// What `vendor-apps show` says of the Claude Code recipe CrowbarOS ships.
    fn recipe_details(recipe: &str) -> VendorAppDetails {
        VendorAppDetails {
            name: recipe.to_string(),
            description: "Claude Code, Anthropic's coding agent for the terminal".into(),
            format: Some("binary".into()),
            updates_itself: Some(true),
            needs_root: false,
            source: "shipped".into(),
            replaces_shipped: false,
            recipe_path: Some(format!("/usr/share/crowbaros/recipes/{recipe}.toml")),
            toml: None,
            origin: Some("https://downloads.claude.ai/claude-code-releases".into()),
            installed: false,
            version: None,
            version_error: None,
            installed_path: None,
            links: BTreeMap::new(),
            creates: vec![],
            root_packages: vec![],
            root_install: vec![],
            root_remove: vec![],
        }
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
        titles_sent: Vec<TitleModel>,
        next_refusal: Option<(String, String)>,
        details_asked: Vec<String>,
        installs: Vec<String>,
        install_output: Vec<String>,
        keyring_locked: bool,
        secrets: BTreeMap<(String, String), String>,
        install_failure: Option<String>,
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
                                installed: true,
                                state: InstanceState::SignedIn,
                                version: Some("2.1.0".into()),
                                signed_in_as: Some("person@example.org".into()),
                                state_detail: None,
                                sensitive_env_set: vec![],
                                keyring_locked: false,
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
                                installed: false,
                                state: InstanceState::Off,
                                version: None,
                                signed_in_as: None,
                                state_detail: None,
                                sensitive_env_set: vec![],
                                keyring_locked: false,
                            },
                        ],
                        new_thread: NewThreadStart::default(),
                        last_pick: LastPick::default(),
                        titles: TitleModel::default(),
                        settings_path: Some("/home/person/.config/crowbaros/lever.json".into()),
                        settings_error: None,
                    },
                    offers,
                    efforts,
                    drawer: DrawerPlace::default(),
                    sign_ins: vec![],
                    checks: 0,
                    writes: 0,
                    titles_sent: vec![],
                    next_refusal: None,
                    details_asked: vec![],
                    installs: vec![],
                    install_output: vec![],
                    keyring_locked: false,
                    secrets: BTreeMap::new(),
                    install_failure: None,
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
            for slot in &mut inner.snapshot.instances {
                look(slot);
            }
            Ok(inner.snapshot.clone())
        }

        fn add_instance(
            &self,
            instance: HarnessInstanceConfig,
            secrets: BTreeMap<String, SecretValue>,
        ) -> Result<HarnessInstanceStatus, BackendError> {
            let mut inner = self.inner.lock().unwrap();
            Self::take_refusal(&mut inner)?;
            if !secrets.is_empty() && inner.keyring_locked {
                return Err(BackendError::Refused {
                    code: "locked".into(),
                    message: "Keyring is locked. Unlock the desktop to use this harness.".into(),
                });
            }
            if inner.snapshot.instances.iter().any(|i| i.config.id == instance.id) {
                return Err(BackendError::Refused {
                    code: "already-exists".into(),
                    message: format!("A harness instance with ID '{}' already exists.", instance.id),
                });
            }
            inner.writes += 1;
            let mut sensitive_env_set = Vec::new();
            for (k, v) in secrets {
                inner
                    .secrets
                    .insert((instance.id.clone(), k.clone()), v.as_str().to_string());
                sensitive_env_set.push(k);
            }
            let status = HarnessInstanceStatus {
                state: match instance.kind {
                    HarnessKind::Acp => InstanceState::Ready,
                    _ => InstanceState::NotSignedIn,
                },
                config: instance,
                builtin: false,
                installed: true,
                version: None,
                signed_in_as: None,
                state_detail: None,
                sensitive_env_set,
                keyring_locked: false,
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
            look(slot);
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
            if !inner.snapshot.instances[pos].config.sensitive_env.is_empty() && inner.keyring_locked {
                return Err(BackendError::Refused {
                    code: "locked".into(),
                    message: "Keyring is locked. Unlock the desktop to use this harness.".into(),
                });
            }
            inner.writes += 1;
            inner.secrets.retain(|(inst, _), _| inst != id);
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
            slot.config.sensitive_env.clear();
            slot.sensitive_env_set.clear();
            slot.keyring_locked = false;
            let out = slot.clone();
            inner.secrets.retain(|(inst, _), _| inst != id);
            Ok(out)
        }

        fn set_instance_secret(
            &self,
            instance: &str,
            name: &str,
            value: SecretValue,
        ) -> Result<HarnessInstanceStatus, BackendError> {
            let mut inner = self.inner.lock().unwrap();
            Self::take_refusal(&mut inner)?;
            if inner.keyring_locked {
                return Err(BackendError::Refused {
                    code: "locked".into(),
                    message: "Keyring is locked. Unlock the desktop to use this harness.".into(),
                });
            }
            let Some(pos) = inner.snapshot.instances.iter().position(|i| i.config.id == instance) else {
                return Err(BackendError::Refused {
                    code: "no-instance".into(),
                    message: format!("There is no harness instance '{instance}'."),
                });
            };
            inner.writes += 1;
            inner
                .secrets
                .insert((instance.to_string(), name.to_string()), value.as_str().to_string());
            let slot = &mut inner.snapshot.instances[pos];
            slot.config.env.remove(name);
            if !slot.config.sensitive_env.iter().any(|k| k == name) {
                slot.config.sensitive_env.push(name.to_string());
            }
            if !slot.sensitive_env_set.iter().any(|k| k == name) {
                slot.sensitive_env_set.push(name.to_string());
            }
            slot.keyring_locked = false;
            Ok(slot.clone())
        }

        fn remove_instance_secret(&self, instance: &str, name: &str) -> Result<HarnessInstanceStatus, BackendError> {
            let mut inner = self.inner.lock().unwrap();
            Self::take_refusal(&mut inner)?;
            if inner.keyring_locked {
                return Err(BackendError::Refused {
                    code: "locked".into(),
                    message: "Keyring is locked. Unlock the desktop to use this harness.".into(),
                });
            }
            let Some(pos) = inner.snapshot.instances.iter().position(|i| i.config.id == instance) else {
                return Err(BackendError::Refused {
                    code: "no-instance".into(),
                    message: format!("There is no harness instance '{instance}'."),
                });
            };
            inner.writes += 1;
            inner.secrets.remove(&(instance.to_string(), name.to_string()));
            let slot = &mut inner.snapshot.instances[pos];
            slot.config.sensitive_env.retain(|k| k != name);
            slot.sensitive_env_set.retain(|k| k != name);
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

        fn set_title_model(&self, titles: TitleModel) -> Result<TitleModel, BackendError> {
            let mut inner = self.inner.lock().unwrap();
            Self::take_refusal(&mut inner)?;
            inner.titles_sent.push(titles.clone());
            match titles.instance.as_deref() {
                None if titles.model.is_some() => {
                    return Err(BackendError::Refused {
                        code: "invalid-request".into(),
                        message: "A Model for titles needs a harness instance.".into(),
                    });
                }
                Some(id) if !inner.snapshot.instances.iter().any(|i| i.config.id == id) => {
                    return Err(BackendError::Refused {
                        code: "no-instance".into(),
                        message: format!("There is no harness instance '{id}'."),
                    });
                }
                _ => {}
            }
            inner.writes += 1;
            inner.snapshot.titles = titles.clone();
            Ok(titles)
        }

        fn launch_sign_in(&self, instance_id: &str) -> Result<(), BackendError> {
            let mut inner = self.inner.lock().unwrap();
            Self::take_refusal(&mut inner)?;
            inner.sign_ins.push(instance_id.to_string());
            Ok(())
        }

        fn vendor_app(&self, recipe: &str) -> Result<VendorAppDetails, BackendError> {
            let mut inner = self.inner.lock().unwrap();
            inner.details_asked.push(recipe.to_string());
            if let Some((code, message)) = inner.next_refusal.take() {
                return Err(BackendError::Refused { code, message });
            }
            Ok(recipe_details(recipe))
        }

        fn install_vendor_app(&self, recipe: &str, on_output: &mut dyn FnMut(&str)) -> Result<(), BackendError> {
            let mut inner = self.inner.lock().unwrap();
            inner.installs.push(recipe.to_string());
            for chunk in &inner.install_output {
                on_output(chunk);
            }
            if let Some(message) = inner.install_failure.take() {
                return Err(BackendError::Refused {
                    code: "unavailable".into(),
                    message,
                });
            }
            // The program is now on disk; Lever sees it at its next look.
            if let Some(slot) = inner
                .snapshot
                .instances
                .iter_mut()
                .find(|i| i.config.id == "claude-code")
            {
                slot.installed = true;
            }
            Ok(())
        }

        fn read_drawer_place(&self) -> DrawerPlace {
            self.inner.lock().unwrap().drawer
        }

        fn write_drawer_place(&self, place: DrawerPlace) -> Result<(), BackendError> {
            let mut inner = self.inner.lock().unwrap();
            Self::take_refusal(&mut inner)?;
            inner.writes += 1;
            inner.drawer = place;
            Ok(())
        }
    }

    fn install_failing(backend: &FakeBackend, message: &str) {
        let mut inner = backend.inner.lock().unwrap();
        inner.install_output = vec!["Fetching the latest release\n".into()];
        inner.install_failure = Some(message.into());
    }

    /// Runs the confirmed install as the window does, on this thread.
    fn run_install(state: &mut LeverSettingsState, backend: &FakeBackend) -> bool {
        let recipe = state.install.as_ref().expect("an install is running").recipe.clone();
        let mut chunks = Vec::new();
        let res = backend.install_vendor_app(&recipe, &mut |chunk| chunks.push(chunk.to_string()));
        for chunk in chunks {
            state.apply_install_output(&chunk);
        }
        state.apply_install_result(res, backend)
    }

    #[test]
    fn install_shows_where_the_download_comes_from_and_a_refused_confirm_installs_nothing() {
        let backend = FakeBackend::with_defaults();
        let mut state = LeverSettingsState::new(PageId::Harnesses);
        state.load_initial(&backend);
        assert!(state.select_instance_local("claude-code"));

        assert!(can_install(state.instance("claude-code").unwrap()));
        assert_eq!(
            state_label(state.instance("claude-code").unwrap()),
            "Off, not installed"
        );
        assert!(
            !can_install(state.instance("opencode").unwrap()),
            "OpenCode comes with Base"
        );

        let recipe = state
            .request_install("claude-code")
            .expect("Install asks for the recipe");
        assert_eq!(recipe, "claude-code");
        let details = backend.vendor_app(&recipe);
        state.apply_install_details("claude-code", details);
        assert_eq!(
            state.confirm,
            Some(PendingConfirm::Install {
                id: "claude-code".into(),
                name: "Claude Code".into(),
                recipe: "claude-code".into(),
                origin: "https://downloads.claude.ai/claude-code-releases".into(),
                needs_root: false,
            })
        );

        state.cancel_confirm();
        assert_eq!(state.confirm, None);
        assert_eq!(state.install, None);

        // Escape refuses the confirm too.
        let recipe = state.request_install("claude-code").unwrap();
        state.apply_install_details("claude-code", backend.vendor_app(&recipe));
        assert!(!state.handle_escape(), "Escape closes the confirm, not the window");
        assert_eq!(state.confirm, None);

        let inner = backend.inner.lock().unwrap();
        assert!(inner.installs.is_empty(), "nothing was installed");
        assert_eq!(inner.writes, 0, "nothing was switched on");
        drop(inner);
        assert!(!state.instance("claude-code").unwrap().config.enabled);
    }

    #[test]
    fn a_failed_download_says_what_went_wrong_and_switches_nothing_on() {
        let backend = FakeBackend::with_defaults();
        let mut state = LeverSettingsState::new(PageId::Harnesses);
        state.load_initial(&backend);
        assert!(state.select_instance_local("claude-code"));
        install_failing(
            &backend,
            "https://downloads.claude.ai/claude-code-releases/latest answered with HTTP status 503",
        );

        let recipe = state.request_install("claude-code").unwrap();
        state.apply_install_details("claude-code", backend.vendor_app(&recipe));
        assert!(state.execute_confirm(&backend));
        let running = state.install.clone().expect("the install shows as going on");
        assert_eq!(running.id, "claude-code");
        assert!(state.request_install("claude-code").is_none(), "one install at a time");

        assert!(
            run_install(&mut state, &backend),
            "Lever looks again: a rolled-back install may have taken the program away"
        );
        assert_eq!(state.install, None);
        let seq = state.begin_look(true).unwrap();
        state.apply_check_result(seq, backend.check_instances(None), true);
        let error = state.refusal_error.clone().expect("the window says what went wrong");
        assert!(error.contains("Claude Code was not installed"), "{error}");
        assert!(error.contains("HTTP status 503"), "{error}");

        let inner = backend.inner.lock().unwrap();
        assert_eq!(inner.installs, vec!["claude-code"]);
        assert_eq!(inner.writes, 0, "a failed install switches nothing on");
        drop(inner);
        let cc = state.instance("claude-code").unwrap();
        assert!(!cc.config.enabled);
        assert!(can_install(cc), "Install is offered again");
    }

    #[test]
    fn a_finished_install_switches_the_instance_on_and_looks_again_so_it_offers_sign_in() {
        let backend = FakeBackend::with_defaults();
        let mut state = LeverSettingsState::new(PageId::Harnesses);
        state.load_initial(&backend);
        assert!(state.select_instance_local("claude-code"));
        backend.inner.lock().unwrap().install_output = vec![
            "Fetching Claude Code 2.1.340\n".into(),
            "Checked its SHA-256\nInstalled".into(),
        ];

        let recipe = state.request_install("claude-code").unwrap();
        state.apply_install_details("claude-code", backend.vendor_app(&recipe));
        assert!(state.execute_confirm(&backend));
        assert!(
            run_install(&mut state, &backend),
            "a finished install asks Lever to look again"
        );
        assert_eq!(state.install, None);
        assert_eq!(state.refusal_error, None);

        let seq = state.begin_look(true).unwrap();
        let looked = backend.check_instances(None);
        state.apply_check_result(seq, looked, true);

        let cc = state.instance("claude-code").unwrap();
        assert!(cc.config.enabled, "installing it switches it on");
        assert!(cc.installed);
        assert_eq!(cc.state, InstanceState::NotSignedIn);
        assert!(!can_install(cc));
        assert!(can_sign_in(cc), "the row shows Sign in");
        assert_eq!(backend.inner.lock().unwrap().checks, 1);
        assert!(
            state
                .notice
                .as_deref()
                .is_some_and(|n| n.contains("Installed Claude Code"))
        );
    }

    #[test]
    fn install_is_offered_only_where_the_recipe_puts_the_program() {
        let backend = FakeBackend::with_defaults();
        let mut state = LeverSettingsState::new(PageId::Harnesses);
        state.load_initial(&backend);
        let builtin = state.instance("claude-code").unwrap().clone();

        let mut work = builtin.clone();
        work.config.id = "claude-work".into();
        work.builtin = false;
        assert!(
            can_install(&work),
            "a second Claude Code on the recipe's program can install it"
        );

        work.config.program = "/opt/claude/bin/claude".into();
        assert!(
            !can_install(&work),
            "the recipe installs to ~/.local/bin/claude, so it cannot fill another path"
        );
    }

    #[test]
    fn closing_while_an_install_runs_asks_first() {
        let backend = FakeBackend::with_defaults();
        let mut state = LeverSettingsState::new(PageId::Harnesses);
        state.load_initial(&backend);
        assert!(state.select_instance_local("claude-code"));
        let recipe = state.request_install("claude-code").unwrap();
        state.apply_install_details("claude-code", backend.vendor_app(&recipe));
        assert!(state.execute_confirm(&backend));

        assert!(!state.request_close(), "the window stays while the install runs");
        assert_eq!(
            state.confirm,
            Some(PendingConfirm::StopInstallClose {
                name: "Claude Code".into()
            })
        );
        assert!(!state.handle_escape(), "Escape keeps installing");
        assert_eq!(state.confirm, None);
        assert!(state.install.is_some());

        assert!(!state.handle_escape(), "Escape asks too");
        assert!(state.execute_confirm(&backend), "Stop & close closes the window");
    }

    #[test]
    fn the_confirm_says_when_a_recipe_asks_for_root() {
        let backend = FakeBackend::with_defaults();
        let mut state = LeverSettingsState::new(PageId::Harnesses);
        state.load_initial(&backend);
        assert!(state.select_instance_local("claude-code"));
        let recipe = state.request_install("claude-code").unwrap();

        let mut details = backend.vendor_app(&recipe).unwrap();
        assert!(!details.needs_root, "the shipped recipe raises no ask");
        // Root acts only for removing ask nothing at install.
        details.needs_root = true;
        details.root_remove = vec![serde_json::from_value(serde_json::json!({"argv": ["true"]})).unwrap()];
        state.apply_install_details("claude-code", Ok(details.clone()));
        assert!(matches!(
            state.confirm,
            Some(PendingConfirm::Install { needs_root: false, .. })
        ));
        state.cancel_confirm();
        let recipe = state.request_install("claude-code").unwrap();
        assert_eq!(recipe, "claude-code");
        details.root_packages = vec!["git".into()];
        details.origin = None;
        state.apply_install_details("claude-code", Ok(details));
        assert_eq!(
            state.confirm,
            Some(PendingConfirm::Install {
                id: "claude-code".into(),
                name: "Claude Code".into(),
                recipe: "claude-code".into(),
                origin: "the address in /usr/share/crowbaros/recipes/claude-code.toml".into(),
                needs_root: true,
            })
        );
    }

    #[test]
    fn a_look_asked_for_while_one_runs_follows_it() {
        let backend = FakeBackend::with_defaults();
        let mut state = LeverSettingsState::new(PageId::Harnesses);
        state.load_initial(&backend);
        assert!(state.select_instance_local("claude-code"));
        let first = state.begin_check_again().unwrap();
        assert_eq!(state.begin_look(true), None, "one look at a time");
        state.apply_check_result(first, backend.check_instances(None), true);
        assert!(state.take_queued_look(), "the look asked for meanwhile runs next");
        assert!(!state.take_queued_look());
    }

    fn start_install(state: &mut LeverSettingsState, backend: &FakeBackend) {
        state.select_instance_local("claude-code");
        let recipe = state.request_install("claude-code").unwrap();
        state.apply_install_details("claude-code", backend.vendor_app(&recipe));
        assert!(state.execute_confirm(backend));
    }

    #[test]
    fn stop_and_close_names_unsaved_edits_it_would_discard() {
        let backend = FakeBackend::with_defaults();
        let mut state = LeverSettingsState::new(PageId::Harnesses);
        state.load_initial(&backend);
        start_install(&mut state, &backend);
        state.draft.as_mut().unwrap().name = "Renamed OpenCode".into();

        assert!(!state.request_close());
        assert_eq!(
            state.confirm,
            Some(PendingConfirm::StopInstallClose {
                name: "Claude Code".into()
            })
        );
        assert!(state.close_discards_edits());
    }

    #[test]
    fn the_close_confirm_goes_when_the_install_ends() {
        let backend = FakeBackend::with_defaults();
        let mut state = LeverSettingsState::new(PageId::Harnesses);
        state.load_initial(&backend);
        start_install(&mut state, &backend);
        assert!(!state.request_close());
        assert!(matches!(state.confirm, Some(PendingConfirm::StopInstallClose { .. })));

        assert!(run_install(&mut state, &backend));
        assert_eq!(state.confirm, None, "nothing is left to stop");
    }

    #[test]
    fn a_late_recipe_lookup_replaces_no_other_confirm() {
        let backend = FakeBackend::with_defaults();
        let mut state = LeverSettingsState::new(PageId::Harnesses);
        state.load_initial(&backend);
        assert!(state.select_instance_local("claude-code"));
        let recipe = state.request_install("claude-code").unwrap();
        assert!(state.install_lookup_pending(), "Install waits for the lookup");
        assert_eq!(
            state.request_install("claude-code"),
            None,
            "a second press asks nothing"
        );

        // The person asks to close before the lookup returns.
        state.draft.as_mut().unwrap().name = "Renamed OpenCode".into();
        assert!(!state.request_close());
        state.apply_install_details("claude-code", backend.vendor_app(&recipe));
        assert_eq!(state.confirm, Some(PendingConfirm::DiscardUnsavedClose));
        assert!(!state.install_lookup_pending());

        // A lookup that returns after the program was found asks nothing either.
        state.cancel_confirm();
        let recipe = state.request_install("claude-code").unwrap();
        state
            .instances
            .iter_mut()
            .find(|i| i.config.id == "claude-code")
            .unwrap()
            .installed = true;
        state.apply_install_details("claude-code", backend.vendor_app(&recipe));
        assert_eq!(state.confirm, None);
    }

    #[test]
    fn install_output_splits_carriage_returns_into_lines() {
        let mut state = LeverSettingsState::new(PageId::Harnesses);
        state.install = Some(InstallRun {
            id: "claude-code".into(),
            name: "Claude Code".into(),
            recipe: "claude-code".into(),
            latest: None,
            partial: String::new(),
        });
        state.apply_install_output("Downloading 10%\rDownloading 50%\rDownloading 100%\r");
        assert_eq!(
            state.install.as_ref().unwrap().latest.as_deref(),
            Some("Downloading 100%")
        );
    }

    #[test]
    fn an_instance_already_on_is_not_said_to_be_switched_on() {
        let backend = FakeBackend::with_defaults();
        let mut state = LeverSettingsState::new(PageId::Harnesses);
        state.load_initial(&backend);
        assert!(state.toggle_instance_enabled("claude-code", true, &backend));
        assert_eq!(
            state.instance("claude-code").unwrap().state,
            InstanceState::NotInstalled
        );
        let writes = backend.inner.lock().unwrap().writes;

        start_install(&mut state, &backend);
        assert!(run_install(&mut state, &backend));
        assert_eq!(state.notice.as_deref(), Some("Installed Claude Code."));
        assert_eq!(backend.inner.lock().unwrap().writes, writes, "nothing to switch on");
    }

    #[test]
    fn the_list_row_says_an_install_is_going_on() {
        let backend = FakeBackend::with_defaults();
        let mut state = LeverSettingsState::new(PageId::Harnesses);
        state.load_initial(&backend);
        assert_eq!(state.instance_label("claude-code"), "Off, not installed");
        start_install(&mut state, &backend);
        assert_eq!(state.instance_label("claude-code"), "Installing…");
        assert_eq!(state.instance_label("opencode"), "Signed in as person@example.org");
    }

    #[test]
    fn a_failed_switch_on_keeps_its_reason_through_the_look_after() {
        let backend = FakeBackend::with_defaults();
        let mut state = LeverSettingsState::new(PageId::Harnesses);
        state.load_initial(&backend);
        start_install(&mut state, &backend);
        backend.refuse_next("storage-error", "Could not write lever.json: disk full");

        assert!(
            run_install(&mut state, &backend),
            "Lever still looks at what was installed"
        );
        let seq = state.begin_look(true).unwrap();
        state.apply_check_result(seq, backend.check_instances(None), true);
        assert_eq!(
            state.refusal_error.as_deref(),
            Some("Could not write lever.json: disk full"),
            "the silent look keeps why it was not switched on"
        );
        assert_eq!(
            state.notice.as_deref(),
            Some("Installed Claude Code, but could not switch it on.")
        );
    }

    #[test]
    fn an_open_install_confirm_runs_nothing_once_there_is_nothing_to_install() {
        let backend = FakeBackend::with_defaults();
        let mut state = LeverSettingsState::new(PageId::Harnesses);
        state.load_initial(&backend);
        assert!(state.select_instance_local("claude-code"));
        let recipe = state.request_install("claude-code").unwrap();
        state.apply_install_details("claude-code", backend.vendor_app(&recipe));
        assert!(matches!(state.confirm, Some(PendingConfirm::Install { .. })));

        // Installed at a terminal, and seen at the next look.
        state
            .instances
            .iter_mut()
            .find(|i| i.config.id == "claude-code")
            .unwrap()
            .installed = true;
        assert!(!state.execute_confirm(&backend));
        assert_eq!(state.install, None);
        assert_eq!(state.notice.as_deref(), Some("Claude Code is already installed."));
        assert!(backend.inner.lock().unwrap().installs.is_empty());
    }

    #[test]
    fn stop_and_close_names_edits_made_after_it_asked() {
        let backend = FakeBackend::with_defaults();
        let mut state = LeverSettingsState::new(PageId::Harnesses);
        state.load_initial(&backend);
        start_install(&mut state, &backend);
        assert!(!state.request_close());
        assert!(!state.close_discards_edits());
        state.draft.as_mut().unwrap().name = "Renamed OpenCode".into();
        assert!(state.close_discards_edits());
    }

    #[test]
    fn a_recipe_lookup_that_returns_after_the_person_moved_on_asks_nothing() {
        let backend = FakeBackend::with_defaults();
        let mut state = LeverSettingsState::new(PageId::Harnesses);
        state.load_initial(&backend);
        assert!(state.select_instance_local("claude-code"));
        let recipe = state.request_install("claude-code").unwrap();
        state.set_page_local(PageId::Threads, &backend);
        state.apply_install_details("claude-code", backend.vendor_app(&recipe));
        assert_eq!(state.confirm, None);
    }

    #[test]
    fn a_disconnect_drops_a_queued_look() {
        let backend = FakeBackend::with_defaults();
        let mut state = LeverSettingsState::new(PageId::Harnesses);
        state.load_initial(&backend);
        state.begin_check_again().unwrap();
        assert_eq!(state.begin_look(true), None);
        state.apply_disconnected("Lever stopped.".into());
        assert!(!state.take_queued_look());
    }

    #[test]
    fn a_recipe_lookup_that_returns_after_another_harness_was_picked_asks_nothing() {
        let backend = FakeBackend::with_defaults();
        let mut state = LeverSettingsState::new(PageId::Harnesses);
        state.load_initial(&backend);
        assert!(state.select_instance_local("claude-code"));
        let recipe = state.request_install("claude-code").unwrap();
        assert!(state.select_instance_local("opencode"));
        state.apply_install_details("claude-code", backend.vendor_app(&recipe));
        assert_eq!(state.confirm, None);
    }

    #[test]
    fn an_install_confirm_goes_once_lever_sees_the_program() {
        let backend = FakeBackend::with_defaults();
        let mut state = LeverSettingsState::new(PageId::Harnesses);
        state.load_initial(&backend);
        assert!(state.select_instance_local("claude-code"));
        let recipe = state.request_install("claude-code").unwrap();
        state.apply_install_details("claude-code", backend.vendor_app(&recipe));
        assert!(matches!(state.confirm, Some(PendingConfirm::Install { .. })));
        assert_eq!(
            state.request_install("claude-code"),
            None,
            "no second lookup under a confirm"
        );

        let mut looked = backend.instances().unwrap();
        looked
            .instances
            .iter_mut()
            .find(|i| i.config.id == "claude-code")
            .unwrap()
            .installed = true;
        state.apply_snapshot(looked);
        assert_eq!(state.confirm, None);
    }

    #[test]
    fn install_output_shows_its_latest_line_while_it_runs() {
        let mut state = LeverSettingsState::new(PageId::Harnesses);
        state.install = Some(InstallRun {
            id: "claude-code".into(),
            name: "Claude Code".into(),
            recipe: "claude-code".into(),
            latest: None,
            partial: String::new(),
        });
        state.apply_install_output("Fetching Claude Code 2.1.340\nChecked ");
        assert_eq!(
            state.install.as_ref().unwrap().latest.as_deref(),
            Some("Fetching Claude Code 2.1.340")
        );
        state.apply_install_output("its SHA-256\n\n");
        assert_eq!(
            state.install.as_ref().unwrap().latest.as_deref(),
            Some("Checked its SHA-256")
        );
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
        // Efforts load asynchronously via `spawn_fetch_efforts` / `preload_threads_data`,
        // never blocking the UI callback that picked the Model.
        assert!(!state.efforts.contains_key(&("opencode".into(), "openai/gpt-5".into())));
        state.preload_threads_data(&backend);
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
    fn snapshot_titles_reach_the_state() {
        let backend = FakeBackend::with_defaults();
        backend.inner.lock().unwrap().snapshot.titles = TitleModel {
            instance: Some("opencode".into()),
            model: Some("openai/gpt-5".into()),
        };
        let mut state = LeverSettingsState::new(PageId::Threads);
        state.load_initial(&backend);
        assert_eq!(state.titles.instance.as_deref(), Some("opencode"));
        assert_eq!(state.titles.model.as_deref(), Some("openai/gpt-5"));
        assert_eq!(state.effective_titles(), state.titles);
        // Opening the page loads the title instance's Models for its picker.
        assert!(state.offers.contains_key("opencode"));

        // A later `instances` event carries a change made elsewhere.
        let mut snap = backend.instances().unwrap();
        snap.titles = TitleModel {
            instance: Some("claude-code".into()),
            model: None,
        };
        state.apply_snapshot(snap);
        assert_eq!(state.titles.instance.as_deref(), Some("claude-code"));
        assert_eq!(state.titles.model, None);
    }

    #[test]
    fn titles_pickers_send_set_title_model() {
        let backend = FakeBackend::with_defaults();
        let mut state = LeverSettingsState::new(PageId::Threads);
        state.load_initial(&backend);
        assert!(state.effective_titles().is_empty());

        // Picking an instance sends it with no Model.
        assert!(state.set_titles_instance(Some("opencode".into()), &backend));
        // Picking a Model sends both.
        assert!(state.set_titles_model(Some("openai/gpt-5".into()), &backend));
        assert_eq!(state.titles.instance.as_deref(), Some("opencode"));
        assert_eq!(state.titles.model.as_deref(), Some("openai/gpt-5"));
        // Picking a different instance clears the Model.
        assert!(state.set_titles_instance(Some("claude-code".into()), &backend));
        assert_eq!(state.titles.model, None);
        // Picking the thread's own harness sends an empty one.
        assert!(state.set_titles_model(Some("haiku".into()), &backend));
        assert!(state.set_titles_instance(None, &backend));
        assert!(state.titles.is_empty());

        let title = |instance: Option<&str>, model: Option<&str>| TitleModel {
            instance: instance.map(str::to_string),
            model: model.map(str::to_string),
        };
        assert_eq!(
            backend.inner.lock().unwrap().titles_sent,
            vec![
                title(Some("opencode"), None),
                title(Some("opencode"), Some("openai/gpt-5")),
                title(Some("claude-code"), None),
                title(Some("claude-code"), Some("haiku")),
                title(None, None),
            ]
        );

        // With the thread's own harness chosen there is no Model to pick.
        assert!(!state.set_titles_model(Some("haiku".into()), &backend));
        assert_eq!(backend.inner.lock().unwrap().titles_sent.len(), 5);
    }

    #[test]
    fn removed_title_instance_reads_as_the_threads_own_harness() {
        let backend = FakeBackend::with_defaults();
        backend.inner.lock().unwrap().snapshot.titles = TitleModel {
            instance: Some("gone".into()),
            model: Some("some/model".into()),
        };
        let mut state = LeverSettingsState::new(PageId::Threads);
        state.load_initial(&backend);
        assert_eq!(state.titles.instance.as_deref(), Some("gone"));
        assert!(state.effective_titles().is_empty());
        assert_eq!(state.titles_fetch_target(), None);

        // The next pick starts from the thread's own harness, not the stale Model.
        assert!(state.set_titles_instance(Some("opencode".into()), &backend));
        assert_eq!(
            backend.inner.lock().unwrap().titles_sent,
            vec![TitleModel {
                instance: Some("opencode".into()),
                model: None,
            }]
        );
    }

    #[test]
    fn title_refusals_and_a_stopped_lever_change_nothing() {
        let backend = FakeBackend::with_defaults();
        let mut state = LeverSettingsState::new(PageId::Threads);
        state.load_initial(&backend);

        backend.refuse_next("no-instance", "There is no harness instance 'opencode'.");
        assert!(!state.set_titles_instance(Some("opencode".into()), &backend));
        assert_eq!(
            state.refusal_error.as_deref(),
            Some("There is no harness instance 'opencode'.")
        );
        assert!(state.titles.is_empty());

        backend.set_connected(false);
        state.apply_disconnected("Lever is not running.".into());
        assert!(!state.set_titles_instance(Some("opencode".into()), &backend));
        assert!(!state.set_titles_model(Some("openai/gpt-5".into()), &backend));
        assert!(backend.inner.lock().unwrap().titles_sent.is_empty());
        assert_eq!(backend.inner.lock().unwrap().writes, 0);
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

        // Refusals across Add, Remove, Reset, Threads, Free Models, Models Refresh, Sign-in, and Drawer write.
        state.start_add_wizard();
        {
            let w = state.add_wizard.as_mut().unwrap();
            w.select_kind(HarnessKind::OpenCode);
            w.next_step().unwrap();
            w.set_name("OpenCode".into()); // collides with built-in id "opencode"
            w.next_step().unwrap();
        }
        assert!(!state.finish_add_wizard(&backend));
        assert!(
            state
                .add_wizard
                .as_ref()
                .and_then(|w| w.error.as_deref())
                .is_some_and(|e| e.contains("already exists"))
        );
        state.cancel_add_wizard();

        state.select_instance("custom-acp", &backend);
        backend.refuse_next("refused", "Cannot remove while a thread is working.");
        state.request_remove_selected();
        assert!(!state.execute_confirm(&backend));
        assert_eq!(
            state.refusal_error.as_deref(),
            Some("Cannot remove while a thread is working.")
        );
        assert!(state.instance("custom-acp").is_some());

        state.select_instance("opencode", &backend);
        backend.refuse_next("settings-error", "Fix Lever's settings file first.");
        state.request_reset_selected();
        assert!(!state.execute_confirm(&backend));
        assert_eq!(state.refusal_error.as_deref(), Some("Fix Lever's settings file first."));

        backend.refuse_next("invalid-request", "New threads cannot start in plan mode.");
        assert!(!state.set_new_thread_mode(Some("plan".into()), &backend));
        assert_eq!(
            state.refusal_error.as_deref(),
            Some("New threads cannot start in plan mode.")
        );

        backend.refuse_next("unsupported", "Not an OpenCode instance.");
        assert!(!state.toggle_free_hosted_models("custom-acp", true, &backend));
        assert_eq!(state.refusal_error.as_deref(), Some("Not an OpenCode instance."));

        backend.refuse_next("locked", "Desktop is locked.");
        assert!(!state.refresh_models_for("opencode", &backend));
        assert_eq!(state.refusal_error.as_deref(), Some("Desktop is locked."));

        backend.refuse_next("transport", "Launcher socket unavailable.");
        assert!(!state.sign_in("opencode", &backend));
        assert_eq!(state.refusal_error.as_deref(), Some("Launcher socket unavailable."));

        backend.refuse_next("storage-error", "Could not save drawer settings: read-only fs");
        assert!(!state.set_drawer_popped(true, &backend));
        assert_eq!(
            state.refusal_error.as_deref(),
            Some("Could not save drawer settings: read-only fs")
        );
    }

    #[test]
    fn shell_args_roundtrip_preserves_spaces_quotes_and_empty_args() {
        let original = vec![
            "acp".to_string(),
            "--config".to_string(),
            "/path with spaces/cfg.json".to_string(),
            "a\"b\\c".to_string(),
            "".to_string(),
        ];
        let formatted = format_shell_args(&original);
        assert_eq!(parse_shell_args(&formatted), original);
        assert_eq!(
            parse_shell_args("acp '--dir' '/my path'"),
            vec!["acp", "--dir", "/my path"]
        );
    }

    #[test]
    fn save_draft_merges_only_edited_fields_and_toggles_preserve_unsaved_edits() {
        let backend = FakeBackend::with_defaults();
        let mut state = LeverSettingsState::new(PageId::Harnesses);
        state.load_initial(&backend);

        // User edits ONLY display name in the draft.
        state.draft.as_mut().unwrap().name = "My OpenCode".into();
        assert!(state.draft_is_dirty());

        // Escape and close both prompt instead of discarding unsaved edits.
        assert!(!state.handle_escape());
        assert_eq!(state.confirm, Some(PendingConfirm::DiscardUnsavedClose));
        assert!(!state.handle_escape()); // Escape cancels the confirm dialog
        assert!(state.confirm.is_none());
        assert!(state.draft_is_dirty());

        // Switching instance off or starring a Model keeps unsaved draft edits intact.
        assert!(state.toggle_instance_enabled("opencode", false, &backend));
        assert_eq!(state.draft.as_ref().unwrap().name, "My OpenCode");
        assert!(state.toggle_model_starred("opencode", "openai/gpt-5", &backend));
        assert_eq!(state.draft.as_ref().unwrap().name, "My OpenCode");

        // Changing accent or adding an env var saves ONLY that change, keeping unsaved name draft.
        assert!(state.set_draft_accent_and_save("#5EC287", &backend));
        assert_eq!(state.instance("opencode").unwrap().config.accent, "#5EC287");
        assert_eq!(state.instance("opencode").unwrap().config.name, "OpenCode");
        assert_eq!(state.draft.as_ref().unwrap().name, "My OpenCode");

        assert!(state.add_env_var("FOO", "bar".into(), &backend));
        assert_eq!(
            state
                .instance("opencode")
                .unwrap()
                .config
                .env
                .get("FOO")
                .map(String::as_str),
            Some("bar")
        );
        assert_eq!(state.instance("opencode").unwrap().config.name, "OpenCode");
        assert_eq!(state.draft.as_ref().unwrap().name, "My OpenCode");

        // Meanwhile, an external edit in lever.json updates `program`.
        let mut external = backend.instances().unwrap();
        external.instances[0].config.program = "/opt/opencode/bin/opencode".into();
        state.apply_snapshot(external);

        // Saving the draft writes ONLY the edited name and preserves the external program path!
        assert!(state.save_draft(&backend));
        let saved = &state.instance("opencode").unwrap().config;
        assert_eq!(saved.name, "My OpenCode");
        assert_eq!(saved.program, "/opt/opencode/bin/opencode");
        assert!(!state.draft_is_dirty());
    }

    #[test]
    fn move_model_ignores_stale_hidden_ids_and_threads_preload_keeps_hidden_models() {
        let backend = FakeBackend::with_defaults();
        let mut state = LeverSettingsState::new(PageId::Harnesses);
        state.load_initial(&backend);

        // Hide a stale Model ID that is no longer in offers or added.
        let mut snap = backend.instances().unwrap();
        snap.instances[0].config.models.hidden.push("stale/gone".into());
        snap.instances[0].config.models.hidden.push("openai/gpt-5".into());
        state.apply_snapshot(snap);

        // Switching to Threads and preloading must NOT wipe hidden Models from offers.
        state.set_page(PageId::Threads, &backend);
        let rows = state.resolved_models_for("opencode");
        assert!(rows.iter().any(|r| r.id == "openai/gpt-5" && r.hidden));
        assert!(!rows.iter().any(|r| r.id == "stale/gone"));

        // Moving the second visible row up succeeds in a single step despite stale hidden ID.
        let second_id = rows[1].id.clone();
        assert!(state.move_model("opencode", &second_id, -1, &backend));
        assert_eq!(state.resolved_models_for("opencode")[0].id, second_id);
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

    #[test]
    fn unsaved_edits_guard_window_close_harness_switch_and_add_wizard() {
        let backend = FakeBackend::with_defaults();
        let mut state = LeverSettingsState::new(PageId::Harnesses);
        state.load_initial(&backend);

        state.draft.as_mut().unwrap().name = "Unsaved OpenCode".into();
        assert!(state.draft_is_dirty());

        // Compositor close (`on_window_should_close`) delegates to `request_close()`.
        assert!(!state.request_close());
        assert_eq!(state.confirm, Some(PendingConfirm::DiscardUnsavedClose));
        state.cancel_confirm();

        // Clicking the already-selected harness is a no-op and preserves unsaved edits.
        assert!(!state.select_instance_local("opencode"));
        assert!(state.confirm.is_none());
        assert_eq!(state.draft.as_ref().unwrap().name, "Unsaved OpenCode");

        // Selecting a different harness prompts instead of silently discarding.
        assert!(!state.select_instance_local("claude-code"));
        assert_eq!(
            state.confirm,
            Some(PendingConfirm::DiscardUnsavedSwitch {
                target_id: "claude-code".into(),
                target_name: "Claude Code".into(),
            })
        );
        assert_eq!(state.selected_id.as_deref(), Some("opencode"));
        assert_eq!(state.draft.as_ref().unwrap().name, "Unsaved OpenCode");

        // Cancelling keeps edits; confirming discards and switches.
        state.cancel_confirm();
        assert_eq!(state.draft.as_ref().unwrap().name, "Unsaved OpenCode");
        assert!(!state.select_instance_local("claude-code"));
        assert!(state.execute_confirm(&backend));
        assert_eq!(state.selected_id.as_deref(), Some("claude-code"));
        assert!(!state.draft_is_dirty());

        // Opening the Add harness wizard with dirty edits also prompts first.
        state.draft.as_mut().unwrap().name = "Unsaved Claude".into();
        assert!(!state.request_start_add_wizard());
        assert_eq!(state.confirm, Some(PendingConfirm::DiscardUnsavedAdd));
        assert!(state.add_wizard.is_none());
        assert!(state.execute_confirm(&backend));
        assert!(state.add_wizard.is_some());
        assert!(!state.draft_is_dirty());
    }

    #[test]
    fn stale_or_timed_out_check_again_does_not_roll_back_or_mark_lever_offline() {
        let backend = FakeBackend::with_defaults();
        let mut state = LeverSettingsState::new(PageId::Harnesses);
        state.load_initial(&backend);

        // 1. A slow check timeout does not falsely mark a healthy watch stream disconnected.
        let seq = state.begin_check_again().unwrap();
        assert!(
            state
                .apply_check_result(seq, Err(BackendError::Disconnected("timed out".into())), false)
                .is_none()
        );
        assert!(state.connected);
        assert!(!state.checking);
        assert_eq!(state.refusal_error.as_deref(), Some("timed out"));

        // 2. A live watch update arriving while Check again is in flight is not rolled back
        //    by the older check reply.
        let seq = state.begin_check_again().unwrap();
        let stale_snap = backend.instances().unwrap();
        let mut newer_snap = stale_snap.clone();
        newer_snap.instances[0].config.name = "Newer From Watch".into();
        let diff = state.apply_snapshot(newer_snap);
        assert!(diff.draft_changed);
        assert!(state.apply_check_result(seq, Ok(stale_snap), true).is_none());
        assert_eq!(state.instance("opencode").unwrap().config.name, "Newer From Watch");
        assert!(state.notice.is_none());

        // 3. A late check reply after the watcher reported disconnect never flips connected back on.
        let seq = state.begin_check_again().unwrap();
        state.apply_disconnected("Lever stopped".into());
        assert!(!state.connected);
        let snap = backend.instances().unwrap();
        assert!(state.apply_check_result(seq, Ok(snap), false).is_none());
        assert!(!state.connected);
    }

    #[test]
    fn model_refresh_timeout_keeps_connected_and_launch_edits_mark_offer_stale() {
        let backend = FakeBackend::with_defaults();
        let mut state = LeverSettingsState::new(PageId::Harnesses);
        state.load_initial(&backend);

        // Slow Models refresh timeout surfaces the error without marking Lever offline.
        assert!(!state.apply_models_result("opencode", Err(BackendError::Disconnected("timed out".into())), true));
        assert!(state.connected);
        assert_eq!(state.refusal_error.as_deref(), Some("timed out"));

        // Editing launch args on the selected instance marks its cached offer stale.
        let mut edited = backend.instances().unwrap();
        edited.instances[0].config.args = vec!["acp".into(), "--profile".into(), "work".into()];
        let diff = state.apply_snapshot(edited);
        assert!(diff.selected_offer_stale);

        // Resetting a built-in instance clears its cached offer so Models reload cleanly.
        state.request_reset_selected();
        assert!(state.execute_confirm(&backend));
        assert!(!state.offers.contains_key("opencode"));
    }

    #[test]
    fn sensitive_env_vars_show_set_not_set_and_locked_and_never_echo_values() {
        let backend = FakeBackend::with_defaults();
        let mut state = LeverSettingsState::new(PageId::Harnesses);
        state.load_initial(&backend);

        let secret = "sk-never-shown-in-ui-999111";
        assert!(state.set_sensitive_env("OPENAI_API_KEY", SecretValue::new(secret), &backend));
        assert!(
            state.notice.as_deref().is_some_and(|n| !n.contains(secret)),
            "notice must never echo the secret value"
        );
        let oc = state.instance("opencode").unwrap();
        assert_eq!(sensitive_var_state(oc, "OPENAI_API_KEY"), SensitiveVarState::Set);
        assert_eq!(sensitive_var_state(oc, "UNSET_VAR"), SensitiveVarState::NotSet);

        // Locked keyring reports Locked and refuses mutations cleanly.
        backend.inner.lock().unwrap().keyring_locked = true;
        let mut locked_snap = backend.instances().unwrap();
        locked_snap.instances[0].keyring_locked = true;
        locked_snap.instances[0].state = InstanceState::Locked;
        locked_snap.instances[0].sensitive_env_set.clear();
        state.apply_snapshot(locked_snap);
        assert_eq!(
            sensitive_var_state(state.instance("opencode").unwrap(), "OPENAI_API_KEY"),
            SensitiveVarState::Locked
        );
        assert_eq!(state.selected_models_fetch_target(), None);
        state.titles.instance = Some("opencode".into());
        assert_eq!(state.titles_fetch_target(), None);
        state.titles.instance = None;
        assert!(!state.set_sensitive_env("OPENAI_API_KEY", SecretValue::new("new"), &backend));
        assert!(
            state
                .refusal_error
                .as_deref()
                .is_some_and(|e| e.contains("locked") || e.contains("Locked"))
        );
        assert!(!state.remove_sensitive_env("OPENAI_API_KEY", &backend));

        // Unlocking lets the variable be removed from both config and keyring.
        backend.inner.lock().unwrap().keyring_locked = false;
        assert!(state.remove_sensitive_env("OPENAI_API_KEY", &backend));
        assert!(state.instance("opencode").unwrap().config.sensitive_env.is_empty());
        assert!(
            !backend
                .inner
                .lock()
                .unwrap()
                .secrets
                .contains_key(&("opencode".into(), "OPENAI_API_KEY".into()))
        );

        // Wizard passes sensitive values through `add_instance` and clears them on finish.
        assert!(state.request_start_add_wizard());
        let w = state.add_wizard.as_mut().unwrap();
        w.select_kind(HarnessKind::Acp);
        w.set_name("Secret Tool".into());
        w.next_step().unwrap();
        w.next_step().unwrap();
        w.program = "/usr/bin/env".into();
        w.sensitive_env.push(("API_KEY".into(), SecretValue::new(secret)));
        assert!(state.finish_add_wizard(&backend));
        assert!(state.add_wizard.is_none());
        let created = state.instance("secret-tool").unwrap();
        assert_eq!(sensitive_var_state(created, "API_KEY"), SensitiveVarState::Set);
        assert_eq!(
            backend
                .inner
                .lock()
                .unwrap()
                .secrets
                .get(&("secret-tool".into(), "API_KEY".into()))
                .map(String::as_str),
            Some(secret)
        );
    }
}
