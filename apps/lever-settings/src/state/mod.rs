// SPDX-License-Identifier: MIT

mod confirm;
mod delegation;
mod draft;
mod install;
pub(crate) mod instructions;
mod models;
#[cfg(any(test, feature = "gallery"))]
mod preload;
pub(crate) mod project_actions;
pub(crate) mod projects;
pub(crate) mod providers;
#[cfg(test)]
mod tests;
mod wizard;

use crate::backend::{BackendError, LeverBackend};
use crate::drawer_place::DrawerPlace;
use crowbar_actions::vendor_apps::VendorAppDetails;
use crowbar_protocol::lever::{
    AddedModel, DelegationSettings, DelegationWhen, EffortInfo, HarnessInstanceConfig, HarnessInstanceStatus,
    HarnessKind, InstanceModelsConfig, InstanceState, InstancesSnapshot, NewThreadStart, Offer, ProjectDelegation,
    SecretValue, StatusInfo, SwitchInfo, Switches, TitleModel, is_valid_instance_id,
};
use crowbar_vendor_apps::RecipeRevision;
use std::collections::BTreeMap;

pub(crate) use crowbar_protocol::lever::CapabilityTarget;
pub(crate) use delegation::{DelegateLimit, Resource};
pub(crate) use draft::{InstanceDraft, format_shell_args, parse_shell_args};
pub(crate) use install::{InstallFailure, InstallRun, Installation, can_install, can_sign_in};
use models::InstanceOffers;
pub(crate) use models::ModelQuery;
pub(crate) use providers::{ProviderDestination, ProviderSettingsState};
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

const NO_MODELS: &str = "No Models listed";
const MODELS_FAILED: &str = "Models didn’t load";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum PageId {
    Harnesses,
    Threads,
    Projects,
    General,
    Providers,
    Capabilities,
}

impl PageId {
    pub(crate) const ALL: [Self; 6] = [
        Self::Harnesses,
        Self::Threads,
        Self::Projects,
        Self::General,
        Self::Providers,
        Self::Capabilities,
    ];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Harnesses => "Harnesses",
            Self::Threads => "Threads",
            Self::Projects => "Projects",
            Self::General => "General",
            Self::Providers => "Providers",
            Self::Capabilities => "Capabilities",
        }
    }

    pub(crate) const fn to_protocol(self) -> crowbar_protocol::settings::LeverSettingsPage {
        use crowbar_protocol::settings::LeverSettingsPage;
        match self {
            Self::Harnesses => LeverSettingsPage::Harnesses,
            Self::Threads => LeverSettingsPage::Threads,
            Self::Projects => LeverSettingsPage::Projects,
            Self::General => LeverSettingsPage::General,
            Self::Providers => LeverSettingsPage::Providers,
            Self::Capabilities => LeverSettingsPage::Capabilities,
        }
    }

    pub(crate) const fn from_protocol(page: crowbar_protocol::settings::LeverSettingsPage) -> Self {
        use crowbar_protocol::settings::LeverSettingsPage;
        match page {
            LeverSettingsPage::Harnesses => Self::Harnesses,
            LeverSettingsPage::Threads => Self::Threads,
            LeverSettingsPage::Projects => Self::Projects,
            LeverSettingsPage::General => Self::General,
            LeverSettingsPage::Providers => Self::Providers,
            LeverSettingsPage::Capabilities => Self::Capabilities,
        }
    }

    #[cfg(test)]
    pub(crate) fn from_arg(raw: &str) -> Option<Self> {
        crowbar_protocol::settings::parse_lever_settings_arg(raw).map(|target| Self::from_protocol(target.page))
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

pub(crate) fn same_launch(a: &HarnessInstanceConfig, b: &HarnessInstanceConfig) -> bool {
    a.id == b.id
        && a.kind == b.kind
        && a.program == b.program
        && a.config_dir == b.config_dir
        && a.args == b.args
        && a.env == b.env
        && a.sensitive_env == b.sensitive_env
        && a.free_hosted_models == b.free_hosted_models
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PendingConfirm {
    RemoveProjectLimit(ProjectDelegation),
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
    DiscardUnsavedProvider {
        target: ProviderDestination,
    },
    RemoveProvider {
        id: String,
        name: String,
    },
    /// Install a harness by its vendor-app recipe, from `origin`. A recipe
    /// that `needs_root` raises an ask for its root acts.
    Install {
        expected: Box<HarnessInstanceConfig>,
        recipe: String,
        revision: RecipeRevision,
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

pub(crate) struct ProjectLimitChange {
    seq: u64,
    expected: Vec<ProjectDelegation>,
    projects: Vec<ProjectDelegation>,
}

impl ProjectLimitChange {
    pub(crate) fn save(&self, backend: &dyn LeverBackend) -> Result<(), BackendError> {
        backend.set_project_delegation(self.expected.clone(), self.projects.clone())
    }
}

#[derive(Clone, Debug)]
pub(crate) enum Notice {
    SettingsSaved(String),
    Message(String),
}

impl std::ops::Deref for Notice {
    type Target = str;

    fn deref(&self) -> &str {
        match self {
            Self::SettingsSaved(text) | Self::Message(text) => text,
        }
    }
}

impl From<&str> for Notice {
    fn from(value: &str) -> Self {
        Self::Message(value.into())
    }
}

#[derive(Clone, Debug)]
pub(crate) struct LeverSettingsState {
    pub(crate) page: PageId,
    pub(crate) connected: bool,
    pub(crate) connection_error: Option<String>,
    pub(crate) lever_version: Option<String>,
    instances: InstancesSnapshot,
    pub(crate) selected_id: Option<String>,
    pub(crate) draft: Option<InstanceDraft>,
    pub(crate) draft_base: Option<HarnessInstanceConfig>,
    pub(crate) offers: BTreeMap<String, InstanceOffers>,
    pub(crate) drawer_place: DrawerPlace,
    pub(crate) checking: bool,
    pub(crate) snapshot_seq: u64,
    pub(crate) refusal_error: Option<String>,
    pub(crate) notice: Option<Notice>,
    pub(crate) add_wizard: Option<AddHarnessWizard>,
    pub(crate) confirm: Option<PendingConfirm>,
    pub(crate) install: Installation,
    /// Whether a look was asked for while another ran.
    pub(crate) queued_look: bool,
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
            instances: InstancesSnapshot::default(),
            selected_id: None,
            draft: None,
            draft_base: None,
            offers: BTreeMap::new(),
            drawer_place: DrawerPlace::default(),
            checking: false,
            snapshot_seq: 0,
            refusal_error: None,
            notice: None,
            add_wizard: None,
            confirm: None,
            install: Installation::Idle,
            queued_look: false,
        }
    }

    pub(crate) fn settings_saved(&mut self, message: String) {
        if self.instances.settings_error.is_none() {
            self.notice = Some(Notice::SettingsSaved(message));
        }
    }

    pub(crate) fn clear_settings_confirmation(&mut self) {
        if matches!(self.notice, Some(Notice::SettingsSaved(_))) {
            self.notice = None;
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
        self.offers.clear();
        self.connection_error = Some(message);
        self.notice = None;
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
        let diff = self.replace_instances(snapshot);
        for offers in self.offers.values_mut() {
            offers.watched = true;
        }
        diff
    }

    fn replace_instances(&mut self, snapshot: InstancesSnapshot) -> SnapshotDiff {
        self.snapshot_seq = self.snapshot_seq.wrapping_add(1);
        let was_dirty = self.draft_is_dirty();
        let prev_selected_id = self.selected_id.clone();
        let prev_selected = self.selected_instance().cloned();

        if let Some(PendingConfirm::RemoveInstance { id, .. } | PendingConfirm::ResetInstance { id, .. }) =
            &self.confirm
            && self.instance(id).map(|inst| &inst.config)
                != snapshot
                    .instances
                    .iter()
                    .find(|inst| inst.config.id == *id)
                    .map(|inst| &inst.config)
        {
            self.confirm = None;
        }
        self.offers
            .retain(|id, _| snapshot.instances.iter().any(|inst| inst.config.id == *id));
        for inst in &snapshot.instances {
            self.sync_offers(inst);
        }
        self.instances = snapshot;
        if self.instances.settings_error.is_some() {
            self.clear_settings_confirmation();
        }

        let replaced = prev_selected
            .as_ref()
            .zip(self.selected_instance())
            .is_some_and(|(old, new)| old.config.kind != new.config.kind);
        let draft_changed = if self.selected_instance().is_none() {
            self.selected_id = self.snapshot().instances.first().map(|i| i.config.id.clone());
            self.reset_draft_from_selected();
            true
        } else if !was_dirty || replaced {
            let next_cfg = self.selected_instance().map(|i| &i.config);
            let prev_cfg = prev_selected.as_ref().map(|i| &i.config);
            let changed = prev_cfg != next_cfg || self.draft.is_none();
            self.reset_draft_from_selected();
            changed
        } else {
            false
        };

        if was_dirty && draft_changed {
            let change = if replaced { "replaced" } else { "removed" };
            self.notice = Some(Notice::Message(format!(
                "Harness {change}. Unsaved fields were discarded."
            )));
            if matches!(
                self.confirm,
                Some(
                    PendingConfirm::DiscardUnsavedClose
                        | PendingConfirm::DiscardUnsavedSwitch { .. }
                        | PendingConfirm::DiscardUnsavedAdd
                )
            ) {
                self.confirm = None;
            }
        }
        self.dismiss_stale_install();

        let next_selected = self.selected_instance();
        let selected_offer_stale = match (prev_selected.as_ref(), next_selected) {
            (_, None) => false,
            (None, Some(_)) => true,
            (Some(old), Some(new)) => {
                prev_selected_id.as_deref() != Some(new.config.id.as_str())
                    || self
                        .offers
                        .get(&new.config.id)
                        .is_none_or(|offers| offers.models.is_none())
                    || old.config.models != new.config.models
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

    pub(crate) fn snapshot(&self) -> &InstancesSnapshot {
        &self.instances
    }

    pub(crate) fn selected_instance(&self) -> Option<&HarnessInstanceStatus> {
        self.instance(self.selected_id.as_deref()?)
    }

    pub(crate) fn instance(&self, id: &str) -> Option<&HarnessInstanceStatus> {
        self.snapshot().instances.iter().find(|i| i.config.id == id)
    }

    #[cfg(test)]
    fn instance_mut(&mut self, id: &str) -> Option<&mut HarnessInstanceStatus> {
        let snapshot = &mut self.instances;
        snapshot.instances.iter_mut().find(|i| i.config.id == id)
    }

    fn forget_instance(&mut self, id: &str) {
        let snapshot = &mut self.instances;
        snapshot.instances.retain(|i| i.config.id != id);
        for rule in &mut snapshot.project_delegation {
            rule.allowed.remove(id);
        }
        self.offers.remove(id);
        snapshot.new_thread.remembered_modes.remove(id);
        if snapshot.new_thread.instance.as_deref() == Some(id) {
            snapshot.new_thread.instance = None;
            snapshot.new_thread.model = None;
            snapshot.new_thread.effort = None;
            snapshot.new_thread.switches.clear();
        }
        if snapshot.titles.instance.as_deref() == Some(id) {
            snapshot.titles = TitleModel::default();
        }
        if self.selected_id.as_deref() == Some(id) {
            self.selected_id = snapshot.instances.first().map(|i| i.config.id.clone());
            self.reset_draft_from_selected();
        }
        self.dismiss_stale_install();
    }

    pub(crate) fn draft_is_dirty(&self) -> bool {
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

    /// Which harness instance and Model write a thread's title. A saved
    /// instance that no longer exists reads as the thread's own harness, and
    /// so does a Model saved with no instance.
    pub(crate) fn effective_titles(&self) -> TitleModel {
        match self.instances.titles.instance.as_deref() {
            Some(id) if self.instance(id).is_some() => self.instances.titles.clone(),
            _ => TitleModel::default(),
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

    fn dismiss_stale_install(&mut self) {
        if let Some(failure) = self.install.failure()
            && self.instance(&failure.instance).is_none_or(|inst| {
                !can_install(inst) || inst.config.kind.install_recipe() != Some(failure.recipe.as_str())
            })
        {
            self.install.dismiss_failure();
        }
        if let Some(PendingConfirm::Install { expected, .. }) = self.confirm.as_ref()
            && self
                .instance(&expected.id)
                .is_none_or(|inst| inst.config != **expected || !can_install(inst))
        {
            self.confirm = None;
        }
    }

    fn sync_offers(&mut self, updated: &HarnessInstanceStatus) {
        let next = &updated.config;
        if !next.enabled
            || !updated.installed
            || matches!(
                updated.state,
                InstanceState::NotInstalled | InstanceState::Off | InstanceState::Locked
            )
        {
            self.offers.remove(&next.id);
            return;
        }
        let changed = self.instance(&next.id).is_none_or(|previous| {
            !same_launch(&previous.config, next) || previous.sensitive_env_set != updated.sensitive_env_set
        });
        let signin_changed = self
            .instance(&next.id)
            .is_some_and(|previous| previous.state != updated.state);
        if changed || !self.offers.contains_key(&next.id) {
            self.offers
                .insert(next.id.clone(), InstanceOffers::new(self.snapshot_seq));
        } else if signin_changed && let Some(offers) = self.offers.get_mut(&next.id) {
            offers.failed = false;
        }
    }

    fn upsert_status(&mut self, updated: HarnessInstanceStatus, reset_draft: bool) {
        self.snapshot_seq = self.snapshot_seq.wrapping_add(1);
        self.sync_offers(&updated);
        let is_selected = self.selected_id.as_deref() == Some(updated.config.id.as_str());
        let was_dirty = is_selected && self.draft_is_dirty();
        let snapshot = &mut self.instances;
        if let Some(existing) = snapshot.instances.iter_mut().find(|i| i.config.id == updated.config.id) {
            if was_dirty
                && !reset_draft
                && existing.config.program != updated.config.program
                && let (Some(draft), Some(base)) = (&mut self.draft, &mut self.draft_base)
            {
                if draft.program == base.program {
                    draft.program.clone_from(&updated.config.program);
                }
                base.program.clone_from(&updated.config.program);
            }
            *existing = updated.clone();
        } else {
            snapshot.instances.push(updated.clone());
        }
        if is_selected && (reset_draft || !was_dirty) {
            self.draft = Some(InstanceDraft::from_config(&updated.config));
            self.draft_base = Some(updated.config);
        }
        self.dismiss_stale_install();
    }

    pub(crate) fn model_notice(&self, inst: &HarnessInstanceStatus) -> Option<&'static str> {
        let cfg = &inst.config;
        if !matches!(inst.state, InstanceState::SignedIn | InstanceState::Ready)
            || !inst.installed
            || !cfg.enabled
            || !cfg.models.added.is_empty()
            || self.install.running_for(cfg).is_some()
        {
            return None;
        }
        self.offers.get(&cfg.id)?.notice()
    }

    pub(crate) fn harness_notice(&self) -> Option<&str> {
        self.notice.as_deref().filter(|_| {
            self.page == PageId::Harnesses && self.add_wizard.is_none() && self.confirm.is_none() && self.connected
        })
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
                self.settings_saved(if enabled {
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

    pub(crate) fn set_new_thread_instance(&mut self, instance: Option<String>, backend: &dyn LeverBackend) -> bool {
        if !self.require_connected() {
            return false;
        }
        let mut next = self.instances.new_thread.clone();
        if next.instance != instance {
            if next
                .mode
                .as_deref()
                .is_some_and(|id| crowbar_protocol::lever::AccessMode::parse(id).is_some())
            {
                next.mode = None;
            }
            next.instance = instance;
            next.model = None;
            next.effort = None;
            next.switches.clear();
        }
        self.save_new_thread(next, backend)
    }

    pub(crate) fn set_new_thread_model(&mut self, model: Option<String>, backend: &dyn LeverBackend) -> bool {
        if !self.require_connected() {
            return false;
        }
        let mut next = self.instances.new_thread.clone();
        if next.model != model {
            next.model = model;
            next.effort = None;
            next.switches.clear();
        }
        self.save_new_thread(next, backend)
    }

    pub(crate) fn set_new_thread_effort(&mut self, effort: Option<String>, backend: &dyn LeverBackend) -> bool {
        if !self.require_connected() {
            return false;
        }
        let mut next = self.instances.new_thread.clone();
        next.effort = effort;
        self.save_new_thread(next, backend)
    }

    pub(crate) fn set_new_thread_switch(&mut self, id: String, on: bool, backend: &dyn LeverBackend) -> bool {
        if !self.require_connected() {
            return false;
        }
        let mut next = self.instances.new_thread.clone();
        if on {
            next.switches.insert(id, true);
        } else {
            next.switches.remove(&id);
        }
        self.save_new_thread(next, backend)
    }

    pub(crate) fn set_new_thread_mode(&mut self, mode: Option<String>, backend: &dyn LeverBackend) -> bool {
        if !self.require_connected() {
            return false;
        }
        let mut next = self.instances.new_thread.clone();
        next.mode = mode;
        self.save_new_thread(next, backend)
    }

    pub(crate) fn clear_remembered_mode(&mut self, id: &str, backend: &dyn LeverBackend) -> bool {
        let mut next = self.instances.new_thread.clone();
        next.remembered_modes.remove(id).is_some() && self.save_new_thread(next, backend)
    }

    fn save_new_thread(&mut self, next: NewThreadStart, backend: &dyn LeverBackend) -> bool {
        self.refusal_error = None;
        match backend.set_new_thread(next) {
            Ok(saved) => {
                self.snapshot_seq = self.snapshot_seq.wrapping_add(1);
                self.instances.new_thread = saved;
                self.settings_saved("Saved new-thread defaults.".into());
                true
            }
            Err(err) => {
                self.handle_backend_error(err);
                false
            }
        }
    }

    pub(crate) fn begin_project_limit(&mut self, folder: &str) -> Option<ProjectLimitChange> {
        let mut projects = self.instances.project_delegation.clone();
        if projects
            .iter()
            .any(|p| std::path::Path::new(&p.folder) == std::path::Path::new(folder))
        {
            self.refusal_error = Some("This folder already has a delegation limit.".into());
            return None;
        }
        projects.push(ProjectDelegation {
            folder: folder.into(),
            allowed: Default::default(),
        });
        self.project_change(projects)
    }

    pub(crate) fn allow_in_project(&mut self, folder: &str, id: &str, allow: bool, backend: &dyn LeverBackend) -> bool {
        if self.instance(id).is_none() || (allow && self.instances.delegation.disabled.contains(id)) {
            return false;
        }
        let mut projects = self.instances.project_delegation.clone();
        let Some(project) = projects.iter_mut().find(|p| p.folder == folder) else {
            return false;
        };
        if allow {
            project.allowed.insert(id.into());
        } else {
            project.allowed.remove(id);
        }
        self.save_project_limits(projects, backend)
    }

    fn remove_project_limit(&mut self, expected: &ProjectDelegation, backend: &dyn LeverBackend) -> bool {
        let mut projects = self.instances.project_delegation.clone();
        let Some(index) = projects.iter().position(|p| p == expected) else {
            self.refusal_error = Some("The project limit changed. Check it before removing it.".into());
            return false;
        };
        projects.remove(index);
        self.save_project_limits(projects, backend)
    }

    fn project_change(&mut self, projects: Vec<ProjectDelegation>) -> Option<ProjectLimitChange> {
        if !self.require_connected() || self.instances.settings_error.is_some() {
            return None;
        }
        self.refusal_error = None;
        Some(ProjectLimitChange {
            seq: self.snapshot_seq,
            expected: self.instances.project_delegation.clone(),
            projects,
        })
    }

    fn save_project_limits(&mut self, projects: Vec<ProjectDelegation>, backend: &dyn LeverBackend) -> bool {
        let Some(change) = self.project_change(projects) else {
            return false;
        };
        let result = change.save(backend);
        self.finish_project_change(change, result)
    }

    pub(crate) fn finish_project_change(
        &mut self,
        change: ProjectLimitChange,
        result: Result<(), BackendError>,
    ) -> bool {
        if self.snapshot_seq != change.seq {
            if let Err(err) = &result
                && self.connected
            {
                self.refusal_error = Some(err.to_string());
            }
            return result.is_ok() && self.instances.project_delegation == change.projects;
        }
        match result {
            Ok(()) => {
                self.snapshot_seq = self.snapshot_seq.wrapping_add(1);
                self.instances.project_delegation = change.projects;
                self.settings_saved("Saved project delegation limits.".into());
                true
            }
            Err(err) => {
                self.handle_backend_error(err);
                false
            }
        }
    }

    pub(crate) fn set_delegation_when(&mut self, when: DelegationWhen, backend: &dyn LeverBackend) -> bool {
        let next = DelegationSettings {
            when,
            ..self.instances.delegation.clone()
        };
        self.save_delegation(next, backend)
    }

    pub(crate) fn set_delegate_limit(&mut self, limit: DelegateLimit, value: u8, backend: &dyn LeverBackend) -> bool {
        let mut next = self.instances.delegation.clone();
        match limit {
            DelegateLimit::Levels => next.levels = value,
            DelegateLimit::AtOnce => next.active = value,
            DelegateLimit::PerProject => next.per_project = value,
        }
        self.save_delegation(next, backend)
    }

    pub(crate) fn set_project_limit(&mut self, id: &str, limit: Option<u8>, backend: &dyn LeverBackend) -> bool {
        let mut next = self.instances.delegation.clone();
        match limit {
            Some(value) => next.project_limits.insert(id.to_owned(), value),
            None => next.project_limits.remove(id),
        };
        self.save_delegation(next, backend)
    }

    pub(crate) fn set_resource_limit(
        &mut self,
        project: Option<&str>,
        resource: Resource,
        limit: Option<crowbar_protocol::lever::ResourceLimit>,
        backend: &dyn LeverBackend,
    ) -> bool {
        let mut next = self.instances.delegation.clone();
        let limits = match resource {
            Resource::Cpu => &mut next.resources.cpu_percent,
            Resource::Memory => &mut next.resources.memory_mib,
        };
        match (project, limit) {
            (Some(id), Some(value)) => {
                limits.projects.insert(id.to_owned(), value);
            }
            (Some(id), None) => {
                limits.projects.remove(id);
            }
            (None, Some(value)) => limits.default = value,
            (None, None) => return false,
        }
        if !self.save_delegation(next, backend) {
            return false;
        }
        self.settings_saved("Saved resource limits. Check Activity for enforcement.".into());
        true
    }

    pub(crate) fn allow_delegation(&mut self, id: &str, allow: bool, backend: &dyn LeverBackend) -> bool {
        if self.instance(id).is_none() {
            return false;
        }
        let mut next = self.instances.delegation.clone();
        if allow {
            next.disabled.remove(id);
        } else {
            next.disabled.insert(id.to_owned());
        }
        self.save_delegation(next, backend)
    }

    fn save_delegation(&mut self, next: DelegationSettings, backend: &dyn LeverBackend) -> bool {
        if !self.require_connected() || self.instances.settings_error.is_some() {
            return false;
        }
        self.refusal_error = None;
        match backend.set_delegation(self.instances.delegation.clone(), next.clone()) {
            Ok(()) => {
                self.snapshot_seq = self.snapshot_seq.wrapping_add(1);
                self.instances.delegation = next;
                self.settings_saved("Saved delegation settings.".into());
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
                self.instances.titles = saved;
                self.settings_saved("Saved thread title settings.".into());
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
        if let Some(run) = self.install.running() {
            self.confirm = Some(PendingConfirm::StopInstallClose {
                name: run.expected.name.clone(),
            });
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
    kind.default_accent()
}

pub(crate) fn config_folder_hint(kind: HarnessKind) -> &'static str {
    if kind.can_share_signin_across_folders() {
        "Separate folders can still share a sign-in."
    } else {
        "Blank uses the default folder."
    }
}

pub(crate) fn state_label(status: &HarnessInstanceStatus) -> String {
    match status.state {
        InstanceState::Off if !status.installed => "Off, not installed".into(),
        InstanceState::Off => "Off".into(),
        InstanceState::NotInstalled if status.config.enabled => "Install needed".into(),
        InstanceState::NotInstalled => "Off, not installed".into(),
        InstanceState::CheckingSignIn => "Checking sign-in…".into(),
        InstanceState::SignInUnknown => "Sign-in unknown".into(),
        InstanceState::NotSignedIn => "Not signed in".into(),
        InstanceState::SignedIn => match status.signed_in_as.as_deref() {
            Some(who) if !who.trim().is_empty() => format!("Signed in as {who}"),
            _ => "Signed in".into(),
        },
        InstanceState::Ready if status.config.kind.offers_signin() => "Installed".into(),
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
