use super::super::providers::settings_changed;
use super::{ProjectCheck, ProjectResult, Service};
use crate::log::Log;
use crate::service::wire::{RequestOutcome, error_outcome};
use crate::settings::{self, LeverSettings};
use crowbar_protocol::lever::{
    CapabilityBackend, ErrorCode, ProjectCapabilityPolicy, ProjectCapabilityQuery, ProjectCapabilityRule,
    ProjectCapabilityScope, ProjectCapabilityStatus, is_valid_instance_id, is_valid_model_id,
};
use std::path::PathBuf;

pub(in crate::service) struct CapabilityFolders {
    revision: u64,
    pub(super) cwd: String,
    query: ProjectCapabilityQuery,
    paths: Vec<PathBuf>,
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
            || (query.instance.is_some() && (query.provider.is_some() || query.model.is_some()))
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
            paths: self
                .instances
                .settings()
                .project_capabilities
                .iter()
                .map(|r| PathBuf::from(&r.folder))
                .collect(),
        })
    }

    pub(in crate::service) fn checked_project_capability(
        &mut self,
        check: CapabilityFolders,
        result: &ProjectResult,
    ) -> Result<ProjectCapabilityStatus, RequestOutcome> {
        if !self.review_settings_current(check.revision) || self.instances.provider_keys.writing() {
            return Err(settings_changed());
        }
        let matched = result
            .matches()
            .filter(|flags| flags.len() == check.paths.len())
            .ok_or_else(unavailable_folder)?;
        if let Some(thread) = check.thread() {
            let folders = result.launch_folders().ok_or_else(unavailable_folder)?;
            self.checked_thread_folder(thread, &check.cwd, folders, result.checked_copy.as_ref())?;
            if !self.session_matches_folders(thread, folders) {
                return Err(unavailable_folder());
            }
        }
        Ok(self
            .capabilities()
            .project_image_status(check.cwd, &check.query, matched))
    }
}
