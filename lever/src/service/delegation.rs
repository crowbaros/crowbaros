use super::Service;
use super::wire::{RequestOutcome, error_outcome};
use crate::factory;
use crate::store::ThreadMeta;
use crowbar_protocol::lever::{
    AccessMode, ErrorCode, HarnessInstanceConfig, InstanceState, ProjectDelegation, Reply, Review, ReviewModel,
    ReviewStatus, ReviewTarget, WriteScope,
};
use std::path::{Path, PathBuf};

fn project_limits<'a>(
    rules: &'a [ProjectDelegation],
    cwd: &str,
    resolved: &[PathBuf],
) -> Option<Vec<&'a ProjectDelegation>> {
    if rules.is_empty() {
        return Some(Vec::new());
    }
    let (real, targets) = resolved.split_first()?;
    if targets.len() != rules.len() {
        return None;
    }
    let path = Path::new(cwd);
    let mut limits = Vec::new();
    for (rule, target) in rules.iter().zip(targets) {
        let folder = Path::new(&rule.folder);
        if path.starts_with(folder) || path.starts_with(target) || real.starts_with(folder) || real.starts_with(target)
        {
            limits.push(rule);
        }
    }
    Some(limits)
}

const REVIEW_ACCESS: AccessMode = AccessMode {
    writes: WriteScope::ReadOnly,
    review: Review::Never,
    automatic: false,
    network: false,
    exclude_tmp: false,
    exclude_tmpdir: false,
};

impl Service {
    pub(super) fn handle_tasks(&self, thread: &str, before: Option<u64>) -> RequestOutcome {
        match self.recorded().task_history(thread, before) {
            Ok(Some(history)) => RequestOutcome {
                reply: Some(Reply::Tasks(history).into()),
                subscribe: None,
                broadcasts: Vec::new(),
            },
            Ok(None) => error_outcome(ErrorCode::NoThread, "There is no such thread."),
            Err(err) => error_outcome(ErrorCode::StorageError, &err),
        }
    }

    pub(super) fn handle_review_targets(
        &mut self,
        peer: u64,
        thread: String,
        instance: Option<String>,
    ) -> RequestOutcome {
        let parent = match self.review_parent(&thread) {
            Ok(parent) => parent,
            Err(outcome) => return outcome,
        };
        let rules = self.project_delegation();
        if rules.is_empty() || self.delegation_settings().is_none() {
            return self.review_targets(&thread, instance.as_deref(), parent, Some(&[]));
        }
        if let Err(outcome) = self.instances_for_query(instance.as_deref()) {
            return outcome;
        }
        self.check_project_folders(
            peer,
            super::instances::ProjectCheck::Review {
                thread,
                instance,
                cwd: parent.cwd,
                rules: rules.to_vec(),
            },
        )
    }

    fn review_parent(&self, thread: &str) -> Result<ThreadMeta, RequestOutcome> {
        match self.recorded().meta(thread) {
            Ok(Some(parent)) => Ok(parent),
            Ok(None) => Err(error_outcome(ErrorCode::NoThread, "There is no such parent thread.")),
            Err(err) => Err(error_outcome(ErrorCode::StorageError, &err)),
        }
    }

    pub(super) fn checked_review_targets(
        &self,
        thread: &str,
        instance: Option<&str>,
        cwd: &str,
        rules: &[ProjectDelegation],
        resolved: Option<&[PathBuf]>,
    ) -> RequestOutcome {
        let parent = match self.review_parent(thread) {
            Ok(parent) => parent,
            Err(outcome) => return outcome,
        };
        let limits = resolved
            .filter(|_| parent.cwd == cwd && self.project_delegation() == rules)
            .and_then(|paths| project_limits(rules, cwd, paths));
        self.review_targets(thread, instance, parent, limits.as_deref())
    }

    fn review_targets(
        &self,
        thread: &str,
        instance: Option<&str>,
        parent: ThreadMeta,
        limits: Option<&[&ProjectDelegation]>,
    ) -> RequestOutcome {
        let compatible = match self.review_access_fits(thread, &parent) {
            Ok(fits) => fits,
            Err(err) => return error_outcome(ErrorCode::StorageError, &err),
        };
        let instances = match self.instances_for_query(instance) {
            Ok(instances) => instances,
            Err(outcome) => return outcome,
        };
        let targets = instances
            .iter()
            .map(|inst| self.review_target(inst, &parent.cwd, compatible, limits))
            .collect();
        let reply = Reply::ReviewTargets {
            thread: thread.into(),
            parent_mode: parent.mode,
            delegation: self.delegation_settings().map(|settings| settings.when),
            required_access: REVIEW_ACCESS.id(),
            targets,
        };
        RequestOutcome {
            reply: Some(reply.into()),
            subscribe: None,
            broadcasts: Vec::new(),
        }
    }

    fn review_access_fits(&self, thread: &str, parent: &ThreadMeta) -> Result<bool, String> {
        if parent.has_pending_move() || self.recorded().archived(thread)? {
            return Ok(false);
        }
        let Some(id) = self.resolve_thread_instance(parent) else {
            return Ok(false);
        };
        let Some(inst) = self.instance_config(&id) else {
            return Ok(false);
        };
        if !inst.kind.configured_access() {
            return Ok(parent.mode == "full-access");
        }
        Ok(
            AccessMode::parse(&parent.mode).is_some_and(|mode| REVIEW_ACCESS.within(mode))
                && self
                    .recorded()
                    .access_config(thread)?
                    .is_some_and(|(_, cwd)| cwd == parent.cwd),
        )
    }

    fn review_target(
        &self,
        inst: &HarnessInstanceConfig,
        cwd: &str,
        compatible: bool,
        limits: Option<&[&ProjectDelegation]>,
    ) -> ReviewTarget {
        let (status, models) = match self.review_models(inst, cwd, limits) {
            Err(status) => (status, Vec::new()),
            Ok(models) if !compatible => (ReviewStatus::IncompatibleAccess, models),
            Ok(models) => (ReviewStatus::Unverified, models),
        };
        ReviewTarget {
            instance: inst.id.clone(),
            name: inst.name.clone(),
            status,
            models,
        }
    }

    fn review_models(
        &self,
        inst: &HarnessInstanceConfig,
        cwd: &str,
        limits: Option<&[&ProjectDelegation]>,
    ) -> Result<Vec<ReviewModel>, ReviewStatus> {
        if !inst.enabled {
            return Err(ReviewStatus::Off);
        }
        let delegation = self.delegation_settings().ok_or(ReviewStatus::SettingsError)?;
        if delegation.disabled.contains(&inst.id) {
            return Err(ReviewStatus::DelegationOff);
        }
        let limits = limits.ok_or(ReviewStatus::ProjectUnavailable)?;
        if limits.iter().any(|p| !p.allowed.contains(&inst.id)) {
            return Err(ReviewStatus::ProjectRestricted);
        }
        let instance = &inst.id;
        let dir = self.models_dir(instance, Some(cwd));
        let catalog = self
            .model_catalog(instance, &dir)
            .filter(|_| !self.any_free_models_stale_for(instance) && !self.models_refresh_pending(instance));
        match self.instance_status(inst).state {
            InstanceState::Off => return Err(ReviewStatus::Off),
            InstanceState::Locked => return Err(ReviewStatus::Locked),
            InstanceState::NotInstalled => return Err(ReviewStatus::NotInstalled),
            InstanceState::UnsupportedVersion => return Err(ReviewStatus::UnsupportedVersion),
            InstanceState::NotSignedIn => {
                let provider = factory::describe(inst.kind).live_models_imply_signin
                    && catalog.is_some_and(|c| c.supported && !c.models.is_empty());
                if !provider && !self.free_hosted_models_for(instance) {
                    return Err(ReviewStatus::NotSignedIn);
                }
            }
            InstanceState::SignedIn | InstanceState::Ready => {}
        }
        let catalog = catalog.ok_or(ReviewStatus::CatalogUnknown)?;
        if !catalog.supported {
            return Err(ReviewStatus::NoModelSelection);
        }
        let models: Vec<_> = self
            .customized_models_for(instance, catalog, false)
            .into_iter()
            .filter(|m| !m.added)
            .map(|m| ReviewModel {
                efforts: self
                    .effort_levels(instance, &m.id)
                    .map(|levels| levels.iter().map(|level| level.id.clone()).collect()),
                id: m.id,
            })
            .collect();
        if models.is_empty() {
            return Err(ReviewStatus::NoModels);
        }
        Ok(models)
    }
}
