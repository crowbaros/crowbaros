use super::super::SendClient;
use super::super::catalog::{CatalogChoice, ModelReads};
use super::super::instances::{AutomaticCopy, RecoveryCheck};
use super::super::thread_access;
use super::super::turns::{TurnDispatch, WorkingTurn};
use super::{
    CheckedFolder, DelegateUse, FolderFingerprint, ProjectCheck, ProjectResult, RequestOutcome, Service, ThreadMeta,
    factory, refused, storage,
};
use crate::store::{RecoveryPlan, RecoveryTurn};
use crowbar_protocol::lever::{RecoverTasks, RecoveryAction, goal_hold_reason};

pub(in crate::service) struct CheckedRecovery {
    pub(in crate::service) plan: RecoveryPlan,
    pub(in crate::service) names: Vec<String>,
    pub(in crate::service) project_limit: u8,
    pub(in crate::service) catalog: Option<FolderFingerprint>,
}

pub(in crate::service) enum NoRecovery {
    Unread(ModelReads),
    Refused(RequestOutcome),
}

impl From<RequestOutcome> for NoRecovery {
    fn from(outcome: RequestOutcome) -> Self {
        Self::Refused(outcome)
    }
}

impl Service {
    pub(in crate::service) fn check_recovery(
        &mut self,
        client: SendClient,
        request: RecoverTasks,
        models_read: bool,
    ) -> RequestOutcome {
        let parent = match self.recovery_parent(&request.thread) {
            Ok(parent) => parent,
            Err(outcome) => return outcome,
        };
        self.check_project_folders(
            client.peer_id,
            ProjectCheck::Recover(RecoveryCheck {
                client,
                request: Box::new(request),
                folders: self.folder_rules(parent.cwd.clone()),
                parent: Box::new(parent),
                models_read,
            }),
        )
    }

    fn recovery_session_owned(&self, instance: &str, thread: &str, session: &str) -> bool {
        self.task_session_available(instance, thread, session)
            && !self.session_owned_or_loading_elsewhere(instance, thread, session)
            && !self.session_disputed(instance, session)
    }

    pub(in crate::service) fn recovery_parent_instance(&self, child: &str, turn: u64) -> Option<&str> {
        let active = self.turns.working_turn(child).filter(|active| active.turn == turn)?;
        active.recovery.as_ref()?.saved.session_instance.as_deref()
    }

    pub(in crate::service) fn parent_starting(&self, child: &str, active: &WorkingTurn) -> bool {
        let owner = active.recovery.as_ref().map(|owner| owner.thread.as_str());
        owner
            .or_else(|| self.turns.attached_task_parent(child))
            .is_some_and(|parent| {
                if active.parked_assignment().is_some()
                    || self
                        .limited_slot(child)
                        .is_some_and(|(_, session, _)| session.system_copy)
                {
                    self.assignment_chain_starting(parent)
                } else {
                    self.turn_starting(parent)
                }
            })
    }

    /// Whether a turn of `thread` waits for its session or is still moving to
    /// one, so its access is not known yet.
    pub(in crate::service) fn turn_starting(&self, thread: &str) -> bool {
        self.turns.working_turn(thread).is_some_and(|turn| {
            turn.stop_asked.is_none()
                && (turn.move_commit.as_ref().is_some_and(|commit| !commit.committed)
                    || matches!(
                        turn.dispatch,
                        TurnDispatch::WaitingForInit
                            | TurnDispatch::WaitingForSession
                            | TurnDispatch::WaitingForModel
                            | TurnDispatch::WaitingForEffort
                            | TurnDispatch::WaitingForSwitches
                            | TurnDispatch::WaitingForMode
                    ))
        })
    }

    pub(super) fn recovery_parent_status(
        &self,
        thread: &str,
        expected: &ThreadMeta,
        result: &ProjectResult,
    ) -> Result<(ThreadMeta, bool), RequestOutcome> {
        let parent = self.recovery_parent(thread)?;
        if !self.recovery_store_matches(thread, &parent, result) {
            return Err(refused(
                "Open the parent and check its session and access before continuing.",
            ));
        }
        if parent.harness_instance != expected.harness_instance
            || parent.harness_session_id != expected.harness_session_id
            || parent.session_continuation_key != expected.session_continuation_key
            || parent.mode != expected.mode
        {
            return Err(refused("The parent changed. Check the assignments again."));
        }
        let ready = self.thread_harness(thread).is_some()
            || expected.working_turn.is_none() && parent.latest_turn == expected.latest_turn;
        Ok((parent, ready))
    }

    pub(in crate::service) fn recovery_store_matches(
        &self,
        thread: &str,
        parent: &ThreadMeta,
        result: &ProjectResult,
    ) -> bool {
        let Some(id) = parent.session_instance.as_deref() else {
            return false;
        };
        let Some(instance) = self.instance_config(id) else {
            return false;
        };
        let Some(configured) = self.instances.continuation_key(id) else {
            return false;
        };
        let saved = parent.session_continuation_key.as_deref().filter(|key| !key.is_empty());
        let live = self.session_store_key(&super::super::HarnessKey::Thread(thread.into()));
        if factory::limited_verification(instance.kind) == Some(factory::LimitedVerification::Store)
            && (saved.is_none() || result.verified_key(self, id) != saved)
        {
            return false;
        }
        live.is_none_or(|key| Some(key) == saved)
            && factory::can_resume_parent(instance, saved, configured, result.account_for(self, id), || {
                self.resolve_harness_config(id).ok()
            })
    }

    fn recovery_parent(&self, thread: &str) -> Result<ThreadMeta, RequestOutcome> {
        let parent = self.task_owner(thread)?;
        self.check_recovery_owner(thread, &parent)?;
        Ok(parent)
    }

    pub(super) fn check_recovery_owner(&self, thread: &str, parent: &ThreadMeta) -> Result<(), RequestOutcome> {
        if self.results_stopped(thread) || self.recorded().stop_pending(Some(thread)) {
            return Err(refused(
                "Stop still applies to the parent. The assignments will stay on hold.",
            ));
        }
        if parent.has_pending_move() || self.session_change_pending(thread) || parent.needs_history {
            return Err(refused(
                "Finish the move or open the parent before resuming its assignments.",
            ));
        }
        if !self.is_thread_instance_runnable(thread) || self.recorded().being_deleted(thread) {
            return Err(refused("The parent is unavailable. Check its harness and sign-in."));
        }
        let unavailable = || refused("Open the parent and check its session and access before continuing.");
        let instance = parent.harness_instance.as_str();
        let session = parent.harness_session_id.as_deref().ok_or_else(unavailable)?;
        let owned = match self.thread_harness(thread) {
            Some(harness) => {
                harness.session_for_thread(thread) == Some(session) && thread_access::live_mode(self, thread, parent)
            }
            None => parent.working_turn.is_none() && self.recovery_session_owned(instance, thread, session),
        };
        if parent.session_instance.as_deref() != Some(instance) || !owned {
            return Err(unavailable());
        }
        Ok(())
    }

    pub(in crate::service) fn limited_verification(&self, id: &str) -> Option<factory::LimitedVerification> {
        factory::limited_verification(self.instance_config(id)?.kind)
    }

    pub(in crate::service) fn recovery_verification_incomplete(
        &self,
        child: &str,
        active: &WorkingTurn,
        result: &ProjectResult,
    ) -> bool {
        let Some(owner) = &active.recovery else { return false };
        let Some((instance, _, false)) = self.limited_slot(child) else {
            return false;
        };
        let Some(parent) = owner.saved.session_instance.as_deref() else {
            return false;
        };
        let mut missing = false;
        for (thread, id, expected) in [
            (child, instance, owner.child_key.as_deref()),
            (
                owner.thread.as_str(),
                parent,
                owner.saved.session_continuation_key.as_deref(),
            ),
        ] {
            if self.limited_verification(id).is_none() {
                continue;
            }
            let live = self.session_store_key(&super::super::HarnessKey::Thread(thread.into()));
            let checked = result.verified_key(self, id);
            if live.into_iter().chain(checked).any(|key| Some(key) != expected) {
                return false;
            }
            missing |= checked.is_none();
        }
        missing
    }

    pub(super) fn confirm_child_binding(
        &self,
        child: &str,
        instance: &str,
        saved: Option<&str>,
        result: &ProjectResult,
    ) -> Result<(), RequestOutcome> {
        let Some(key) = saved.filter(|key| !key.is_empty()) else {
            return Err(refused(
                "Lever could not identify the child’s original account or session folder. Return the saved results or start a new assignment.",
            ));
        };
        let live = self.session_store_key(&super::super::HarnessKey::Thread(child.into()));
        if live.is_some_and(|current| current != key) || result.verified_key(self, instance) != Some(key) {
            return Err(refused(
                if self.limited_verification(instance) == Some(factory::LimitedVerification::Store) {
                    "Restore the child’s original session folder before continuing."
                } else {
                    "Check the child’s original account, workspace and session folder before continuing."
                },
            ));
        }
        Ok(())
    }

    fn check_recovery_child(&self, saved: &RecoveryTurn, result: &ProjectResult) -> Result<(), RequestOutcome> {
        let record = self.recorded();
        let child = &saved.child.thread;
        if !self.free_for_machine_turn(child)
            || record.being_deleted(child)
            || record.stop_pending(Some(child))
            || record.return_waits_for_work(child)
            || record.holds_old_session(child)
            || self.session_change_pending(child)
            || self
                .thread_harness(child)
                .is_some_and(crate::harness::Harness::has_pending_events)
        {
            return Err(refused(
                "The child is busy or stopped. Check its thread before continuing.",
            ));
        }
        let unavailable = || {
            refused("The child’s original session is no longer available. Check its work before assigning a new task.")
        };
        let instance = self.instance_config(&saved.instance).ok_or_else(unavailable)?;
        if factory::limited_verification(instance.kind).is_some() {
            self.confirm_child_binding(child, &saved.instance, saved.continuation_key.as_deref(), result)?;
        } else if let Some(key) = saved.continuation_key.as_deref() {
            let configured = self
                .continuation_key_for_instance(&saved.instance)
                .ok_or_else(unavailable)?;
            if !factory::can_resume_limited(instance.kind, &configured, key) {
                return Err(unavailable());
            }
        }
        if let Some(session) = &saved.session
            && (saved.continuation_key.is_none() || !self.recovery_session_owned(&saved.instance, child, session))
        {
            return Err(unavailable());
        }
        Ok(())
    }

    pub(super) fn check_recovery_project(&self, thread: &str, expected: Option<&str>) -> Result<(), RequestOutcome> {
        if self.recorded().delegation_project(thread).map_err(storage)?.as_deref() != expected {
            return Err(refused(
                "The parent’s project changed. Return the saved results or give the work again.",
            ));
        }
        Ok(())
    }

    pub(in crate::service) fn plan_recovery(
        &mut self,
        check: &RecoveryCheck,
        result: &ProjectResult,
        folder: &CheckedFolder,
    ) -> Result<CheckedRecovery, NoRecovery> {
        let request = check.request.as_ref();
        let (parent, ready) = self.recovery_parent_status(&request.thread, &check.parent, result)?;
        if !ready {
            return Err(refused("The parent changed. Check the assignments again.").into());
        }
        let limits = self.delegate_limits(
            &request.thread,
            &parent,
            &folder.cwd,
            DelegateUse::Assignment,
            &check.folders,
            result.matches(),
        )?;
        let directory = self.delegate_directory(Some(&request.thread), &parent.cwd, result)?;
        if matches!(request.action, RecoveryAction::ReturnResults {})
            && result.checked_copy.is_some()
            && self.automatic_copy(&request.thread, &parent.cwd).map_err(storage)? == Some(AutomaticCopy::CheckLimits)
            && limits
                .iter()
                .any(|rule| !rule.allowed.contains(&parent.harness_instance))
        {
            return Err(refused("This harness isn’t allowed in this project’s folder.").into());
        }
        if matches!(request.action, RecoveryAction::ReturnResults {})
            && let Some(folders) = result.launch_folders()
            && self.session_matches_folders(&request.thread, folders)
            && let Some(first) = folders.first()
        {
            self.record()
                .update_report_hold(
                    &request.thread,
                    &request.group,
                    request.revision,
                    first,
                    crate::store::ReportCheck::Ready,
                )
                .map_err(storage)?;
        }
        let Some(plan) = self.recorded().recovery_plan(request, folder).map_err(storage)? else {
            if matches!(request.action, RecoveryAction::ReturnResults {})
                && let Some(reason) = self
                    .recorded()
                    .goal_wake_hold(&request.thread, crate::store::GoalWake::Group(&request.group))
                    .map_err(storage)?
                    .and_then(goal_hold_reason)
            {
                return Err(refused(reason).into());
            }
            return Err(refused("This choice is no longer available. Check the group, its folder and any work that may already have been sent.").into());
        };
        if !plan.turns.is_empty() {
            self.require_places(&request.thread, plan.turns.len())?;
            self.check_recovery_project(&request.thread, plan.project.as_deref())?;
            if self
                .checked_project_budget(&request.thread, directory)?
                .is_some_and(|budget| budget.available() < plan.turns.len())
            {
                return Err(refused("Wait for a place in this project before resuming the group.").into());
            }
        }
        for saved in &plan.turns {
            self.check_recovery_child(saved, result)?;
            if saved.system_copy_revision.is_some() {
                let giving = self.giving(&request.thread, &parent)?;
                let instance = self
                    .instance_config(&saved.instance)
                    .ok_or_else(|| refused("The experiment’s harness is unavailable."))?;
                let access = self
                    .system_copy_access(&giving, instance, &parent.cwd)
                    .map_err(|why| refused(&why))?;
                if saved.access != access {
                    return Err(refused("The experiment’s access changed. Check the assignment again.").into());
                }
            }
        }
        let unread: Vec<_> = plan
            .turns
            .iter()
            .filter(|saved| {
                !check.models_read
                    && self.delegate_permission(&saved.instance, Some(&limits)).is_ok()
                    && self.unread_offer(&saved.instance, directory, &saved.model).is_some()
            })
            .map(|saved| {
                CatalogChoice::new(
                    &saved.instance,
                    &parent.cwd,
                    Some(&saved.model),
                    Some(&saved.effort),
                    None,
                )
            })
            .collect();
        if !unread.is_empty() {
            return Err(NoRecovery::Unread(ModelReads::new(
                &parent.cwd,
                directory.session(),
                unread,
            )));
        }
        let mut names = Vec::new();
        for saved in &plan.turns {
            let choice = (saved.instance.as_str(), saved.model.as_str(), saved.effort.as_str());
            names.push(self.limited_choice(choice, saved.access, directory, &limits)?);
        }
        Ok(CheckedRecovery {
            project_limit: self.assignment_limit(plan.project.as_deref()),
            plan,
            names,
            catalog: directory.fingerprint(),
        })
    }
}
