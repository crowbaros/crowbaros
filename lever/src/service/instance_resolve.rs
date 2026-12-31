//! Harness instance resolution, configuration/secret loading, and status snapshots.

use super::Service;
use super::wire::{ACTIVITY, Broadcast, RequestOutcome, error_outcome};
use crate::factory;
use crate::harness::{HarnessConfig, ModelCatalog};
use crate::keyring::{KEYRING_LOCKED_DETAIL, KeyringError};
use crate::probe::ProbeResult;
use crate::settings;
use crate::store::{BranchLimits, PendingMoveSnapshot, PendingMoveTarget, ThreadMeta};
use crowbar_protocol::lever::{
    DelegationSettings, ErrorCode, HarnessInfo, HarnessInstanceConfig, HarnessInstanceStatus, HarnessKind,
    InstanceModelsConfig, InstanceState, InstancesSnapshot, LastPick, ModelInfo, NewThreadStart, PendingMoveWire,
    ProjectDelegation, SecretValue,
};

pub(super) type LaunchSecrets = Vec<(String, SecretValue)>;

pub(super) fn permits_mode(kind: HarnessKind, mode: &str) -> bool {
    crate::harness::is_mode(mode)
        && kind.configured_access() == crowbar_protocol::lever::AccessMode::parse(mode).is_some()
        && kind.permits_mode(mode)
}

pub(super) enum InstanceUse {
    Work,
    Send,
    ActiveTurn,
    Saved,
    Access,
}

impl Service {
    pub(super) fn refuse_if_settings_error(&self, is_person: bool) -> Option<RequestOutcome> {
        self.instances.settings_error().map(|err| {
            if !is_person {
                return error_outcome(ErrorCode::SettingsError, super::instances::SURFACE_SETTINGS_ERROR);
            }
            error_outcome(
                ErrorCode::SettingsError,
                &format!("Fix Lever's settings file before changing settings: {err}"),
            )
        })
    }

    /// Whether an instance supports free hosted Models and has them turned on.
    pub(super) fn free_hosted_models_for(&self, instance_id: &str) -> bool {
        self.instance_config(instance_id).is_some_and(offers_free_hosted_models)
    }

    pub(super) fn background_compaction_for(&self, instance_id: &str) -> Option<bool> {
        let version = self
            .instances
            .probe_of(instance_id)
            .and_then(|probe| probe.version.as_deref());
        factory::background_compaction(self.instance_config(instance_id)?, version)
    }

    pub(super) fn instances_broadcast(&self) -> Broadcast {
        Broadcast {
            thread_id: ACTIVITY.to_string(),
            message: crowbar_protocol::lever::Event::Instances(self.instances_snapshot()).into(),
        }
    }

    /// Builds the wire status of one instance from its config + latest probe.
    pub(super) fn instance_status(&self, inst: &HarnessInstanceConfig) -> HarnessInstanceStatus {
        let probe = self.instances.probe_of(&inst.id).cloned().unwrap_or(if !inst.enabled {
            ProbeResult {
                confirmed_by: None,
                account: None,
                installed: false,
                state: InstanceState::Off,
                version: None,
                signed_in_as: None,
                state_detail: None,
                sensitive_env_set: Vec::new(),
                keyring_locked: !inst.sensitive_env.is_empty(),
                keyring_probed: inst.sensitive_env.is_empty(),
            }
        } else {
            ProbeResult {
                confirmed_by: None,
                account: None,
                installed: true,
                state: factory::describe(inst.kind).unknown_signin_state(),
                version: None,
                signed_in_as: None,
                state_detail: None,
                sensitive_env_set: Vec::new(),
                keyring_locked: !inst.sensitive_env.is_empty(),
                keyring_probed: inst.sensitive_env.is_empty(),
            }
        });
        let mut state = probe.state;
        let mut state_detail = probe.state_detail;
        let keyring_locked = !inst.sensitive_env.is_empty() && probe.keyring_locked;
        if inst.enabled
            && keyring_locked
            && !matches!(
                state,
                InstanceState::NotInstalled | InstanceState::UnsupportedVersion | InstanceState::Off
            )
        {
            state = InstanceState::Locked;
            if state_detail.is_none() {
                state_detail = Some(KEYRING_LOCKED_DETAIL.to_string());
            }
        }
        if factory::describe(inst.kind).live_models_imply_signin
            && state == InstanceState::NotSignedIn
            && self.instance_provider_models_seen(&inst.id)
        {
            state = InstanceState::SignedIn;
        }
        if state == InstanceState::NotSignedIn && self.instances.checking_sign_in(&inst.id) {
            state = InstanceState::CheckingSignIn;
        }
        let sensitive_env_set = if keyring_locked {
            Vec::new()
        } else {
            probe
                .sensitive_env_set
                .into_iter()
                .filter(|k| inst.sensitive_env.contains(k))
                .collect()
        };
        HarnessInstanceStatus {
            config: inst.clone(),
            builtin: settings::is_builtin(inst),
            installed: probe.installed,
            state,
            version: probe.version,
            signed_in_as: probe.signed_in_as,
            state_detail,
            sensitive_env_set,
            keyring_locked,
        }
    }

    /// Full snapshot returned by `instances`, `check-instances`, and `Event::Instances`.
    pub(super) fn instances_snapshot(&self) -> InstancesSnapshot {
        let settings = self.instances.settings();
        let instances = settings
            .instances
            .iter()
            .map(|inst| self.instance_status(inst))
            .collect();
        InstancesSnapshot {
            instances,
            new_thread: settings.new_thread.clone(),
            last_pick: self.instances.last_pick().clone(),
            titles: settings.titles.clone(),
            delegation: settings.delegation.clone(),
            project_delegation: settings.project_delegation.clone(),
            copy_retention: self.copy_retention(),
            settings_path: self.instances.settings_path(),
            settings_error: self.instances.settings_error().map(str::to_string),
        }
    }

    /// Enabled instances formatted as `HarnessInfo` entries for `status`.
    pub(super) fn enabled_harness_infos(&self) -> Vec<HarnessInfo> {
        self.instances
            .settings()
            .enabled_instances()
            .map(|inst| {
                let st = self.instance_status(inst);
                HarnessInfo {
                    id: inst.id.clone(),
                    name: inst.name.clone(),
                    kind: Some(inst.kind),
                    accent: (!inst.accent.is_empty()).then(|| inst.accent.clone()),
                    state: Some(st.state),
                }
            })
            .collect()
    }

    pub(super) fn project_delegation(&self) -> &[ProjectDelegation] {
        &self.instances.settings().project_delegation
    }

    pub(super) fn project_budgets(&self) -> Option<&crowbar_protocol::lever::ProjectBudgets> {
        self.instances.project_budgets()
    }

    pub(super) fn copy_retention(&self) -> crowbar_protocol::lever::CopyRetention {
        if self.instances.settings_error().is_some() {
            return crowbar_protocol::lever::CopyRetention::Forever;
        }
        self.instances.settings().copy_retention
    }

    pub(super) fn delegation_settings(&self) -> Option<&DelegationSettings> {
        if self.instances.settings_error().is_some() {
            return None;
        }
        Some(&self.instances.settings().delegation)
    }

    pub(super) fn branch_limits(&self) -> BranchLimits {
        BranchLimits::from(&self.instances.settings().delegation)
    }

    pub(super) fn instances_for_query(&self, id: Option<&str>) -> Result<&[HarnessInstanceConfig], RequestOutcome> {
        match id {
            Some(id) => self
                .instance_config(id)
                .map(std::slice::from_ref)
                .ok_or_else(|| error_outcome(ErrorCode::NoInstance, &format!("There is no harness instance '{id}'."))),
            None => Ok(&self.instances.settings().instances),
        }
    }

    pub(super) fn shared_mcp_servers(&self, exe: &std::path::Path, instance: &str) -> Vec<crate::mcp::McpServerSpec> {
        let cache = self.instances.mcp_cache();
        self.instances
            .settings()
            .mcp_servers
            .iter()
            .filter(|server| server.offered_to(instance))
            .filter_map(|server| {
                let mut spec = crate::shared_mcp::registration(exe, server)?;
                cache.register(&mut spec);
                Some(spec)
            })
            .collect()
    }

    pub(super) fn instance_config(&self, id: &str) -> Option<&HarnessInstanceConfig> {
        self.instances.settings().instance(id)
    }

    pub(super) fn enabled_instances(&self) -> impl Iterator<Item = &HarnessInstanceConfig> {
        self.instances.settings().enabled_instances()
    }

    pub(super) fn definition_context(
        &self,
        instance: &str,
        project: Option<String>,
    ) -> crowbar_protocol::lever::DefinitionContext {
        crowbar_protocol::lever::DefinitionContext {
            machine: self.instances.settings().machine.clone(),
            harness: Some(instance.into()),
            project,
        }
    }

    pub(super) fn skill_targets(&self) -> Option<crate::skills::SkillsSync> {
        self.instances.skills()
    }

    /// Returns the cached per-adapter continuation key for a configured instance.
    pub(super) fn continuation_key_for_instance(&self, instance_id: &str) -> Option<String> {
        self.instances.continuation_key(instance_id).map(str::to_string)
    }

    /// Returns `(peer_instance_ids, continuation_key)` for all configured
    /// instances sharing `instance_id`'s continuation key (always including
    /// `instance_id` itself).
    pub(super) fn continuation_peers(&self, instance_id: &str) -> (Vec<String>, String) {
        self.instances.continuation_peers(instance_id)
    }

    /// Resolves a configured runnable instance whose current store matches
    /// `expected_key`, preferring `preferred_id` when its current key matches.
    pub(super) fn runnable_instance_for_continuation_key(
        &self,
        preferred_id: &str,
        expected_key: Option<&str>,
    ) -> Option<String> {
        let Some(key) = expected_key.filter(|s| !s.is_empty()) else {
            return self
                .resolve_session_instance(preferred_id, None)
                .ok()
                .map(|_| preferred_id.to_string());
        };
        if self.instances.continuation_key(preferred_id) == Some(key)
            && self.resolve_session_instance(preferred_id, None).is_ok()
        {
            return Some(preferred_id.to_string());
        }
        self.instances
            .instances_matching_continuation_key(key)
            .into_iter()
            .find(|id| self.resolve_session_instance(id, None).is_ok())
    }

    /// The working directory whose Models a thread in `cwd` on `instance_id`
    /// is offered: `cwd` itself when the instance's harness reads its Models
    /// per directory, and otherwise, or with none, the person's home.
    pub(super) fn models_dir(&self, instance_id: &str, cwd: Option<&str>) -> String {
        let follows = self
            .instance_config(instance_id)
            .is_some_and(|inst| factory::describe(inst.kind).models_follow_cwd);
        match cwd.filter(|c| follows && !c.is_empty()) {
            Some(cwd) => cwd.to_string(),
            None => super::wire::default_cwd(),
        }
    }

    /// Static fallback list of modes known to `instance_id`'s adapter kind.
    pub(super) fn instance_known_modes(&self, instance_id: &str) -> &'static [&'static str] {
        self.instance_config(instance_id)
            .map_or(&[], |inst| factory::describe(inst.kind).known_modes)
    }

    /// Resolves the continuation key of `meta`'s owning session instance,
    /// treating the persisted column as authoritative for existing sessions so
    /// repointing an instance later cannot misclassify which store owns the
    /// session, and falling back to live config before a thread has a session.
    pub(super) fn effective_session_continuation_key(&self, meta: &ThreadMeta) -> Option<String> {
        meta.session_continuation_key
            .clone()
            .filter(|s| !s.is_empty())
            .or_else(|| self.continuation_key_for_instance(meta.session_owner()))
    }

    /// Builds a wire [`PendingMoveWire`] from a persisted snapshot and target
    /// thread metadata, enriching target kind/accent/name from live config.
    pub(super) fn pending_move_wire(
        &self,
        snapshot: &PendingMoveSnapshot,
        target_instance: &str,
        target_harness_name: &str,
        target_model: Option<&str>,
        target_mode: &str,
    ) -> PendingMoveWire {
        let target_cfg = self.instance_config(target_instance);
        let resolved_name = self.resolve_thread_harness_name(target_instance, Some(target_harness_name));
        let mut wire = snapshot.to_wire(PendingMoveTarget {
            instance: target_instance,
            harness_name: &resolved_name,
            kind: target_cfg.map(|c| c.kind),
            accent: target_cfg.map(|c| c.accent.as_str()).filter(|s| !s.is_empty()),
            model: target_model,
            mode: target_mode,
        });
        if let Some(from_cfg) = self.instance_config(&snapshot.from_instance) {
            if wire.from_kind.is_none() {
                wire.from_kind = Some(from_cfg.kind);
            }
            if wire.from_accent.is_none() && !from_cfg.accent.is_empty() {
                wire.from_accent = Some(from_cfg.accent.clone());
            }
            if wire.from_harness_name == snapshot.from_instance && !from_cfg.name.is_empty() {
                wire.from_harness_name.clone_from(&from_cfg.name);
            }
        }
        wire
    }

    /// Whether `thread_id`'s current target harness instance is runnable right
    /// now (without blocking on D-Bus).
    pub(super) fn is_thread_instance_runnable(&self, thread_id: &str) -> bool {
        self.thread_instance_allows(thread_id, InstanceUse::Send)
    }

    pub(super) fn can_continue_turn(&self, thread_id: &str) -> bool {
        self.thread_instance_allows(thread_id, InstanceUse::ActiveTurn)
    }

    fn thread_instance_allows(&self, thread_id: &str, purpose: InstanceUse) -> bool {
        let Ok(Some(meta)) = self.recorded().meta(thread_id) else {
            return false;
        };
        self.resolve_instance(&meta.harness_instance, true, Some(&meta.harness_name), purpose)
            .is_ok()
    }

    /// Resolves a launch-ready [`HarnessConfig`] for `id`, reading any
    /// `sensitive_env` values from the keyring right before spawning.
    pub(super) fn resolve_harness_config(&self, id: &str) -> Result<HarnessConfig, KeyringError> {
        self.resolve_harness_config_and_keys(id, None).map(|(config, _)| config)
    }

    pub(super) fn read_launch_config(
        &mut self,
        id: &str,
        secrets: Option<LaunchSecrets>,
    ) -> Result<(HarnessConfig, bool), KeyringError> {
        let (config, keys) = self.resolve_harness_config_and_keys(id, secrets)?;
        let changed = keys.is_some_and(|keys| self.instances.record_launch_keys(id, keys));
        Ok((config, changed))
    }

    fn resolve_harness_config_and_keys(
        &self,
        id: &str,
        secrets: Option<LaunchSecrets>,
    ) -> Result<(HarnessConfig, Option<Vec<String>>), KeyringError> {
        let Some(inst) = self.instance_config(id) else {
            return Err(KeyringError::Failed(format!(
                "Harness instance '{id}' is not configured."
            )));
        };
        if inst.sensitive_env.is_empty() {
            return Ok((settings::to_harness_config(inst), None));
        }
        let secrets = match secrets {
            Some(values) => values,
            None => self.instances.secret_env(inst)?,
        };
        let config = settings::to_harness_config_with_secrets(inst, &secrets);
        let keys = secrets.into_iter().map(|(key, _)| key).collect();
        Ok((config, Some(keys)))
    }

    /// Returns the ID of the default instance when a client omits `instance`.
    /// Preference order:
    /// 1. Configured `new_thread.instance` (if present and enabled).
    /// 2. `last_pick.instance` (if still present and enabled).
    /// 3. First enabled instance in settings.
    pub(super) fn default_instance_id(&self) -> Option<String> {
        let settings = self.instances.settings();
        if let Some(id) = settings.new_thread.instance.as_deref()
            && settings.instance(id).is_some_and(|i| i.enabled)
        {
            return Some(id.to_string());
        }
        if let Some(id) = self.instances.last_pick().instance.as_deref()
            && settings.instance(id).is_some_and(|i| i.enabled)
        {
            return Some(id.to_string());
        }
        settings.enabled_instances().next().map(|i| i.id.clone())
    }

    /// Resolves the target OpenCode instance for `set-free-models` when no
    /// `instance` is specified: prefers the active default instance if it is an
    /// enabled OpenCode, else built-in `opencode` if enabled, else any enabled
    /// OpenCode, else built-in `opencode`, else any OpenCode.
    pub(super) fn default_opencode_instance_id(&self) -> Option<String> {
        let settings = self.instances.settings();
        let supports_free = |i: &HarnessInstanceConfig| factory::describe(i.kind).supports_free_hosted_models;
        if let Some(id) = self.default_instance_id()
            && settings.instance(&id).is_some_and(|i| i.enabled && supports_free(i))
        {
            return Some(id);
        }
        if settings
            .instance(settings::OPENCODE_INSTANCE_ID)
            .is_some_and(|i| i.enabled && supports_free(i))
        {
            return Some(settings::OPENCODE_INSTANCE_ID.to_string());
        }
        settings
            .instances
            .iter()
            .find(|i| supports_free(i) && i.enabled)
            .or_else(|| {
                settings
                    .instance(settings::OPENCODE_INSTANCE_ID)
                    .filter(|i| supports_free(i))
            })
            .or_else(|| settings.instances.iter().find(|i| supports_free(i)))
            .map(|i| i.id.clone())
    }

    /// Resolves an instance ID that is ready to run a harness process using
    /// cached probe state (never blocking Lever's `poll(2)` loop on D-Bus), or
    /// returns a clear refusal explaining why it cannot run.
    pub(super) fn resolve_runnable_instance(
        &self,
        id: &str,
        for_existing_thread: bool,
        recorded_name: Option<&str>,
    ) -> Result<HarnessInstanceConfig, RequestOutcome> {
        self.resolve_instance(id, for_existing_thread, recorded_name, InstanceUse::Work)
    }

    /// Like [`Self::resolve_runnable_instance`], but for `send`, which reads
    /// the keyring right before creating the thread/turn when launching a
    /// harness. Allows proceeding if the cached `Locked` state came only from
    /// an unprobed `quick_probe` at startup so `send` does not falsely fail
    /// while the initial probe finishes.
    pub(super) fn resolve_send_instance(
        &self,
        id: &str,
        for_existing_thread: bool,
        recorded_name: Option<&str>,
    ) -> Result<HarnessInstanceConfig, RequestOutcome> {
        self.resolve_instance(id, for_existing_thread, recorded_name, InstanceUse::Send)
    }

    pub(super) fn resolve_session_instance(
        &self,
        id: &str,
        recorded_name: Option<&str>,
    ) -> Result<HarnessInstanceConfig, RequestOutcome> {
        self.resolve_instance(id, true, recorded_name, InstanceUse::Saved)
    }

    pub(super) fn resolve_saved_offer(&self, id: &str) -> Result<HarnessInstanceConfig, RequestOutcome> {
        self.resolve_instance(id, false, None, InstanceUse::Saved)
    }

    pub(super) fn resolve_access_instance(&self, id: &str) -> Result<HarnessInstanceConfig, RequestOutcome> {
        self.resolve_instance(id, false, None, InstanceUse::Access)
    }

    pub(super) fn resolve_instance(
        &self,
        id: &str,
        for_existing_thread: bool,
        recorded_name: Option<&str>,
        purpose: InstanceUse,
    ) -> Result<HarnessInstanceConfig, RequestOutcome> {
        let Some(inst) = self.instance_config(id) else {
            if for_existing_thread {
                let label = recorded_name.unwrap_or(id);
                return Err(error_outcome(
                    ErrorCode::InstanceRemoved,
                    &format!("This thread's harness '{label}' was removed."),
                ));
            }
            return Err(error_outcome(
                ErrorCode::NoInstance,
                &format!("There is no harness instance '{id}'."),
            ));
        };
        if !inst.enabled {
            let msg = if for_existing_thread {
                format!("This thread's harness '{}' is switched off.", inst.name)
            } else {
                format!("Harness instance '{}' is switched off.", inst.name)
            };
            return Err(error_outcome(ErrorCode::InstanceOff, &msg));
        }
        let st = self.instance_status(inst);
        let keyring_probed = self.instances.keyring_probed(inst);
        match st.state {
            InstanceState::NotInstalled => {
                return Err(error_outcome(
                    ErrorCode::NotInstalled,
                    &format!("Harness instance '{}' is not installed ({}).", inst.name, inst.program),
                ));
            }
            InstanceState::UnsupportedVersion => {
                let detail = st
                    .state_detail
                    .unwrap_or_else(|| format!("Harness instance '{}' is an unsupported version.", inst.name));
                return Err(error_outcome(ErrorCode::UnsupportedVersion, &detail));
            }
            InstanceState::Locked => {
                if keyring_probed || matches!(purpose, InstanceUse::Work | InstanceUse::Saved) {
                    return Err(error_outcome(
                        ErrorCode::Locked,
                        &format!(
                            "Harness instance '{}' is locked until the keyring is unlocked.",
                            inst.name
                        ),
                    ));
                }
            }
            InstanceState::Off => {
                return Err(error_outcome(
                    ErrorCode::InstanceOff,
                    &format!("Harness instance '{}' is switched off.", inst.name),
                ));
            }
            InstanceState::SignInUnknown if matches!(purpose, InstanceUse::Work | InstanceUse::Send) => {
                return Err(error_outcome(ErrorCode::Refused, crate::probe::SIGN_IN_UNKNOWN));
            }
            InstanceState::CheckingSignIn
            | InstanceState::SignInUnknown
            | InstanceState::NotSignedIn
            | InstanceState::SignedIn
            | InstanceState::Ready => {}
        }
        Ok(inst.clone())
    }

    /// Resolves the display name of a thread's harness instance (preferring
    /// the current instance's name if present, else the recorded name).
    pub(super) fn resolve_thread_harness_name(&self, instance_id: &str, stored_name: Option<&str>) -> String {
        self.instance_config(instance_id)
            .map(|inst| inst.name.as_str())
            .or(stored_name)
            .unwrap_or(instance_id)
            .to_string()
    }

    /// Resolves which instance a query op (`models`, `efforts`, `commands`)
    /// targets: explicit `instance` field, else default instance.
    pub(super) fn resolve_query_instance(
        &self,
        requested: Option<&str>,
    ) -> Result<HarnessInstanceConfig, RequestOutcome> {
        self.resolve_runnable_instance(&self.query_instance_id(requested)?, false, None)
    }

    pub(super) fn query_instance_id(&self, requested: Option<&str>) -> Result<String, RequestOutcome> {
        requested
            .map(str::to_owned)
            .or_else(|| self.default_instance_id())
            .ok_or_else(|| error_outcome(ErrorCode::NoHarness, "No harness is available."))
    }

    pub(super) fn last_pick(&self) -> &LastPick {
        self.instances.last_pick()
    }

    pub(super) fn new_thread_start(&self) -> &NewThreadStart {
        &self.instances.settings().new_thread
    }

    /// Applies an instance's Model customizations (added Models, hidden
    /// filter, starred flag, and custom ordering) to a raw harness catalog.
    pub(super) fn customized_models_for(
        &self,
        instance_id: &str,
        catalog: &ModelCatalog,
        include_hidden: bool,
    ) -> Vec<ModelInfo> {
        let instance = self.instance_config(instance_id).map(|i| (i.kind, &i.models));
        customized_models(instance, catalog, include_hidden)
    }
}

pub(super) fn offers_free_hosted_models(instance: &HarnessInstanceConfig) -> bool {
    factory::describe(instance.kind).supports_free_hosted_models && instance.free_hosted_models
}

pub(super) fn customized_models(
    instance: Option<(HarnessKind, &InstanceModelsConfig)>,
    catalog: &ModelCatalog,
    include_hidden: bool,
) -> Vec<ModelInfo> {
    let has_none = instance.is_none_or(|(kind, _)| factory::describe(kind).typed_switch.is_none());
    let switches = |id: &str| catalog.switches.get(id).cloned().or(has_none.then(Vec::new));
    let mut models: Vec<ModelInfo> = catalog
        .models
        .iter()
        .map(|m| ModelInfo {
            auto_unavailable: m.auto_unavailable,
            id: m.id.clone(),
            name: m.name.clone(),
            provider: m.provider.as_ref().map(|(id, _)| id.clone()),
            provider_name: m.provider.as_ref().map(|(_, name)| name.clone()),
            starred: false,
            added: false,
            switches: switches(&m.id),
        })
        .collect();
    let Some(cfg) = instance.map(|(_, models)| models) else {
        return models;
    };
    for added in &cfg.added {
        if !models.iter().any(|m| m.id == added.id) {
            models.push(ModelInfo {
                auto_unavailable: false,
                id: added.id.clone(),
                name: added.name.clone(),
                provider: added.provider.clone(),
                provider_name: added.provider_name.clone(),
                starred: false,
                added: true,
                switches: switches(&added.id),
            });
        }
    }
    if !include_hidden && !cfg.hidden.is_empty() {
        models.retain(|m| !cfg.hidden.iter().any(|h| h == &m.id));
    }
    for m in &mut models {
        if cfg.starred.iter().any(|s| s == &m.id) {
            m.starred = true;
        }
    }
    if !cfg.order.is_empty() {
        let mut ordered = Vec::with_capacity(models.len());
        for id in &cfg.order {
            if let Some(pos) = models.iter().position(|m| &m.id == id) {
                ordered.push(models.remove(pos));
            }
        }
        ordered.extend(models);
        models = ordered;
    }
    models
}

#[cfg(test)]
mod tests {
    use crate::factory::ProductionHarnessFactory;
    use crate::keyring::MemoryKeyring;
    use crate::log::Log;
    use crate::probe::SystemInstanceProber;
    use crate::service::Service;
    use crate::settings::SettingsManager;
    use crate::store::{BranchLimits, Store};
    use std::time::Duration;

    #[test]
    fn a_settings_file_that_breaks_keeps_the_persons_limits_on_delegates() {
        let dir = std::env::temp_dir().join(format!("crowbar-limits-{}", crate::sys::random_hex(8)));
        std::fs::create_dir(&dir).unwrap();
        let file = dir.join("lever.json");
        let lowered = r#"{"version":5,"instances":[],"delegation":{"levels":1,"active":2}}"#;
        std::fs::write(&file, lowered).unwrap();
        let mut log = Log::open(dir.join("lever.log")).unwrap();
        let keyring = MemoryKeyring::unlocked();
        let mut service = Service::with_settings(
            Store::open(&dir.join("lever.sqlite"), 1).unwrap(),
            SettingsManager::from_file(file.clone()),
            Box::new(ProductionHarnessFactory),
            Box::new(SystemInstanceProber::new(keyring.clone())),
            keyring,
            None,
            dir.join("tools"),
            Duration::ZERO,
            Duration::ZERO,
            Duration::ZERO,
            Duration::ZERO,
        );
        let chosen = BranchLimits { levels: 1, active: 2 };
        assert_eq!(service.branch_limits(), chosen);
        std::fs::write(&file, "{").unwrap();
        service.settings_reloaded(&mut log);
        assert!(service.delegation_settings().is_none());
        assert_eq!(service.branch_limits(), chosen);
        drop(service);
        drop(log);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
