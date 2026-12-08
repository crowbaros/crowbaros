// SPDX-License-Identifier: MIT
//! Displayless state machine for Lever Settings: all three pages (`Harnesses`,
//! `Threads`, `General`), the three-step Add harness wizard, Models
//! customization, live file reload, Lever-stopped lockout, and refusal
//! reporting.

mod draft;
mod install;
mod models;
#[cfg(test)]
mod tests;
mod wizard;

use crate::backend::{BackendError, LeverBackend};
use crate::drawer_place::DrawerPlace;
use crowbar_actions::vendor_apps::VendorAppDetails;
use crowbar_protocol::lever::{
    AddedModel, EffortInfo, HarnessInstanceConfig, HarnessInstanceStatus, HarnessKind, InstanceModelsConfig,
    InstanceState, InstancesSnapshot, LastPick, NewThreadStart, Offer, SecretValue, StatusInfo, TitleModel,
};
use std::collections::BTreeMap;

pub(crate) use draft::{InstanceDraft, format_shell_args, parse_shell_args};
pub(crate) use install::{InstallRun, can_install, can_sign_in};
pub(crate) use wizard::{AddHarnessWizard, AddStep};

pub(crate) const ACCENT_SWATCHES: &[(&str, &str)] = &[
    ("Ice", "#49D7E8"),
    ("Terracotta", "#D97757"),
    ("Mint", "#5EC287"),
    ("Amber", "#E5B567"),
    ("Iris", "#9B8AFB"),
    ("Coral", "#E06C75"),
    ("Steel", "#6D8191"),
    ("Teal", "#56B6C2"),
];

pub(crate) const STARTING_MODES: &[(&str, &str); crowbar_protocol::lever::STARTING_MODES.len()] = &[
    (crowbar_protocol::lever::STARTING_MODES[0], "Ask first"),
    (crowbar_protocol::lever::STARTING_MODES[1], "Full access"),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum PageId {
    Harnesses,
    Threads,
    General,
}

impl PageId {
    pub(crate) const ALL: [Self; 3] = [Self::Harnesses, Self::Threads, Self::General];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Harnesses => "Harnesses",
            Self::Threads => "Threads",
            Self::General => "General",
        }
    }

    pub(crate) fn from_arg(raw: &str) -> Option<Self> {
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

/// Display state of one declared sensitive environment variable in Lever Settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SensitiveVarState {
    Set,
    NotSet,
    Locked,
}

impl SensitiveVarState {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Set => "Set in keyring",
            Self::NotSet => "Not set",
            Self::Locked => "Locked",
        }
    }
}

/// Returns whether a sensitive environment variable on `inst` is set in the
/// keyring, not set, or locked.
pub(crate) fn sensitive_var_state(inst: &HarnessInstanceStatus, key: &str) -> SensitiveVarState {
    if inst.keyring_locked || inst.state == InstanceState::Locked {
        SensitiveVarState::Locked
    } else if inst.sensitive_env_set.iter().any(|k| k == key) {
        SensitiveVarState::Set
    } else {
        SensitiveVarState::NotSet
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PendingConfirm {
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

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct SnapshotDiff {
    pub(crate) draft_changed: bool,
    pub(crate) selected_offer_stale: bool,
}

#[derive(Clone, Debug)]
pub(crate) struct LeverSettingsState {
    pub(crate) page: PageId,
    pub(crate) connected: bool,
    pub(crate) connection_error: Option<String>,
    pub(crate) lever_version: Option<String>,
    pub(crate) settings_path: Option<String>,
    pub(crate) settings_error: Option<String>,
    pub(crate) instances: Vec<HarnessInstanceStatus>,
    pub(crate) selected_id: Option<String>,
    pub(crate) draft: Option<InstanceDraft>,
    pub(crate) draft_base: Option<HarnessInstanceConfig>,
    pub(crate) new_thread: NewThreadStart,
    pub(crate) last_pick: LastPick,
    pub(crate) titles: TitleModel,
    pub(crate) offers: BTreeMap<String, Offer>,
    pub(crate) efforts: BTreeMap<(String, String), Vec<EffortInfo>>,
    pub(crate) drawer_place: DrawerPlace,
    pub(crate) checking: bool,
    pub(crate) snapshot_seq: u64,
    pub(crate) refusal_error: Option<String>,
    pub(crate) notice: Option<String>,
    pub(crate) add_wizard: Option<AddHarnessWizard>,
    pub(crate) confirm: Option<PendingConfirm>,
    pub(crate) install: Option<InstallRun>,
    /// Whether a look was asked for while another ran.
    pub(crate) queued_look: bool,
    /// Whether `vendor-apps show` is being asked about a recipe.
    pub(crate) install_lookup: bool,
}

impl Default for LeverSettingsState {
    fn default() -> Self {
        Self::new(PageId::Harnesses)
    }
}

impl LeverSettingsState {
    pub(crate) fn new(initial_page: PageId) -> Self {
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

    #[cfg(any(test, feature = "gallery"))]
    pub(crate) fn load_initial(&mut self, backend: &dyn LeverBackend) {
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

    pub(crate) fn apply_connected(&mut self, status: StatusInfo, snapshot: InstancesSnapshot) -> SnapshotDiff {
        self.connected = true;
        self.connection_error = None;
        self.lever_version = Some(status.lever_version);
        self.apply_snapshot(snapshot)
    }

    pub(crate) fn apply_disconnected(&mut self, message: String) {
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

    pub(crate) fn apply_snapshot(&mut self, snapshot: InstancesSnapshot) -> SnapshotDiff {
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

    pub(crate) fn apply_drawer_place(&mut self, place: DrawerPlace) {
        self.drawer_place = place;
    }

    pub(crate) fn selected_instance(&self) -> Option<&HarnessInstanceStatus> {
        let id = self.selected_id.as_deref()?;
        self.instances.iter().find(|i| i.config.id == id)
    }

    pub(crate) fn instance(&self, id: &str) -> Option<&HarnessInstanceStatus> {
        self.instances.iter().find(|i| i.config.id == id)
    }

    #[cfg(test)]
    pub(crate) fn select_instance(&mut self, id: &str, backend: &dyn LeverBackend) {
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
    pub(crate) fn select_instance_local(&mut self, id: &str) -> bool {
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

    pub(crate) fn set_page_local(&mut self, page: PageId, backend: &dyn LeverBackend) {
        self.page = page;
        self.confirm = None;
        if page == PageId::General {
            self.drawer_place = backend.read_drawer_place();
        }
    }

    #[cfg(any(test, feature = "gallery"))]
    pub(crate) fn set_page(&mut self, page: PageId, backend: &dyn LeverBackend) {
        self.set_page_local(page, backend);
        if page == PageId::Threads && self.connected {
            self.preload_threads_data(backend);
            self.preload_title_models(backend);
        } else if page == PageId::Harnesses && self.connected {
            self.preload_selected_models(backend);
        }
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

    pub(crate) fn toggle_instance_enabled(&mut self, id: &str, enabled: bool, backend: &dyn LeverBackend) -> bool {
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

    pub(crate) fn request_remove_selected(&mut self) {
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

    pub(crate) fn request_reset_selected(&mut self) {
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

    pub(crate) fn cancel_confirm(&mut self) {
        self.confirm = None;
    }

    pub(crate) fn execute_confirm(&mut self, backend: &dyn LeverBackend) -> bool {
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

    pub(crate) fn set_new_thread_instance(&mut self, instance: Option<String>, backend: &dyn LeverBackend) -> bool {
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

    pub(crate) fn set_new_thread_model(&mut self, model: Option<String>, backend: &dyn LeverBackend) -> bool {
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

    pub(crate) fn set_new_thread_effort(&mut self, effort: Option<String>, backend: &dyn LeverBackend) -> bool {
        if !self.require_connected() {
            return false;
        }
        let mut next = self.new_thread.clone();
        next.effort = effort;
        self.save_new_thread(next, backend)
    }

    pub(crate) fn set_new_thread_mode(&mut self, mode: Option<String>, backend: &dyn LeverBackend) -> bool {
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
    pub(crate) fn set_titles_instance(&mut self, instance: Option<String>, backend: &dyn LeverBackend) -> bool {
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
    pub(crate) fn set_titles_model(&mut self, model: Option<String>, backend: &dyn LeverBackend) -> bool {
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

    pub(crate) fn set_drawer_popped(&mut self, popped: bool, backend: &dyn LeverBackend) -> bool {
        if !self.require_connected() {
            return false;
        }
        let next = DrawerPlace {
            popped,
            fraction: self.drawer_place.fraction,
        };
        self.save_drawer_place(next, backend)
    }

    pub(crate) fn set_drawer_fraction(&mut self, fraction: Option<f64>, backend: &dyn LeverBackend) -> bool {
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
    pub(crate) fn handle_escape(&mut self) -> bool {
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
    pub(crate) fn close_discards_edits(&self) -> bool {
        self.connected && self.draft_is_dirty()
    }

    /// Requests closing the window. While an install runs it asks first,
    /// since closing stops it. Otherwise it asks when there are unsaved
    /// draft edits while connected (DESIGN.md unsaved-close pattern). When
    /// disconnected from Lever, edits cannot be saved, so closing discards
    /// them without blocking the window from closing.
    pub(crate) fn request_close(&mut self) -> bool {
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

pub(crate) fn default_accent_for(kind: HarnessKind) -> &'static str {
    crowbar_ui::harness_marks::default_accent_for(kind.as_str())
}

pub(crate) fn state_label(status: &HarnessInstanceStatus) -> String {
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

pub(crate) fn parse_hex_color(raw: &str) -> Option<u32> {
    crowbar_ui::harness_marks::parse_hex_accent(raw)
}

pub(crate) fn is_valid_hex_color(raw: &str) -> bool {
    parse_hex_color(raw).is_some()
}

pub(crate) fn is_valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id.as_bytes()[0].is_ascii_alphanumeric()
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

pub(crate) fn slugify_id(name: &str) -> String {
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
