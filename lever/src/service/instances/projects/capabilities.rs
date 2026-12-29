use super::super::providers::settings_changed;
use super::{CheckedCopy, Folder, ProjectCheck, ProjectResult, Service, destination_folders, resolve};
use crate::log::Log;
use crate::service::wire::{RequestOutcome, default_cwd, error_outcome};
use crate::settings::{self, LeverSettings};
use crowbar_protocol::lever::{
    CapabilityAvailability, CapabilityBackend, ErrorCode, ProjectCapabilityPolicy, ProjectCapabilityQuery,
    ProjectCapabilityRule, ProjectCapabilityScope, ProjectCapabilityStatus, is_valid_instance_id, is_valid_model_id,
};
use std::path::PathBuf;

#[derive(Clone)]
pub(in crate::service) struct CapabilityFolders {
    revision: u64,
    pub(super) cwd: String,
    query: ProjectCapabilityQuery,
    paths: Vec<PathBuf>,
}

pub(in crate::service) struct ImageScope {
    pub(in crate::service) limit: Option<ProjectCapabilityRule>,
    folders: CapabilityFolders,
    matched: Vec<bool>,
    session: Vec<Folder>,
    reserved: Vec<Folder>,
    copy: Option<CheckedCopy>,
    process: Option<PathBuf>,
}

impl ImageScope {
    pub(in crate::service) fn prompt_check(&self, run: u64) -> ProjectCheck {
        ProjectCheck::ImagePrompt {
            run,
            folders: Box::new(self.folders.clone()),
            matched: self.matched.clone(),
        }
    }

    pub(in crate::service) fn current_on_worker(&self) -> bool {
        let paths = &self.folders.paths;
        let cwd = &self.folders.cwd;
        let Some(mut checked) = resolve(Some(cwd.into()), paths, false, self.process.clone()) else {
            return false;
        };
        let current = destination_folders(
            cwd,
            &PathBuf::from(default_cwd()),
            &self.reserved,
            self.copy.as_ref(),
            paths,
            Some(&mut checked),
        );
        current.is_ok_and(|folders| folders.session == self.session) && checked.matches == self.matched
    }
}

impl CapabilityFolders {
    pub(super) fn thread(&self) -> Option<&str> {
        match &self.query.scope {
            ProjectCapabilityScope::Thread(thread) => Some(thread),
            ProjectCapabilityScope::Folder(_) => None,
        }
    }

    pub(super) fn folders(&self) -> (Option<PathBuf>, Vec<PathBuf>) {
        (Some(PathBuf::from(&self.cwd)), self.paths.clone())
    }
}

fn unavailable_folder() -> RequestOutcome {
    error_outcome(
        ErrorCode::ProjectError,
        "Lever could not verify all folders. Check the project and the folders with image generation limits.",
    )
}

fn known_targets(settings: &LeverSettings, policy: &ProjectCapabilityPolicy) -> bool {
    let previous = settings
        .project_capabilities
        .iter()
        .find(|saved| saved.folder == policy.folder);
    let known = |backend, id: &str| {
        previous.is_some_and(|saved| saved.image_generation.permits(backend, id))
            || match backend {
                CapabilityBackend::Provider => settings.provider(id).is_some(),
                CapabilityBackend::Harness => settings.instance(id).is_some(),
            }
    };
    match &policy.image_generation {
        ProjectCapabilityRule::Off {} => true,
        ProjectCapabilityRule::Provider { provider, .. } => known(CapabilityBackend::Provider, provider),
        ProjectCapabilityRule::Harness { instance } => known(CapabilityBackend::Harness, instance),
        ProjectCapabilityRule::Allow { providers, harnesses } => {
            providers.iter().all(|id| known(CapabilityBackend::Provider, id))
                && harnesses.iter().all(|id| known(CapabilityBackend::Harness, id))
        }
    }
}

impl Service {
    pub(in crate::service) fn has_project_capabilities(&self) -> bool {
        !self.instances.settings().project_capabilities.is_empty()
    }

    pub(in crate::service) fn handle_set_project_capabilities(
        &mut self,
        peer: u64,
        expected: Vec<ProjectCapabilityPolicy>,
        projects: Vec<ProjectCapabilityPolicy>,
    ) -> RequestOutcome {
        if let Err(message) = settings::validate_project_capabilities(&projects) {
            return error_outcome(ErrorCode::InvalidRequest, &message);
        }
        let settings = self.instances.settings();
        if expected != settings.project_capabilities {
            return settings_changed();
        }
        if !projects.iter().all(|policy| known_targets(settings, policy)) {
            return error_outcome(ErrorCode::NoInstance, "Choose a configured Provider or harness.");
        }
        self.check_project_folders(
            peer,
            ProjectCheck::SaveCapabilities {
                revision: self.project_revision(),
                expected,
                projects,
            },
        )
    }

    pub(in crate::service) fn save_project_capabilities(
        &mut self,
        peer: u64,
        revision: u64,
        expected: Vec<ProjectCapabilityPolicy>,
        projects: Vec<ProjectCapabilityPolicy>,
        checked: bool,
        log: &mut Log,
    ) -> RequestOutcome {
        if self.project_revision() != revision
            || self.instances.settings_error().is_some()
            || self.instances.provider_keys.writing()
            || self.instances.settings().project_capabilities != expected
        {
            return settings_changed();
        }
        if !checked {
            return unavailable_folder();
        }
        self.capabilities().commit_project_capabilities(peer, projects, log)
    }

    pub(in crate::service) fn project_capability_folders(
        &self,
        query: ProjectCapabilityQuery,
    ) -> Result<CapabilityFolders, RequestOutcome> {
        if query.provider.as_deref().is_some_and(|id| !is_valid_instance_id(id))
            || query.instance.as_deref().is_some_and(|id| !is_valid_instance_id(id))
            || query.model.as_deref().is_some_and(|id| !is_valid_model_id(id))
            || (query.instance.is_some() && query.provider.is_some())
            || (query.backend.is_some() && query.provider.is_none())
        {
            return Err(error_outcome(
                ErrorCode::InvalidRequest,
                "Choose one image generation target and a valid Model.",
            ));
        }
        let cwd = match &query.scope {
            ProjectCapabilityScope::Folder(folder) => folder.clone(),
            ProjectCapabilityScope::Thread(thread) => {
                self.recorded()
                    .meta(thread)
                    .map_err(|err| error_outcome(ErrorCode::StorageError, &err))?
                    .ok_or_else(|| error_outcome(ErrorCode::NoThread, "This thread is no longer available."))?
                    .cwd
            }
        };
        settings::validate_project_folder(&cwd)
            .map_err(|message| error_outcome(ErrorCode::InvalidRequest, &message))?;
        Ok(CapabilityFolders {
            revision: self.project_revision(),
            cwd,
            query,
            paths: self.project_capability_paths().collect(),
        })
    }

    pub(super) fn project_capability_paths(&self) -> impl Iterator<Item = PathBuf> {
        self.instances
            .settings()
            .project_capabilities
            .iter()
            .map(|r| PathBuf::from(&r.folder))
    }

    pub(in crate::service) fn launch_images_ready(&mut self, result: &ProjectResult) -> bool {
        let Some(matched) = result.image_matches.as_deref() else {
            return false;
        };
        if self.capabilities().provider_keys_busy()
            || matched.len() != self.instances.settings().project_capabilities.len()
        {
            return false;
        }
        let limit = self.project_image_limit(matched);
        self.capabilities().image_status(limit.as_ref()).state == CapabilityAvailability::Ready
    }

    pub(in crate::service) fn checked_project_capability(
        &mut self,
        check: CapabilityFolders,
        result: &ProjectResult,
    ) -> Result<ProjectCapabilityStatus, RequestOutcome> {
        let (matched, effective) = self.checked_capability_limit(&check, result)?;
        Ok(self
            .capabilities()
            .project_image_status(check.cwd, &check.query, matched, effective))
    }

    pub(in crate::service) fn checked_thread_image_offer(
        &mut self,
        folders: &CapabilityFolders,
        turn: u64,
        result: &ProjectResult,
    ) -> RequestOutcome {
        if folders
            .thread()
            .and_then(|thread| self.image_mode(thread, turn))
            .is_some()
            && let Ok((_, limit)) = self.checked_capability_limit(folders, result)
        {
            return self.thread_image_offer(turn, limit.as_ref());
        }
        Self::thread_image_reply(crowbar_protocol::lever::ThreadImageStatus::Unavailable)
    }

    pub(in crate::service) fn checked_image_scope(
        &self,
        folders: CapabilityFolders,
        result: ProjectResult,
    ) -> Result<ImageScope, RequestOutcome> {
        let (matched, limit) = self.checked_capability_limit(&folders, &result)?;
        let thread = folders.thread().ok_or_else(unavailable_folder)?;
        let process = self
            .thread_harness(thread)
            .and_then(crate::harness::Harness::session_process_cwd);
        let reserved = self
            .recorded()
            .reserved_project_folders()
            .map_err(|_| unavailable_folder())?;
        Ok(ImageScope {
            limit,
            matched: matched.to_vec(),
            session: result
                .destination
                .and_then(Result::ok)
                .ok_or_else(unavailable_folder)?
                .session,
            copy: result.checked_copy,
            reserved,
            process,
            folders,
        })
    }

    pub(in crate::service) fn checked_capability_limit<'a>(
        &self,
        check: &CapabilityFolders,
        result: &'a ProjectResult,
    ) -> Result<(&'a [bool], Option<ProjectCapabilityRule>), RequestOutcome> {
        if !self.project_settings_current(check.revision) || self.instances.provider_keys.writing() {
            return Err(settings_changed());
        }
        let matched = result
            .matches()
            .filter(|flags| flags.len() == check.paths.len())
            .ok_or_else(unavailable_folder)?;
        if let Some(thread) = check.thread() {
            let folders = result.checked_folders().ok_or_else(unavailable_folder)?;
            self.checked_thread_folder(thread, &check.cwd, folders.projects(), result.checked_copy.as_ref())?;
            let verify_session = !check.paths.is_empty() || self.session_catalog_folder(thread).is_some();
            if self.recorded().working_cwd(thread).is_some_and(|cwd| cwd != check.cwd)
                || (verify_session && !self.session_matches_folders(thread, &folders.session))
            {
                return Err(unavailable_folder());
            }
        }
        Ok((matched, self.project_image_limit(matched)))
    }

    fn project_image_limit(&self, matched: &[bool]) -> Option<ProjectCapabilityRule> {
        let rules = self
            .instances
            .settings()
            .project_capabilities
            .iter()
            .zip(matched)
            .filter_map(|(policy, applies)| applies.then_some(&policy.image_generation));
        ProjectCapabilityRule::effective(rules)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::factory::ProductionHarnessFactory;
    use crate::keyring::{Keyring, MemoryKeyring, ProviderKey};
    use crate::probe::SystemInstanceProber;
    use crate::settings::SettingsManager;
    use crate::store::Store;
    use crowbar_protocol::lever::{CapabilityTarget, ProviderConfig, ProviderKind, SecretValue};
    use std::time::Duration;

    #[test]
    fn a_linked_launch_cannot_count_an_unchecked_provider_as_unavailable() {
        let dir = tempfile::tempdir().unwrap();
        let keys = MemoryKeyring::unlocked();
        let provider = |name: &str, secret| ProviderConfig {
            id: name.into(),
            name: name.into(),
            kind: ProviderKind::OpenaiImages,
            base_url: Some("http://127.0.0.1:1".into()),
            api_key_secret: secret,
            default_model: Some("illustrator".into()),
            models: Vec::new(),
            enabled: true,
            allow_insecure_http: false,
        };
        let checked = provider("checked", Some("EXAMPLE".into()));
        let key = ProviderKey::for_provider(&checked).unwrap();
        keys.set_provider_secret(&key, &SecretValue::new("fixture")).unwrap();
        let mut settings = LeverSettings::default();
        settings.instances.clear();
        settings.providers = vec![provider("local", None), checked];
        settings.capabilities.image_generation = CapabilityTarget::Auto;
        let mut service = Service::with_settings(
            Store::open(&dir.path().join("lever.sqlite"), 1).unwrap(),
            SettingsManager::in_memory(settings),
            Box::new(ProductionHarnessFactory),
            Box::new(SystemInstanceProber::new(keys.clone())),
            keys,
            None,
            dir.path().join("tools"),
            Duration::ZERO,
            Duration::ZERO,
            Duration::ZERO,
            Duration::ZERO,
        );
        let result = ProjectResult {
            image_matches: Some(Vec::new()),
            ..Default::default()
        };
        assert!(service.capabilities().provider_keys_busy());
        assert!(service.check_linked_images(1, &result).is_err());
    }
}
