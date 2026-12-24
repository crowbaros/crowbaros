use super::super::delegate_access::{Given, Giver, UNCONFIRMED, give, same_harness};
use super::super::instances::{ProjectResult, ReviewFolders};
use super::super::turns::WorkingTurn;
use super::super::wire::RequestOutcome;
use super::super::{sides, thread_access};
use super::{
    CatalogDirectory, ReviewCapacity, ReviewStatus, ReviewTarget, ReviewTargetsQuery, Service, ThreadMeta, factory,
    refused, storage,
};
use crate::store::TaskEvidence;
use crowbar_protocol::lever::{
    AccessMode, DelegateAccess, HarnessInstanceConfig, ProjectDelegation, Reply, mode_can_write,
};

const CHANGED: &str = "The parent, its access or the folder changed before the work could start. Nothing was sent.";

pub(super) struct Giving<'a> {
    pub(super) instance: &'a HarnessInstanceConfig,
    mode: String,
    in_copy: bool,
}

impl Giving<'_> {
    pub(super) fn giver(&self) -> Giver<'_> {
        Giver {
            kind: self.instance.kind,
            mode: &self.mode,
            in_copy: self.in_copy,
        }
    }
}

impl Service {
    pub(super) fn giving(&self, thread: &str, parent: &ThreadMeta) -> Result<Giving<'_>, RequestOutcome> {
        let record = self.recorded();
        if record.being_deleted(thread)
            || record.stop_pending(Some(thread))
            || record.archived(thread).map_err(storage)?
            || parent.has_pending_move()
            || self.session_change_pending(thread)
        {
            return Err(refused(CHANGED));
        }
        let instance = self
            .resolve_session_instance(parent)
            .and_then(|id| self.instance_config(&id))
            .filter(|instance| instance.enabled)
            .ok_or_else(|| refused(UNCONFIRMED))?;
        if !sides::known(&parent.mode)
            || !thread_access::live_session(self, thread, parent)
            || instance.kind.configured_access() && !record.source_access(thread, &parent.cwd).map_err(storage)?
        {
            return Err(refused(UNCONFIRMED));
        }
        Ok(Giving {
            instance,
            mode: self.access_now(thread, &parent.mode),
            in_copy: record.in_managed_copy(thread, &parent.cwd).map_err(storage)?,
        })
    }

    pub(super) fn work_target(
        &self,
        inst: &HarnessInstanceConfig,
        directory: CatalogDirectory<'_>,
        limits: Option<&[&ProjectDelegation]>,
        mode: Option<&str>,
    ) -> ReviewTarget {
        let state = self.instance_status(inst).state;
        let (status, models) = match self.review_models(inst, directory, limits, state, &[]) {
            Err(status) => (status, Vec::new()),
            Ok(models) => {
                let models: Vec<_> = models
                    .into_iter()
                    .filter(|model| model.efforts.as_ref().is_some_and(|levels| !levels.is_empty()))
                    .collect();
                if models.is_empty() {
                    (ReviewStatus::NoModels, models)
                } else if mode.is_none() {
                    (ReviewStatus::IncompatibleAccess, models)
                } else {
                    (ReviewStatus::Available, models)
                }
            }
        };
        let access = mode.and_then(AccessMode::parse);
        ReviewTarget {
            capabilities: (status == ReviewStatus::Available).then(|| {
                factory::work_capabilities(
                    inst,
                    mode.is_some_and(mode_can_write),
                    access.is_none_or(|mode| mode.network),
                )
            }),
            instance: inst.id.clone(),
            name: inst.name.clone(),
            status,
            detail: None,
            models,
        }
    }

    pub(super) fn work_targets(
        &self,
        query: &ReviewTargetsQuery<'_>,
        parent: Option<&ThreadMeta>,
        directory: CatalogDirectory<'_>,
        limits: Option<&[&ProjectDelegation]>,
    ) -> RequestOutcome {
        let Some((thread, parent)) = query.thread.zip(parent) else {
            return refused("Choose the parent thread that gives the work.");
        };
        let giving = match self.giving(thread, parent) {
            Ok(giving) => giving,
            Err(outcome) => return outcome,
        };
        let instances = match self.instances_for_query(query.instance) {
            Ok(instances) => instances,
            Err(outcome) => return outcome,
        };
        let targets: Vec<_> = instances
            .iter()
            .map(|inst| {
                let same = same_harness(giving.instance, inst);
                let needed = Some(DelegateAccess::Parent);
                let given = give(Some(&giving.giver()), same, inst.kind, needed, Err(UNCONFIRMED));
                let mode = given.ok().and_then(|given| match given {
                    Given::Parent(mode) => Some(mode),
                    Given::Limited(..) => None,
                });
                self.work_target(inst, directory, limits, mode.as_deref())
            })
            .collect();
        let capacity: Option<ReviewCapacity> = targets
            .iter()
            .any(|target| target.status == ReviewStatus::Available)
            .then(|| self.review_capacity(thread).ok())
            .flatten();
        RequestOutcome {
            reply: Some(
                Reply::ReviewTargets {
                    thread: thread.into(),
                    parent_mode: giving.mode.clone(),
                    delegation: self.delegation_settings().map(|settings| settings.when),
                    required_access: giving.mode,
                    capacity,
                    targets,
                }
                .into(),
            ),
            subscribe: None,
            broadcasts: Vec::new(),
        }
    }

    /// The access a child's harness is asked for: the parent's own choice when
    /// both use one harness instance, otherwise the mode by name.
    pub(in crate::service) fn work_access(
        &self,
        parent: &str,
        instance: &str,
        mode: &str,
    ) -> Result<Option<String>, RequestOutcome> {
        if AccessMode::parse(mode).is_none() {
            return Ok(None);
        }
        let record = self.recorded();
        let shared = record
            .meta(parent)
            .map_err(storage)?
            .is_some_and(|meta| self.resolve_session_instance(&meta).as_deref() == Some(instance));
        let baseline = if shared {
            record.access_config(parent).map_err(storage)?
        } else {
            None
        };
        Ok(Some(match baseline {
            Some((baseline, _)) => format!("{baseline}/{mode}"),
            None => format!("choose:{mode}"),
        }))
    }

    /// Checks a work child's live session against its parent right before the
    /// brief is sent, and gives the session that takes it.
    pub(in crate::service) fn verified_work_session(
        &self,
        child: &str,
        active: &WorkingTurn,
        folders: &ReviewFolders,
        result: &ProjectResult,
    ) -> Result<String, RequestOutcome> {
        let changed = || refused(CHANGED);
        let record = self.recorded();
        let link = record.work_link(child).map_err(storage)?.ok_or_else(changed)?;
        let parent = record.meta(&link.parent).map_err(storage)?.ok_or_else(changed)?;
        if record.stop_pending(Some(child))
            || record.being_deleted(child)
            || link.archived
            || link.instance
                != self
                    .slot_instance_id(&crate::service::HarnessKey::Thread(child.into()))
                    .unwrap_or_default()
        {
            return Err(changed());
        }
        if self.giving(&link.parent, &parent)?.in_copy {
            return Err(changed());
        }
        let harness = self.thread_harness(child).ok_or_else(changed)?;
        let session = harness.session_for_thread(child).ok_or_else(changed)?;
        if harness.thread_for_session(session) != Some(child)
            || harness.is_subagent_session(session)
            || harness.session_current_mode(session) != Some(active.mode.as_str())
            || active
                .desired_effort
                .as_deref()
                .is_some_and(|effort| harness.session_effort(session).is_none_or(|now| now.current != effort))
            || harness.planning() == Some(true)
            || self.over_parent(&link, std::slice::from_ref(&active.mode))
            || active
                .desired_model
                .as_deref()
                .is_some_and(|model| harness.session_current_model(session) != Some(model))
        {
            return Err(refused(
                "The harness did not confirm the access and Model this work was given. Nothing was sent.",
            ));
        }
        let limits = self.review_project_limits(&active.cwd, folders, result.matches())?;
        self.review_permission(&link.instance, Some(&limits))
            .map_err(|status| refused(status.label()))?;
        let folder = result.folder().ok_or_else(changed)?;
        if folder.cwd != active.cwd
            || !record
                .task_folder_matches(child, folder, TaskEvidence::Assignment(active.turn))
                .map_err(storage)?
        {
            return Err(changed());
        }
        Ok(session.to_owned())
    }
}
