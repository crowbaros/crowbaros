use super::super::catalog::UnreadOffer;
use super::super::delegate_access::{MUST_ASK, NO_LONGER_FITS, same_harness, still_given};
use super::super::instances::{CopyOrder, ProjectCheck, ProjectResult, Slot, StartCheck, StartCopy};
use super::super::journal::UNSAVED_RETRY;
use super::super::sides;
use super::super::thread_access::{acts_freely, live_session};
use super::super::turns::NextRead;
use super::super::wire::{Broadcast, ReplyFrame, RequestOutcome, ok_reply, store_failed};
use super::copies::no_copy;
use super::place::ONLY_READS;
use super::plan::Planning;
use super::refusal::{Refusal, UNVERIFIED};
use super::{DelegatePlan, DelegateStatus, FolderFingerprint, ProjectError, Service, ThreadMeta, refused, storage};
use crate::log::Log;
use crate::store::{CopyAdmission, WaitingTask};
use crowbar_protocol::lever::{ErrorCode, InstanceState, LaunchWorkspace, StartNeed};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::Path;
use std::time::Instant;

const FOLDER_CHANGED: &str = "The parent’s folder changed after this work was given. Give it again.";
const FOLDER_UNCHECKED: &str = "Lever could not check the folder in time. Give it again.";

pub(in crate::service) struct PlannedStart {
    pub(in crate::service) waiting: WaitingTask,
    pub(in crate::service) plan: DelegatePlan,
    pub(in crate::service) catalog: Option<FolderFingerprint>,
}

pub(in crate::service) enum NoStart {
    Waits,
    LookAgain,
    CheckBindings(Box<StartCheck>),
    NeedsCopy(Box<CopyOrder>),
    Unchecked(&'static str),
    Unread(Box<UnreadOffer>, String),
    Unsaved(String),
    Refused(String),
}

impl From<RequestOutcome> for NoStart {
    fn from(outcome: RequestOutcome) -> Self {
        let reply = outcome.reply.as_ref();
        let reason = reply.and_then(ReplyFrame::refusal_message).unwrap_or_default().into();
        if reply.and_then(ReplyFrame::refusal_code) == Some(&ErrorCode::StorageError) {
            Self::Unsaved(reason)
        } else {
            Self::Refused(reason)
        }
    }
}

impl Service {
    pub(in crate::service) fn advance_waiting_tasks(&mut self, now: Instant, log: &mut Log) -> Vec<Broadcast> {
        let mut broadcasts = Vec::new();
        let due = self.recorded().any_waiting().and_then(|waiting| {
            if !waiting {
                return Ok(None);
            }
            broadcasts = self.record().end_held_out()?;
            let due = self.recorded().due_tasks()?;
            self.note_start_needs(&due)?;
            Ok(Some(due))
        });
        let due = match due {
            Ok(due) => {
                self.turns.look_at_waiting_tasks_again(None);
                due
            }
            Err(err) => {
                store_failed(log, &err);
                self.turns.look_at_waiting_tasks_again(Some(now + UNSAVED_RETRY));
                return broadcasts;
            }
        };
        let tasks: HashSet<_> = due.iter().flatten().map(|waiting| waiting.task.id.as_str()).collect();
        self.turns.keep_task_starts(&tasks);
        self.end_start_copies(|task| !tasks.contains(task));
        let Some(due) = due else {
            return broadcasts;
        };
        let mut remaining = self.project_places(&due);
        let mut checks = BTreeMap::new();
        let mut preparing = BTreeSet::new();
        let mut resting = BTreeSet::new();
        for waiting in &due {
            let task = waiting.task.id.as_str();
            let slot = self.start_copy_of(task).map(|copy| copy.slot.clone());
            let checking = matches!(slot, Some(Slot::Ordered(_))) || self.task_start_check(task).is_some();
            let copy = match slot {
                Some(Slot::Made(copy, _)) => Some(copy),
                Some(Slot::Failed(error)) => {
                    if let Some(ended) = self.copy_not_made(task, error, now, log) {
                        broadcasts.extend(ended);
                        continue;
                    }
                    None
                }
                Some(Slot::Ordered(_) | Slot::Updated(_)) | None => None,
            };
            let delayed = !checking && self.turns.task_start_waits(task, now);
            let resting_copy = delayed && copy.is_none() && waiting.task.copy.is_some();
            if resting_copy {
                resting.insert(task.to_owned());
            } else if delayed && copy.is_none() {
                checks.insert(task.to_owned(), Some("Waiting to try the start again"));
                continue;
            }
            let mut place = false;
            let next: Result<Option<StartCheck>, String> = (|| {
                if !checking && !resting_copy && copy.is_none() && self.start_waits(waiting)? {
                    checks.insert(task.to_owned(), Some("Waiting for the parent and start checks"));
                    return Ok(None);
                }
                place = self.project_place(waiting, &mut remaining, !resting_copy)?;
                if !place && self.start_copy_of(task).is_some() {
                    self.end_start_copies(|copied| copied == task);
                    return Ok(None);
                }
                if checking || delayed || !place && !self.queue_needs_check(waiting)? {
                    return Ok(None);
                }
                Ok(Some(StartCheck {
                    policy_only: !place,
                    task: task.to_owned(),
                    parent: waiting.parent.clone(),
                    folders: self.folder_rules(waiting.folder.cwd.clone()),
                    targets: None,
                    copy,
                }))
            })();
            match next {
                Ok(None) => {}
                Ok(Some(check)) => broadcasts.extend(self.check_task_start(check, log)),
                Err(err) => {
                    self.end_start_copies(|copied| copied == task);
                    checks.insert(task.to_owned(), Some("Waiting to try the start again"));
                    store_failed(log, &err);
                    self.turns.put_off_task_start(task, now + UNSAVED_RETRY);
                }
            }
            if place {
                let submitted = checking || self.task_start_check(task).is_some();
                if !resting_copy {
                    checks.insert(
                        task.to_owned(),
                        (!submitted).then_some("Waiting to try the start again"),
                    );
                }
                if waiting.task.copy.is_some() && (resting_copy || self.start_in_progress(task)) {
                    preparing.insert(task.to_owned());
                }
            }
        }
        if let Err(err) = self
            .record()
            .set_project_checks(&checks)
            .and_then(|()| self.record().set_preparing_copies(&preparing, &resting))
        {
            store_failed(log, &err);
            self.turns.look_at_waiting_tasks_again(Some(now + UNSAVED_RETRY));
        }
        broadcasts
    }

    fn note_start_needs(&mut self, due: &[WaitingTask]) -> Result<(), String> {
        let record = self.recorded();
        let held_back = |tasks: Vec<WaitingTask>, need: StartNeed| {
            tasks.into_iter().map(move |waiting| (waiting.task.id, need.clone()))
        };
        let mut needs: BTreeMap<_, _> = held_back(record.tasks_ready_under_a_stop()?, StartNeed::Message)
            .chain(held_back(
                record.tasks_ready_under_broken_off_work()?,
                StartNeed::Decision,
            ))
            .collect();
        for waiting in due {
            let task = &waiting.task.id;
            if let Some(need) = self.start_need(waiting)? {
                needs.insert(task.clone(), need);
            }
        }
        self.record().set_start_needs(&needs)
    }

    fn start_need(&self, waiting: &WaitingTask) -> Result<Option<StartNeed>, String> {
        let parent = waiting.parent.as_str();
        if let Some(meta) = self.recorded().meta(parent)?
            && meta.working_turn.is_none()
        {
            if meta.has_pending_move() {
                return Ok(Some(StartNeed::Move));
            }
            if self.access_unconfirmed(parent, &meta)? {
                return Ok(Some(StartNeed::Message));
            }
        }
        Ok(self
            .instance_locked(&waiting.assignment.instance)
            .then_some(StartNeed::Unlock))
    }

    fn start_waits(&self, waiting: &WaitingTask) -> Result<bool, String> {
        let record = self.recorded();
        let parent = waiting.parent.as_str();
        let group = waiting.task.group.as_str();
        let Some(meta) = record.meta(parent)? else {
            return Ok(true);
        };
        if record.group_stop_pending(group)
            || record.stop_pending(Some(parent))
            || record.being_deleted(parent)
            || self.updating_review(parent)
            || meta.has_pending_move()
            || self.giver_changes(parent)
            || self.turn_starting(parent)
            || !live_session(self, parent, &meta)
            || self.access_unconfirmed(parent, &meta)?
            || self.checking_instances()
            || self.instance_settles(&waiting.assignment.instance, &waiting.folder.cwd)
        {
            return Ok(true);
        }
        if waiting.task.after.is_empty() {
            return Ok(false);
        }
        let compared = record.group_tasks(parent, group)?.into_iter().any(|task| {
            waiting.task.after.iter().any(|before| before.task == task.id)
                && task
                    .child
                    .is_some_and(|child| record.comparing_turn(&child.thread, child.turn))
        });
        Ok(compared)
    }

    fn access_unconfirmed(&self, parent: &str, meta: &ThreadMeta) -> Result<bool, String> {
        let kind = self
            .instance_config(meta.session_owner())
            .filter(|instance| instance.enabled && sides::known(&meta.mode))
            .map(|instance| instance.kind);
        Ok(match kind {
            Some(kind) => !self.access_confirmed(parent, kind, &meta.cwd)?,
            None => false,
        })
    }

    fn instance_locked(&self, id: &str) -> bool {
        self.instance_config(id).is_some_and(|instance| {
            instance.enabled && self.instance_status(instance).state.for_work(instance.kind) == InstanceState::Locked
        })
    }

    fn instance_settles(&self, id: &str, cwd: &str) -> bool {
        self.instance_locked(id)
            || self.instance_config(id).is_some_and(|instance| instance.enabled)
                && (self.reading_models(id, cwd) || self.any_free_models_stale_for(id))
    }

    fn check_task_start(&mut self, check: StartCheck, log: &mut Log) -> Vec<Broadcast> {
        let task = check.task.clone();
        if !self.has_project_check_room() {
            self.turns.put_off_task_start(&task, Instant::now() + UNSAVED_RETRY);
            return Vec::new();
        }
        let outcome = self.start_project_check(None, ProjectCheck::StartTask(check));
        let why = match outcome.reply.as_ref().and_then(ReplyFrame::refusal_code) {
            None => return Vec::new(),
            Some(ErrorCode::StorageError) => outcome.into(),
            Some(_) => NoStart::Unchecked(FOLDER_UNCHECKED),
        };
        self.end_start_copies(|copied| copied == task);
        self.start_put_off(&task, why, log)
    }

    fn others_write_in(&self, folder: &str, log: &mut Log) -> bool {
        let folder = Path::new(folder);
        let meets = |cwd: &str| folder.starts_with(cwd) || Path::new(cwd).starts_with(folder);
        match self.recorded().threads_writing() {
            Ok(threads) => threads.iter().any(|thread| meets(&thread.cwd)),
            Err(err) => {
                store_failed(log, &err);
                true
            }
        }
    }

    fn lever_chose_its_copy(&self, task: &str) -> bool {
        let waiting = self.recorded().due_task(task).ok().flatten();
        let copy = waiting.and_then(|waiting| waiting.task.copy);
        copy.is_some_and(|copy| copy.why.is_some())
    }

    fn order_start_copy(&mut self, task: &str, order: CopyOrder, log: &mut Log) -> Vec<Broadcast> {
        let folder = order.source.read().path.clone();
        let slot = Slot::Ordered(order.request.key.clone());
        let others_wrote = self.others_write_in(&folder, log);
        let for_free_parent = order.source.task.as_ref().is_some_and(|task| task.acts_freely);
        let started = self.start_copy(None, order);
        if let Some(reason) = started.reply.as_ref().and_then(ReplyFrame::refusal_message) {
            let reason = no_copy(reason, self.lever_chose_its_copy(task));
            return self.start_put_off(task, NoStart::Refused(reason), log);
        }
        self.prepare_start(StartCopy {
            task: task.to_owned(),
            folder,
            others_wrote,
            for_free_parent,
            slot,
        });
        Vec::new()
    }

    fn copy_not_made(
        &mut self,
        task: &str,
        error: ProjectError,
        now: Instant,
        log: &mut Log,
    ) -> Option<Vec<Broadcast>> {
        if matches!(error, ProjectError::SourceChanged(_)) {
            let others_wrote = self
                .start_copy_of(task)
                .is_some_and(|copy| copy.others_wrote || self.others_write_in(&copy.folder, log));
            if self.turns.copies_again(task, !others_wrote, now) {
                self.end_start_copies(|copied| copied == task);
                return None;
            }
        }
        let reason = no_copy(error.message(), self.lever_chose_its_copy(task));
        Some(self.start_put_off(task, NoStart::Refused(reason), log))
    }

    pub(in crate::service) fn start_put_off(&mut self, task: &str, why: NoStart, log: &mut Log) -> Vec<Broadcast> {
        let now = Instant::now();
        let reason = match why {
            NoStart::Waits => return Vec::new(),
            NoStart::CheckBindings(check) => return self.check_task_start(*check, log),
            NoStart::NeedsCopy(order) => return self.order_start_copy(task, *order, log),
            NoStart::Unchecked(_) if self.turns.task_start_unanswered(task, now) => return Vec::new(),
            NoStart::Unread(offer, reason) => match self.turns.next_read(task, offer.missing(), now) {
                NextRead::Now => {
                    self.read_offer(*offer, log);
                    self.turns.put_off_task_start(task, now);
                    return Vec::new();
                }
                NextRead::AfterARest => return Vec::new(),
                NextRead::Never => reason,
            },
            NoStart::LookAgain => {
                self.turns.put_off_task_start(task, now + UNSAVED_RETRY);
                return Vec::new();
            }
            NoStart::Unsaved(err) => {
                store_failed(log, &err);
                self.turns.put_off_task_start(task, now + UNSAVED_RETRY);
                return Vec::new();
            }
            NoStart::Unchecked(reason) => reason.to_owned(),
            NoStart::Refused(reason) => reason,
        };
        self.record().not_started(task, &reason).unwrap_or_else(|err| {
            store_failed(log, &err);
            self.turns.put_off_task_start(task, now + UNSAVED_RETRY);
            Vec::new()
        })
    }

    fn cannot_take(&self, instance: &str, status: DelegateStatus) -> String {
        let name = self
            .instance_config(instance)
            .map_or(instance, |instance| instance.name.as_str());
        format!("{name} can’t take this work: {}.", status.label())
    }

    pub(in crate::service) fn plan_start(
        &self,
        mut check: StartCheck,
        result: &ProjectResult,
    ) -> Result<PlannedStart, NoStart> {
        let waiting = self.recorded().due_task(&check.task).map_err(NoStart::Unsaved)?;
        let waiting = waiting.ok_or(NoStart::Waits)?;
        let std::task::Poll::Ready(hold) = self
            .recorded()
            .poll_goal_wake(
                &waiting.parent,
                crate::store::GoalWake::Assignment {
                    group: &waiting.task.group,
                    task: &waiting.task.id,
                },
            )
            .map_err(NoStart::Unsaved)?
        else {
            return Err(NoStart::Waits);
        };
        if let Some(held) = hold {
            return Err(NoStart::Refused(
                crowbar_protocol::lever::goal_hold_reason(held)
                    .unwrap_or("The goal changed. Check the current instructions.")
                    .into(),
            ));
        }
        if self.start_waits(&waiting).map_err(NoStart::Unsaved)? || self.project_revision() != check.folders.revision {
            return Err(NoStart::Waits);
        }
        if !self
            .recorded()
            .waiting_goal_current(&waiting)
            .map_err(NoStart::Unsaved)?
        {
            return Err(refused("This goal no longer owns the assignment. Check the project’s goals.").into());
        }
        if let Some(project) = waiting.project.as_deref() {
            let record = self.recorded();
            if record
                .delegation_project(&waiting.parent)
                .map_err(NoStart::Unsaved)?
                .as_deref()
                != Some(project)
            {
                return Err(refused("The parent’s project changed. Give the work again.").into());
            }
            if !check.policy_only {
                let limit = self.assignment_limit(Some(project));
                let budget = record.project_capacity(project, limit).map_err(NoStart::Unsaved)?;
                if budget.active >= usize::from(limit) {
                    return Err(NoStart::Waits);
                }
                self.require_place_for(&waiting.task.id, &waiting.parent)?;
            }
        }
        if result.unanswered {
            return Err(if check.policy_only {
                NoStart::Waits
            } else {
                NoStart::Unchecked(FOLDER_UNCHECKED)
            });
        }
        let choice = &waiting.assignment;
        let cannot_take = |status| NoStart::Refused(self.cannot_take(&choice.instance, status));
        self.delegate_permission(&choice.instance, Some(&[]))
            .map_err(cannot_take)?;
        if !self.project_settings_current(check.folders.revision) {
            return Err(NoStart::LookAgain);
        }
        let parent = self.task_owner(&waiting.parent)?;
        let folder = result
            .folder()
            .filter(|folder| {
                folder.cwd == waiting.folder.cwd
                    && folder.cwd == parent.cwd
                    && waiting.folder.identity == folder.identity
            })
            .ok_or_else(|| refused(FOLDER_CHANGED))?;
        let giving = self.giving(&waiting.parent, &parent)?;
        let instance = self
            .instance_config(&choice.instance)
            .ok_or_else(|| refused("There is no such harness."))?;
        if !instance.enabled {
            return Err(cannot_take(DelegateStatus::Off));
        }
        let limits = self.delegate_project_limits(&folder.cwd, &check.folders, result.matches())?;
        self.delegate_permission(&choice.instance, Some(&limits))
            .map_err(cannot_take)?;
        if self.asks_before_delegating() && !waiting.allowed {
            return Err(refused(MUST_ASK).into());
        }
        let given = still_given(
            &giving.giver(),
            same_harness(giving.instance, instance),
            instance.kind,
            (
                waiting.task.access,
                &waiting.task.mode,
                waiting.task.system_copy.is_some(),
            ),
            self.read_only_offer(instance, &folder.cwd),
            &self.delegate_policy(&giving, instance, &folder.cwd),
            waiting.allowed,
        )
        .map_err(NoStart::Refused)?;
        if waiting.task.system_copy.is_some() {
            let access = self
                .system_copy_access(&giving, instance, &folder.cwd)
                .map_err(NoStart::Refused)?;
            if access != waiting.task.access || !matches!(choice.workspace, Some(LaunchWorkspace::SystemCopy {})) {
                return Err(NoStart::Refused(NO_LONGER_FITS.into()));
            }
        }
        let planning = Planning {
            request: None,
            limits,
            directory: self.delegate_directory(Some(&waiting.parent), &folder.cwd, result)?,
            folder,
            result,
            bindings_checked: check.targets.is_some(),
        };
        if waiting.project.is_none() {
            self.checked_project_budget(&waiting.parent, planning.directory)?;
        }
        if check.policy_only {
            return Err(NoStart::Waits);
        }
        let unread = self.unread_offer(&choice.instance, planning.directory, &choice.model);
        let mut plan = self.plan_delegate(&planning, choice, &given).map_err(|refusal| {
            let reason = match refusal {
                Refusal::Access(reason) | Refusal::Unavailable(reason) => reason,
                Refusal::Status(status) => self.cannot_take(&choice.instance, status),
                Refusal::Request(outcome) => return outcome.into(),
            };
            match unread {
                Some(offer) => NoStart::Unread(Box::new(offer), reason),
                None => NoStart::Refused(reason),
            }
        })?;
        if waiting.task.system_copy.is_some() {
            plan.place_in_system_copy()
                .map_err(|reason| NoStart::Refused(reason.into()))?;
        }
        if self.binding_needed(choice, &plan) {
            let Some((checked, targets)) = &check.targets else {
                check.targets = Some((folder.clone(), BTreeSet::from([choice.instance.clone()])));
                return Err(NoStart::CheckBindings(Box::new(check)));
            };
            if checked != folder || !targets.contains(&choice.instance) || !result.bindings_current(self, targets) {
                return Err(NoStart::Unchecked(UNVERIFIED));
            }
        }
        if let Some(LaunchWorkspace::Copy(options)) = &choice.workspace {
            let DelegatePlan::Parent { copy, .. } = &mut plan else {
                return Err(NoStart::Refused(ONLY_READS.into()));
            };
            let why = waiting.task.copy.as_ref().and_then(|copy| copy.why.clone());
            let admitted = Some(CopyAdmission {
                owner: waiting.project.as_deref(),
                checked: planning.directory.projects().unwrap_or_default(),
                root: waiting.copy_root.as_ref(),
            });
            let Some(StartCopy {
                slot: Slot::Made(made, read),
                for_free_parent,
                ..
            }) = self.start_copy_of(&check.task)
            else {
                if let (Some(project), Some(branch)) = (&waiting.project, &options.branch)
                    && self.releasing_copy_branch(project, branch, waiting.copy_root.as_ref().map(|root| &root.project))
                {
                    return Err(NoStart::LookAgain);
                }
                let order = self.copy_order(&waiting.parent, &parent, folder, (choice, options), None, admitted);
                return Err(match order {
                    Ok(order) => NoStart::NeedsCopy(order),
                    Err(ProjectError::Storage(err)) => NoStart::Unsaved(err),
                    Err(error) => NoStart::Refused(no_copy(error.message(), why.is_some())),
                });
            };
            if *for_free_parent && !acts_freely(&giving.mode) {
                return Err(NoStart::Refused(NO_LONGER_FITS.into()));
            }
            let copied = self
                .copied_folder(&waiting.parent, &parent, &giving.mode, admitted)
                .map_err(|refusal| match refusal {
                    Refusal::Access(reason) | Refusal::Unavailable(reason) => {
                        NoStart::Refused(no_copy(&reason, why.is_some()))
                    }
                    Refusal::Status(status) => cannot_take(status),
                    Refusal::Request(outcome) => outcome.into(),
                })?;
            if copied.project != made.project || copied.source != made.source {
                return Err(NoStart::Refused(no_copy(FOLDER_CHANGED, why.is_some())));
            }
            let taken = self.take(&check.folders, choice, (made, read), why, result);
            *copy = Some(taken.map_err(|refusal| match refusal {
                Refusal::Access(reason) | Refusal::Unavailable(reason) => NoStart::Refused(reason),
                Refusal::Status(status) => cannot_take(status),
                Refusal::Request(outcome) => outcome.into(),
            })?);
        }
        let catalog = planning.directory.fingerprint();
        Ok(PlannedStart { waiting, plan, catalog })
    }

    pub(in crate::service) fn withdraw_task(&mut self, parent: &str, task: String) -> RequestOutcome {
        let page = crate::store::TaskResultPage { task, offset: 0 };
        match self.recorded().task_result(parent, &page) {
            Ok(Some(result)) if result.task.waits_to_start() => self.stop_waiting_task(&page.task),
            Ok(Some(result))
                if result.task.unstarted() && result.task.state == crowbar_protocol::lever::TaskState::Stopped =>
            {
                RequestOutcome {
                    reply: Some(ok_reply()),
                    subscribe: None,
                    broadcasts: Vec::new(),
                }
            }
            Ok(_) => refused("This task is no longer waiting to start in this thread. Check the group again."),
            Err(err) => storage(err),
        }
    }

    pub(in crate::service) fn stop_waiting_task(&mut self, task: &str) -> RequestOutcome {
        match self.record().cancel_waiting(task) {
            Ok(broadcasts) if broadcasts.is_empty() => refused("This task no longer waits to start. Check it again."),
            Ok(broadcasts) => RequestOutcome {
                reply: Some(ok_reply()),
                subscribe: None,
                broadcasts,
            },
            Err(err) => storage(err),
        }
    }
}
