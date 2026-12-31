use super::super::delegate_access::exceeds_giver;
use super::{
    AssignmentCheck, DelegateGroup, DelegatePlan, DelegatePlans, DelegateRequester, DelegateUse, FolderRules,
    ProjectCheck, ProjectResult, RequestOutcome, Service, ThreadMeta, refused,
};
use crate::fleet::IncomingTask;
use crate::store::{FleetGroup, OutgoingTask};
use crowbar_protocol::lever::{DelegateAccess, FleetCopy, ProjectPlace};

impl Service {
    pub(in crate::service) fn linked_task_copy(
        &self,
        thread: &str,
        place: &ProjectPlace,
        result: &ProjectResult,
    ) -> Result<Option<FleetCopy>, RequestOutcome> {
        let changed = || refused("Check the selected project, folder and copy on the assigned machine.");
        let record = self.recorded();
        let folder = result.folder().ok_or_else(changed)?;
        let folders = result.launch_folders().ok_or_else(changed)?;
        let project = record
            .launch_project(Some(&place.project), None)
            .map_err(|_| changed())?;
        if project.id != place.project
            || project.folder.path != place.folder
            || record.side_origin(thread).map_err(|_| changed())?.is_some()
            || record.copy_for_thread(thread).map_err(|_| changed())? != result.checked_copy
            || record
                .verified_project(thread, &folder.cwd, folders)
                .map_err(|_| changed())?
                .as_ref()
                != Some(&place.project)
            || !folders.first().is_some_and(|f| f.is(&folder.cwd, &folder.identity))
        {
            return Err(changed());
        }
        let (source, copy) = if let Some((copy, _)) = &result.checked_copy {
            if copy.project != project.id
                || !copy.source.is(&project.folder.path, &project.folder.identity)
                || !copy.working.is(&folder.cwd, &folder.identity)
            {
                return Err(changed());
            }
            (
                result.paired_source.as_slice(),
                Some(FleetCopy {
                    id: copy.id.clone(),
                    folder: folder.cwd.clone(),
                    identity: crate::store::LinkedMessage::identity(folders),
                }),
            )
        } else {
            (folders, None)
        };
        if source.first() != Some(&project.folder) || crate::store::LinkedMessage::identity(source) != place.identity {
            return Err(changed());
        }
        Ok(copy)
    }

    pub(in crate::service) fn check_fleet_assignment(
        &mut self,
        peer: u64,
        request: DelegateGroup,
        incoming: Option<Box<IncomingTask>>,
    ) -> RequestOutcome {
        let check = || {
            super::super::decode::validate_group(&request)?;
            let parent = self.admit_group(&request, false)?;
            if !self.allows_paired_work(&request.thread) {
                return Err(refused(
                    "This thread stopped. Send a new message before assigning work.",
                ));
            }
            let proposed = match &request.fleet {
                Some(FleetGroup::Incoming { work, .. }) if incoming.is_some() && work.access.limited() => {
                    self.propose(&DelegateRequester::Person, &parent, &request, None)?
                }
                Some(FleetGroup::Outgoing(_)) if incoming.is_none() => Vec::new(),
                _ => return Err(refused("Choose a read-only target on a paired machine.")),
            };
            Ok((parent.cwd, proposed))
        };
        let (cwd, proposed) = match check() {
            Ok(initial) => initial,
            Err(outcome) => return outcome,
        };
        self.check_project_folders(
            peer,
            ProjectCheck::Assign(AssignmentCheck {
                incoming,
                caller: None,
                request: Box::new(request),
                proposed,
                reviewed: None,
                allowed: true,
                folders: self.folder_rules(cwd),
                targets: None,
                copies: Vec::new(),
                prepared: false,
            }),
        )
    }

    pub(super) fn check_paired_parent(
        &self,
        parent: &ThreadMeta,
        thread: &str,
        turn: u64,
        access: DelegateAccess,
    ) -> Result<(), RequestOutcome> {
        let giving = self.giving(thread, parent)?;
        if !access.limited() || exceeds_giver(&giving.giver(), access) {
            return Err(refused("Choose read-only access within this parent’s limits."));
        }
        if !self.allows_paired_work(thread)
            || self.recorded().turn_stop_asked(thread, turn)
            || self.delegation_settings().is_none()
        {
            return Err(refused(
                "Check this thread and its delegation settings before sending work.",
            ));
        }
        Ok(())
    }

    fn paired_access(
        &self,
        parent: &ThreadMeta,
        thread: &str,
        turn: u64,
        access: DelegateAccess,
        folders: &FolderRules,
        result: &ProjectResult,
    ) -> Result<(), RequestOutcome> {
        self.check_paired_parent(parent, thread, turn, access)?;
        let rules = self.delegate_limits(
            thread,
            parent,
            &parent.cwd,
            DelegateUse::Assignment,
            folders,
            result.matches(),
        )?;
        if !rules.is_empty() {
            return Err(refused(
                "This folder limits assignments to named local harnesses. Choose a local target.",
            ));
        }
        Ok(())
    }

    pub(in crate::service) fn plan_outgoing(
        &self,
        request: &DelegateGroup,
        parent: &ThreadMeta,
        folders: &FolderRules,
        result: &ProjectResult,
    ) -> Result<DelegatePlans, RequestOutcome> {
        let directory = self.delegate_directory(Some(&request.thread), &parent.cwd, result)?;
        let budget = self.checked_project_budget(&request.thread, directory)?;
        self.require_room(&request.thread, Some(request), request.assignments.len())?;
        if budget.is_some_and(|budget| budget.available() < request.assignments.len()) {
            return Err(refused("Wait for a place in this project before sending the group."));
        }
        let mut plans = Vec::new();
        for choice in &request.assignments {
            let access = choice.access.ok_or_else(|| refused("Choose read-only access."))?;
            self.paired_access(parent, &request.thread, request.turn, access, folders, result)?;
            plans.push(DelegatePlan::Paired { access });
        }
        let limit = budget.map_or_else(|| self.assignment_limit(None), |budget| budget.limit);
        Ok(DelegatePlans::Ready(plans, None, limit))
    }

    pub(in crate::service) fn check_outgoing_access(
        &self,
        task: &OutgoingTask,
        folders: &FolderRules,
        result: &ProjectResult,
    ) -> Result<(), RequestOutcome> {
        if self.recorded().group_paused(&task.id.group).map_err(super::storage)? {
            return Err(refused("Resume the group before sending the assignment."));
        }
        let thread = &task.id.parent;
        let parent = self.delegate_parent(thread)?;
        if result.folder() != Some(&task.folder) || task.stopped || task.ended {
            return Err(refused(
                "The assignment or its folder changed. Check the task before sending.",
            ));
        }
        if let Some(goal) = &task.id.goal {
            let work = crowbar_protocol::lever::GoalWork {
                goal: goal.goal.clone(),
                expected_revision: goal.revision,
            };
            let record = self.recorded();
            if !record
                .project_links(Some(&goal.project))
                .is_ok_and(|links| links.iter().any(|link| goal.matches(&task.pair, link)))
                || !record.is_goal_conversation(thread)
                || record.check_goal_work(&goal.project, thread, &work).is_err()
            {
                return Err(refused(
                    "The goal or link changed. Check the original assignment on its machine.",
                ));
            }
        } else if self.recorded().goal_closed(thread, task.id.turn) {
            return Err(refused("This goal revision is closed. No more tasks can start for it."));
        }
        self.paired_access(&parent, thread, task.id.turn, task.work.access, folders, result)?;
        let directory = self.delegate_directory(Some(thread), &parent.cwd, result)?;
        self.checked_project_budget(thread, directory)?;
        Ok(())
    }
}
