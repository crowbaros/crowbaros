use super::super::delegate_access::{Given, Giver, continued_mode, give};
use super::super::instances::{AssignmentCheck, ProjectResult, ReviewFolders};
use super::super::turns::WorkingTurn;
use super::super::wire::RequestOutcome;
use super::super::{sides, thread_access};
use super::{
    CatalogDirectory, FolderFingerprint, ReviewCapacity, ReviewFolder, ReviewPlan, ReviewPlans, ReviewRequester,
    ReviewStatus, ReviewTarget, ReviewTargetsQuery, Service, ThreadMeta, factory, refused, require_capacity, storage,
};
use crate::store::TaskEvidence;
use crowbar_protocol::lever::{
    AccessMode, DelegateAccess, HarnessInstanceConfig, HarnessKind, ProjectDelegation, Reply, mode_can_write,
};

const NO_WRITING: &str = "The parent can’t change files now, so it can’t give work that does. Give read-only research or change the parent’s mode first.";
const UNCONFIRMED: &str =
    "Lever can’t confirm the parent’s access in this folder. Check its mode in the parent thread, then try again.";
const NOT_COMPARABLE: &str = "Lever can’t hold this harness to the parent’s access. Choose the parent’s own harness, or give this work from a parent with Full access.";
const IN_A_COPY: &str = "Work that changes files can’t start from a managed copy yet. Do it in this thread.";
const CHANGED: &str = "The parent, its access or the folder changed before the work could start. Nothing was sent.";

/// The mode that gives a `child` harness the access a parent has now, or
/// None when Lever could not tell one harness's modes from the other's.
fn child_mode(parent: HarnessKind, mode: &str, child: HarnessKind) -> Option<String> {
    let giver = Giver {
        kind: parent,
        mode,
        in_copy: false,
    };
    let needed = Some(DelegateAccess::Parent);
    match give(Some(&giver), parent == child, child, needed, Err(NOT_COMPARABLE)) {
        Ok(Given::Parent(given)) if mode_can_write(mode) => Some(given),
        _ => None,
    }
}

impl Service {
    fn work_parent(&self, thread: &str, parent: &ThreadMeta) -> Result<(HarnessKind, String), RequestOutcome> {
        let record = self.recorded();
        if record.being_deleted(thread)
            || record.stop_pending(Some(thread))
            || record.archived(thread).map_err(storage)?
            || parent.has_pending_move()
            || self.session_change_pending(thread)
        {
            return Err(refused(CHANGED));
        }
        if record.in_managed_copy(thread, &parent.cwd).map_err(storage)? {
            return Err(refused(IN_A_COPY));
        }
        let kind = self
            .resolve_session_instance(parent)
            .and_then(|id| self.instance_config(&id))
            .filter(|instance| instance.enabled)
            .map(|instance| instance.kind)
            .ok_or_else(|| refused(UNCONFIRMED))?;
        if !sides::known(&parent.mode)
            || !thread_access::live_session(self, thread, parent)
            || kind.configured_access() && !record.source_access(thread, &parent.cwd).map_err(storage)?
        {
            return Err(refused(UNCONFIRMED));
        }
        let mode = self.access_now(thread, &parent.mode);
        if mode_can_write(&mode) {
            Ok((kind, mode))
        } else {
            Err(refused(NO_WRITING))
        }
    }

    fn work_target(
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
            capabilities: (status == ReviewStatus::Available)
                .then(|| factory::work_capabilities(inst, access.is_none_or(|mode| mode.network))),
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
        let (kind, mode) = match self.work_parent(thread, parent) {
            Ok(access) => access,
            Err(outcome) => return outcome,
        };
        let instances = match self.instances_for_query(query.instance) {
            Ok(instances) => instances,
            Err(outcome) => return outcome,
        };
        let targets: Vec<_> = instances
            .iter()
            .map(|inst| {
                let child = child_mode(kind, &mode, inst.kind);
                self.work_target(inst, directory, limits, child.as_deref())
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
                    parent_mode: mode.clone(),
                    delegation: self.delegation_settings().map(|settings| settings.when),
                    required_access: mode,
                    capacity,
                    targets,
                }
                .into(),
            ),
            subscribe: None,
            broadcasts: Vec::new(),
        }
    }

    pub(in crate::service) fn plan_work(
        &self,
        check: &AssignmentCheck,
        requester: ReviewRequester,
        parent: &ThreadMeta,
        result: &ProjectResult,
        folder: &ReviewFolder,
    ) -> Result<ReviewPlans, RequestOutcome> {
        let request = &check.request;
        let thread = request.thread.as_str();
        let [choice] = request.assignments.as_slice() else {
            return Err(refused("Give one work task at a time."));
        };
        let (kind, mode) = self.work_parent(thread, parent)?;
        let limits = self.review_project_limits(&parent.cwd, &check.folders, result.matches())?;
        let directory = self.review_directory(Some(thread), &parent.cwd, result)?;
        let inst = self
            .instance_config(&choice.instance)
            .ok_or_else(|| requester.unavailable("There is no such harness."))?;
        let Some(mode) = child_mode(kind, &mode, inst.kind) else {
            return Err(refused(NOT_COMPARABLE));
        };
        let target = self.work_target(inst, directory, Some(&limits), Some(&mode));
        if target.status != ReviewStatus::Available {
            return Err(requester.unavailable(target.status.label()));
        }
        let offered = target.models.iter().find(|model| model.id == choice.model);
        if !offered
            .and_then(|model| model.efforts.as_ref())
            .is_some_and(|levels| levels.contains(&choice.effort))
        {
            return Err(requester.unavailable(
                "This harness doesn’t offer that Model and effort in the parent’s folder. Check the choices for work and try again.",
            ));
        }
        require_capacity(self.review_capacity(thread)?, 1)?;
        let (child, own_mode, mode, session_id) = match request.reuse_child() {
            None => (format!("t-{}", crate::sys::random_hex(6)), mode.clone(), mode, None),
            Some(child) => {
                let record = self.recorded();
                let session = record
                    .work_session(request, folder)
                    .map_err(storage)?
                    .filter(|session| {
                        self.free_for_machine_turn(child)
                            && !record.return_waits_for_work(child)
                            && !record.holds_old_session(child)
                            && !self.session_owned_or_loading_elsewhere(&choice.instance, child, session)
                            && !self.session_disputed(&choice.instance, session)
                    });
                let Some(session) = session else {
                    return Err(refused(
                        "Choose an idle work child of this parent with the same folder, harness, Model and effort, or start fresh.",
                    ));
                };
                let link = record
                    .work_link(child)
                    .map_err(storage)?
                    .ok_or_else(|| refused(CHANGED))?;
                let mode = self.side_mode(&link)?;
                if !mode_can_write(&mode) {
                    return Err(refused(
                        "This child can’t change files in its own mode. Ask the person to change it, or start fresh.",
                    ));
                }
                let mode = continued_mode(&link.own_mode, mode).map_err(refused)?;
                (child.to_owned(), link.own_mode, mode, Some(session))
            }
        };
        Ok(ReviewPlans::Ready(
            vec![ReviewPlan::Work {
                child,
                name: target.name,
                mode,
                own_mode,
                session_id,
            }],
            directory.folders.map(FolderFingerprint::checked),
        ))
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
        self.work_parent(&link.parent, &parent)?;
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

#[cfg(test)]
mod tests {
    use super::super::super::sides;
    use super::super::super::thread_access::has_full_access;
    use super::{child_mode, mode_can_write};
    use crowbar_protocol::lever::{AccessMode, HarnessKind, Review, WriteScope};

    fn modes() -> Vec<String> {
        let mut modes: Vec<String> = [
            "plan",
            "ask-first",
            "accept-edits",
            "auto",
            "full-access",
            "configured",
            "",
        ]
        .map(str::to_owned)
        .into();
        for writes in [WriteScope::ReadOnly, WriteScope::Workspace, WriteScope::Unrestricted] {
            for review in [Review::Untrusted, Review::OnRequest, Review::Never] {
                for bits in 0..16 {
                    let mode = AccessMode {
                        writes,
                        review,
                        automatic: bits & 1 != 0,
                        network: bits & 2 != 0,
                        exclude_tmp: bits & 4 != 0,
                        exclude_tmpdir: bits & 8 != 0,
                    };
                    if AccessMode::parse(&mode.id()) == Some(mode) {
                        modes.push(mode.id());
                    }
                }
            }
        }
        modes
    }

    #[test]
    fn a_child_gets_its_parents_access_or_none_at_all() {
        let kinds = [
            HarnessKind::OpenCode,
            HarnessKind::ClaudeCode,
            HarnessKind::Codex,
            HarnessKind::Antigravity,
            HarnessKind::Acp,
        ];
        for mode in modes() {
            for parent in kinds {
                for child in kinds {
                    let given = child_mode(parent, &mode, child);
                    if let Some(given) = &given {
                        assert!(
                            mode_can_write(&mode) && sides::known(given),
                            "{parent:?} {mode} {child:?}"
                        );
                        assert!(
                            parent == child && *given == mode || has_full_access(parent, &mode),
                            "{parent:?} {mode} {child:?} {given}"
                        );
                    }
                    assert_eq!(
                        given.is_some(),
                        mode_can_write(&mode) && (parent == child || has_full_access(parent, &mode)),
                        "{parent:?} {mode} {child:?}"
                    );
                }
            }
        }
        for mode in [
            "plan",
            "read-only",
            "read-only+never",
            "configured",
            "choose-access",
            "",
        ] {
            assert!(!mode_can_write(mode), "{mode}");
        }
    }
}
