use super::Service;
use super::wire::{RequestOutcome, error_outcome};
use crate::store::ThreadMeta;
use crowbar_protocol::lever::{
    AccessMode, ErrorCode, HarnessInstanceConfig, InstanceState, Reply, Review, ReviewModel, ReviewStatus,
    ReviewTarget, WriteScope,
};

const REVIEW_ACCESS: AccessMode = AccessMode {
    writes: WriteScope::ReadOnly,
    review: Review::Never,
    automatic: false,
    network: false,
    exclude_tmp: false,
    exclude_tmpdir: false,
};

impl Service {
    pub(super) fn handle_review_targets(&self, thread: &str, instance: Option<&str>) -> RequestOutcome {
        let parent = match self.recorded().meta(thread) {
            Ok(Some(parent)) => parent,
            Ok(None) => return error_outcome(ErrorCode::NoThread, "There is no such parent thread."),
            Err(err) => return error_outcome(ErrorCode::StorageError, &err),
        };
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
            .map(|inst| self.review_target(inst, &parent.cwd, compatible))
            .collect();
        let reply = Reply::ReviewTargets {
            thread: thread.into(),
            parent_mode: parent.mode,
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

    fn review_target(&self, inst: &HarnessInstanceConfig, cwd: &str, compatible: bool) -> ReviewTarget {
        let mut target = ReviewTarget {
            instance: inst.id.clone(),
            name: inst.name.clone(),
            status: ReviewStatus::Off,
            models: Vec::new(),
        };
        if !inst.enabled {
            return target;
        }
        target.status = match self.instance_status(inst).state {
            InstanceState::Off => ReviewStatus::Off,
            InstanceState::Locked => ReviewStatus::Locked,
            InstanceState::NotInstalled => ReviewStatus::NotInstalled,
            InstanceState::NotSignedIn => ReviewStatus::NotSignedIn,
            InstanceState::UnsupportedVersion => ReviewStatus::UnsupportedVersion,
            InstanceState::SignedIn | InstanceState::Ready => match self.review_models(&inst.id, cwd) {
                Err(reason) => reason,
                Ok(models) => {
                    target.models = models;
                    if compatible {
                        ReviewStatus::Unverified
                    } else {
                        ReviewStatus::IncompatibleAccess
                    }
                }
            },
        };
        target
    }

    fn review_models(&self, instance: &str, cwd: &str) -> Result<Vec<ReviewModel>, ReviewStatus> {
        if self.any_free_models_stale_for(instance) || self.models_refresh_pending(instance) {
            return Err(ReviewStatus::CatalogUnknown);
        }
        let dir = self.models_dir(instance, Some(cwd));
        let catalog = self.model_catalog(instance, &dir).ok_or(ReviewStatus::CatalogUnknown)?;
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
