use super::super::instances::GroupResume;
use super::super::record::task_event;
use super::super::thread_access::within;
use super::super::turns::{RequestTarget, TurnDispatch};
use super::super::wire::{Broadcast, ok_reply};
use super::{DelegateSession, FolderRules, ProjectCheck, ProjectResult, RequestOutcome, Service, refused, storage};
use crowbar_protocol::lever::{TaskSummary, TurnState};

fn changed() -> RequestOutcome {
    refused("The group or a waiting request changed. Check the group before resuming.")
}

impl Service {
    pub(in crate::service) fn require_unpaused(
        &self,
        thread: &str,
        request_turn: Option<u64>,
    ) -> Result<(), RequestOutcome> {
        let paused = match request_turn {
            Some(turn) => self.recorded().request_paused(thread, turn),
            None => self.recorded().assignment_paused(thread),
        };
        if paused.map_err(storage)? {
            return Err(refused(
                "This task is paused. Resume the group in the parent thread first.",
            ));
        }
        Ok(())
    }

    pub(in crate::service) fn pause_group(&mut self, parent: &str, group: &str) -> RequestOutcome {
        self.set_group_pause(parent, group, true)
    }

    pub(in crate::service) fn resume_group(&mut self, peer: u64, parent: String, group: String) -> RequestOutcome {
        let waiting = match self.recorded().paused_requests(&parent, &group) {
            Ok(waiting) => waiting,
            Err(err) => return storage(err),
        };
        if waiting.is_empty() {
            return self.set_group_pause(&parent, &group, false);
        }
        let revision = match self.pause_revision(&parent, &group) {
            Ok(revision) => revision,
            Err(outcome) => return outcome,
        };
        self.check_group_resume(
            peer,
            GroupResume {
                parent,
                group,
                revision,
                requests: self.recorded().requests_in_turns(&waiting),
                waiting,
                checked: Vec::new(),
                cancelled: false,
            },
        )
    }

    fn pause_revision(&self, parent: &str, group: &str) -> Result<u64, RequestOutcome> {
        self.recorded()
            .group_tasks(parent, group)
            .map_err(storage)?
            .first()
            .filter(|task| task.group_paused())
            .and_then(|task| task.pause)
            .filter(|pause| !pause.inherited)
            .map(|pause| pause.revision)
            .ok_or_else(changed)
    }

    pub(in crate::service) fn checked_group_resume(
        &mut self,
        peer: u64,
        mut resume: GroupResume,
        folders: FolderRules,
        result: ProjectResult,
    ) -> RequestOutcome {
        resume.checked.push((folders, result));
        self.check_group_resume(peer, resume)
    }

    fn check_group_resume(&mut self, peer: u64, resume: GroupResume) -> RequestOutcome {
        if resume.cancelled || self.recorded().group_stop_pending(&resume.group) {
            return changed();
        }
        if let Some((next, _)) = resume.waiting.get(resume.checked.len()) {
            let meta = match self.recorded().meta(&next.thread) {
                Ok(Some(meta)) => meta,
                Ok(None) => return changed(),
                Err(err) => return storage(err),
            };
            return self.check_project_folders(
                peer,
                ProjectCheck::ResumeGroup {
                    child: next.thread.clone(),
                    turn: meta.current_turn.unwrap_or(next.turn),
                    folders: self.folder_rules(meta.cwd),
                    resume: Box::new(resume),
                },
            );
        }
        if resume.waiting.len() > 1 {
            return self.check_project_folders(peer, ProjectCheck::ReleaseGroup(Box::new(resume)));
        }
        self.release_group(resume, true)
    }

    pub(in crate::service) fn release_group(&mut self, resume: GroupResume, folders_current: bool) -> RequestOutcome {
        if !folders_current || resume.cancelled || self.recorded().group_stop_pending(&resume.group) {
            return changed();
        }
        if let Err(outcome) = self.verify_group_resume(&resume) {
            return outcome;
        }
        self.set_group_pause(&resume.parent, &resume.group, false)
    }

    fn paused_session<'a>(
        &'a self,
        thread: &str,
        assignment: u64,
        task: &'a super::TaskSummary,
        meta: &'a super::ThreadMeta,
        saved_request: Option<u64>,
    ) -> Result<DelegateSession<'a>, RequestOutcome> {
        let current = meta.current_turn.ok_or_else(changed)?;
        let mut active = match (self.turns.working_turn(thread), meta.working_turn) {
            (Some(active), Some(working))
                if active.turn == current && current == working && !active.unsaved && active.stop_asked.is_none() =>
            {
                active.into()
            }
            (None, None) => {
                let state = self.recorded().turn_state(thread, current).map_err(storage)?;
                let later_crash =
                    state == Some(TurnState::Interrupted) && saved_request.is_some_and(|turn| turn < current);
                if !later_crash && !matches!(state, Some(TurnState::Done | TurnState::Failed)) {
                    return Err(changed());
                }
                DelegateSession {
                    turn: current,
                    cwd: &meta.cwd,
                    mode: &meta.mode,
                    model: meta.model.as_deref(),
                    effort: meta.effort.as_deref(),
                    from_person: false,
                    paused_assignment: None,
                    recovery: None,
                }
            }
            _ => return Err(changed()),
        };
        active.paused_assignment = Some(assignment);
        active.model = active.model.or(Some(&task.model));
        active.effort = active.effort.or(task.effort.as_deref());
        Ok(active)
    }

    fn verify_group_resume(&self, resume: &GroupResume) -> Result<(), RequestOutcome> {
        let record = self.recorded();
        if resume.waiting.len() != resume.checked.len()
            || self.pause_revision(&resume.parent, &resume.group)? != resume.revision
            || record.paused_requests(&resume.parent, &resume.group).map_err(storage)? != resume.waiting
            || record.requests_in_turns(&resume.waiting) != resume.requests
        {
            return Err(changed());
        }
        for ((child, mode), (folders, result)) in resume.waiting.iter().zip(&resume.checked) {
            let thread = &child.thread;
            let (_, task) = record.request_assignment(child).map_err(storage)?.ok_or_else(changed)?;
            let assignment = task.child.as_ref().ok_or_else(changed)?.turn;
            let meta = record.meta(thread).map_err(storage)?.ok_or_else(changed)?;
            let choice = self
                .turns
                .working_turn(thread)
                .map(|active| active.waiting_prompt().unwrap_or(active))
                .filter(|prompt| {
                    !task.access.limited()
                        && matches!(prompt.dispatch, TurnDispatch::ChoosingAccess)
                        && !prompt.unsaved
                        && prompt.stop_asked.is_none()
                });
            let choosing = choice.is_some_and(|prompt| prompt.turn == child.turn);
            let access_pending = choice.is_some();
            let idle = self.turns.working_turn(thread).is_none() && self.thread_harness(thread).is_none();
            let saved = !task.access.limited()
                && (access_pending || idle)
                && resume
                    .requests
                    .iter()
                    .filter(|link| link.thread == *thread && link.turn == child.turn)
                    .all(|link| {
                        self.can_resume_private_input(link)
                            || choosing
                                && !link.share
                                && record.waiting_request(&link.request).is_some_and(|request| {
                                    request.target == RequestTarget::Access
                                        && request.thread_id == *thread
                                        && request.turn == child.turn
                                })
                    });
            let mut active = self.paused_session(thread, assignment, &task, &meta, saved.then_some(child.turn))?;
            let live_mode;
            if access_pending && !saved {
                let harness = self.thread_harness(thread).ok_or_else(changed)?;
                let session = harness.session_for_thread(thread).ok_or_else(changed)?;
                live_mode = harness
                    .session_current_mode(session)
                    .filter(|live| {
                        within(live, mode)
                            || choice.is_some_and(|prompt| child.turn < prompt.turn && within(mode, live))
                    })
                    .ok_or_else(changed)?
                    .to_owned();
                active.mode = &live_mode;
            }
            let mode_permits = choosing || within(mode, active.mode);
            let narrower =
                child.turn < active.turn && (access_pending || active.mode == &meta.mode) && within(active.mode, mode);
            if result.unanswered
                || meta.latest_turn.is_none_or(|latest| latest < child.turn)
                || record.stop_caught(thread, child.turn)
                || !matches!(
                    record.turn_state(thread, child.turn).map_err(storage)?,
                    Some(TurnState::Working | TurnState::Done | TurnState::Failed)
                )
                || !mode_permits && !narrower
                || !record.can_resume_requests(thread, child.turn, mode_permits)
                || task.access.limited() && record.check_assignment_project(thread, assignment).is_err()
                || !record.goal_inputs_visible(thread, child.turn).map_err(storage)?
                || !matches!(
                    record.goal_turn(thread, child.turn).map_err(storage)?,
                    crate::store::GoalTurn::Open | crate::store::GoalTurn::Unscoped
                )
            {
                return Err(refused(
                    "Lever could not confirm access. Check the task and its folder before resuming.",
                ));
            }
            if saved {
                self.verify_delegate_access(thread, active, &meta.harness_instance, folders, result)?;
                continue;
            }
            let session = if task.access.limited() {
                self.verified_limited_session(thread, active, folders, result)?
                    .ok_or_else(changed)?
            } else {
                self.verified_delegate_session(thread, active, folders, result)?
            };
            if meta.harness_session_id.as_ref() != Some(&session)
                || meta.session_instance.as_ref() != Some(&meta.harness_instance)
            {
                return Err(changed());
            }
        }
        Ok(())
    }

    fn set_group_pause(&mut self, parent: &str, group: &str, pause: bool) -> RequestOutcome {
        if self.recorded().group_stop_pending(group) || self.recorded().stop_pending(Some(parent)) {
            return refused("Stop is still in progress.");
        }
        let changes = match self.record().set_group_pause(parent, group, pause) {
            Ok(Some(changes)) => changes,
            Ok(None) => return refused("Choose an attached group in this thread that can still be paused or resumed."),
            Err(err) => return storage(err),
        };
        if pause {
            self.cancel_group_resume(group);
            for (_, task) in &changes {
                if !task.active_and_attached()
                    && !task.child.as_ref().is_some_and(|child| {
                        !task.independent
                            && self.turns.working_turn(&child.thread).is_some_and(|active| {
                                active.waiting_prompt().unwrap_or(active).parked_assignment() == Some(child.turn)
                            })
                    })
                {
                    continue;
                }
                let thread = task.child.as_ref().map(|child| child.thread.as_str());
                self.pause_start_checks(&task.id, thread);
                if let Some(thread) = thread {
                    self.secret_files().hold_inputs_until_next_turn(thread);
                    if let Some(active) = self.turns.working_turn_mut(thread) {
                        active.pause_prompt(task.access.limited());
                    }
                }
            }
        }
        RequestOutcome {
            reply: Some(ok_reply()),
            subscribe: None,
            broadcasts: self.publish_group_changes(changes),
        }
    }

    pub(super) fn publish_group_changes(&mut self, changes: Vec<(String, TaskSummary)>) -> Vec<Broadcast> {
        changes
            .into_iter()
            .map(|(parent, task)| {
                if task.system_copy.is_some()
                    && task.active_and_attached()
                    && let Some(child) = &task.child
                {
                    self.pending_actions()
                        .set_copy_creation_paused(&child.thread, child.turn, task.group_paused());
                }
                if task.pause.is_some() && !task.group_paused() {
                    self.turns.look_for_notices(&parent);
                }
                task_event(parent, task)
            })
            .collect()
    }
}
