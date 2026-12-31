//! The person's Stop of a thread, of one of its turns, or of every thread:
//! what the thread has on its way is withdrawn, what waits behind its turn
//! is dropped, and what works for it is asked to stop.

use super::journal::PendingStop;
use super::wire::{
    Broadcast, RequestOutcome, STOP_UNSAVED, ThreadChange, error_outcome, error_outcome_for_request, error_reply,
    ok_reply, store_failed, thread_updated,
};
use super::{HarnessKey, Service};
use crate::harness::Harness;
use crate::log::Log;
use crate::service::harness_gone::ProcessEnd;
use crate::store::{GroupStop, TaskStop};
use crowbar_protocol::lever::{ErrorCode, StoppedAll, TaskChild};

impl Service {
    pub(super) fn handle_end_wait(&mut self, id: &str, log: &mut Log) -> RequestOutcome {
        let Some(wait) = self.session_waits().find(|wait| wait.wait == id) else {
            return self.end_saved_wait(id, log);
        };
        let key = HarnessKey::Thread(wait.thread.clone());
        if self.slot_has_other_work(&key)
            || self
                .thread_harness(&wait.thread)
                .is_some_and(|h| h.has_background_work() || h.has_background_archive())
            || self.processes_block_end_wait(&wait.thread)
        {
            return error_outcome_for_request(
                ErrorCode::Working,
                "Other work is using this session. Wait for it to finish or stop the whole thread.",
                id,
            );
        }
        if let Some(session) = self
            .thread_harness(&wait.thread)
            .and_then(|h| h.scheduled_session())
            .map(str::to_owned)
            && let Err(error) = self.record().retire_scheduled_session(&wait.thread, &session)
        {
            store_failed(log, &error);
            return error_outcome_for_request(ErrorCode::StorageError, "Lever could not save the Stop. Try again.", id);
        }
        let ended = self.kill_harness_slot(&key, "to end its scheduled jobs", log);
        self.reply_later_all(ended.replies);
        RequestOutcome {
            reply: Some(ok_reply()),
            subscribe: None,
            broadcasts: ended.broadcasts,
        }
    }

    pub(super) fn handle_stop_all(&mut self, log: &mut Log) -> RequestOutcome {
        self.secret_files().stop(None);
        self.forget_stopped_secrets();
        self.cancel_idle_compactions(None);
        self.cancel_checks(None, None);
        self.cancel_launches(None, None);
        self.cancel_all_capabilities();
        self.cancel_image_checks(None, None, None, "Image generation was stopped.");
        self.cancel_all_image_gen(log);
        let mut broadcasts = self.cancel_thread_actions(log);
        self.stop_project_actions(None, None);
        self.pending_actions().videos().cancel_all();
        self.cancel_saved_starts(None, None);
        let queued = self.recorded().queued_threads().unwrap_or_else(|err| {
            store_failed(log, &err);
            self.record().retry_stop(PendingStop::AllQueues);
            Vec::new()
        });
        let threads = self.threads_to_stop(queued, log);
        let inputs = self.recorded().inputs_to_stop(None, None, &threads);
        let read = inputs.is_ok();
        let input_turns = inputs.unwrap_or_else(|err| {
            store_failed(log, &err);
            Vec::new()
        });
        broadcasts.extend(self.stop_action_steers(log));
        broadcasts.extend(self.cancel_suggestions(None));
        for tid in &threads {
            broadcasts.extend(self.stop_thread(tid, None, log));
        }
        broadcasts.extend(self.save_stop(PendingStop::NewWaits(None), log));
        broadcasts.extend(self.save_stop(PendingStop::Waits(None), log));
        broadcasts.extend(self.save_stop(
            PendingStop::Tasks {
                thread: None,
                turn: None,
                returns_from: None,
                children: Vec::new(),
                input_turns,
            },
            log,
        ));
        let reply = if self.recorded().stop_pending(None) {
            error_reply(ErrorCode::StorageError, STOP_UNSAVED)
        } else if !read {
            error_reply(
                ErrorCode::StorageError,
                "Lever asked the work to stop but could not check all task replies.",
            )
        } else {
            StoppedAll { stopped: threads }.into()
        };
        RequestOutcome {
            reply: Some(reply),
            subscribe: None,
            broadcasts,
        }
    }

    fn cancel_image_gen_for_thread(&mut self, thread: &str, turn: Option<u64>, log: &mut Log) {
        let reason = "Image generation was stopped.";
        self.cancel_image_checks(Some(thread), turn, None, reason);
        self.cancel_image_gen_for_thread_with_reason(thread, turn, reason, log);
    }

    pub(super) fn publish_goal_change(
        &mut self,
        saved: &crowbar_protocol::lever::GoalChanged,
        stop: crate::store::GoalStop,
        log: &mut Log,
    ) -> Vec<Broadcast> {
        use crowbar_protocol::lever::GoalChangeKind;
        if saved.replayed {
            return Vec::new();
        }
        self.cancel_goal_integrations(&saved.thread, &saved.goal.goal);
        let stopping = matches!(saved.goal.change, GoalChangeKind::Stop | GoalChangeKind::Correct);
        if stopping {
            self.cancel_goal_checks(&saved.thread, &saved.goal.goal);
            self.stop_goal_actions(&saved.thread, &saved.goal.goal);
        }
        let mut broadcasts = Vec::new();
        if stopping || saved.goal.change == GoalChangeKind::Edit {
            broadcasts.extend(self.withdraw_goal_assignments(&saved.thread, &saved.goal, log));
        }
        if stopping {
            broadcasts.extend(self.stop_goal(stop, log));
        }
        broadcasts.push(super::wire::goals_changed(saved.project.clone(), saved.thread.clone()));
        broadcasts
    }

    fn stop_goal(&mut self, stop: crate::store::GoalStop, log: &mut Log) -> Vec<Broadcast> {
        for (parent, group) in &stop.groups {
            self.cancel_saved_starts(Some(parent), Some(group));
            self.cancel_recoveries(Some(parent), Some(group));
        }
        let mut broadcasts = Vec::new();
        for (thread, dropped) in stop.queued {
            broadcasts.extend(self.announce_dropped(&thread, dropped));
        }
        broadcasts.extend(self.moved_waits(&stop.waits));
        broadcasts.extend(
            stop.tasks
                .into_iter()
                .map(|(parent, task)| super::record::task_event(parent, task)),
        );
        for child in &stop.turns {
            let id = child.thread.as_str();
            let turn = Some(child.turn);
            self.stop_steers_for_turn(id, child.turn);
            self.cancel_checks(Some(id), turn);
            self.cancel_launches(Some(id), turn);
            self.stop_project_actions(Some(id), turn);
            self.cancel_image_gen_for_thread(id, turn, log);
            self.secret_files().stop_turn(Some(id), turn);
            self.withdraw_root_asks_for(id, turn, "Work for this goal was stopped.", log);
            broadcasts.extend(self.withdraw_messages(id, turn, log));
            broadcasts.extend(self.withdraw_stopped_work(id, turn, false, log));
            broadcasts.extend(self.stop_turn_work(id, turn, false, false, log));
        }
        for stopped in stop.turns.chunk_by(|a, b| a.thread == b.thread) {
            self.rearm_queue_after_goal_stop(&stopped[0].thread, Some(stopped));
        }
        self.forget_stopped_secrets();
        broadcasts
    }

    fn cancel_assignment(&mut self, child: &TaskChild, input_turns: &[TaskChild], log: &mut Log) -> Vec<Broadcast> {
        let went_on = self.recorded().went_on_after(child).unwrap_or_else(|err| {
            store_failed(log, &err);
            false
        });
        let continuation = if went_on {
            None
        } else {
            self.hold_assignment_continuation(&child.thread, child.turn)
                .filter(|turn| {
                    !input_turns
                        .iter()
                        .any(|input| input.thread == child.thread && input.turn == *turn)
                })
        };
        let mut broadcasts = Vec::new();
        for turn in std::iter::once(child.turn).chain(continuation) {
            self.cancel_image_gen_for_thread(&child.thread, Some(turn), log);
            broadcasts.extend(self.withdraw_stopped_work(&child.thread, Some(turn), false, log));
            broadcasts.extend(self.stop_turn(&child.thread, Some(turn), false, log));
        }
        broadcasts
    }

    fn stop_input_turns<'a>(
        &mut self,
        inputs: impl IntoIterator<Item = &'a TaskChild>,
        log: &mut Log,
    ) -> Vec<Broadcast> {
        let mut broadcasts = Vec::new();
        for input in inputs {
            let thread = input.thread.as_str();
            let turn = Some(input.turn);
            self.stop_steers_for_turn(thread, input.turn);
            self.cancel_checks(Some(thread), turn);
            self.cancel_launches(Some(thread), turn);
            self.stop_project_actions(Some(thread), turn);
            self.cancel_image_gen_for_thread(thread, turn, log);
            broadcasts.extend(self.withdraw_messages(thread, turn, log));
            broadcasts.extend(self.withdraw_stopped_work(thread, turn, false, log));
            broadcasts.extend(self.stop_turn_work(thread, turn, false, false, log));
        }
        broadcasts
    }

    pub(super) fn cancel_delegate(&mut self, stop: TaskStop, log: &mut Log) -> RequestOutcome {
        let mut broadcasts = self.save_stop(PendingStop::Delegate(stop.clone()), log);
        for child in std::iter::once(&stop.child).chain(&stop.below) {
            broadcasts.extend(self.cancel_assignment(child, &stop.input_turns, log));
        }
        broadcasts.extend(self.stop_input_turns(&stop.input_turns, log));
        let reply = if stop
            .turns()
            .any(|child| self.recorded().work_stop_pending(&child.thread))
        {
            error_reply(ErrorCode::StorageError, STOP_UNSAVED)
        } else {
            ok_reply()
        };
        RequestOutcome {
            reply: Some(reply),
            subscribe: None,
            broadcasts,
        }
    }

    pub(super) fn stop_group(&mut self, stop: GroupStop, log: &mut Log) -> RequestOutcome {
        if self.recorded().group_stop_pending(&stop.group) {
            return error_outcome(ErrorCode::StorageError, STOP_UNSAVED);
        }
        self.cancel_saved_starts(Some(&stop.parent), Some(&stop.group));
        self.cancel_recoveries(Some(&stop.parent), Some(&stop.group));
        let mut broadcasts = self.save_stop(PendingStop::Group(stop.clone()), log);
        if stop.by_person {
            for child in &stop.children {
                self.hold_assignment_continuation(&child.thread, child.turn);
            }
            for thread in stop.whole_threads() {
                let group_inputs = stop.input_owners.iter().any(|(_, owner)| owner == thread);
                broadcasts.extend(self.stop_attached_thread(thread, group_inputs, log));
            }
        } else {
            for child in &stop.children {
                broadcasts.extend(self.cancel_assignment(child, &stop.input_turns, log));
            }
        }
        broadcasts.extend(self.stop_input_turns(&stop.input_turns, log));
        let record = self.recorded();
        let reply = if record.group_work_stop_pending(&stop.group)
            || stop.threads().any(|thread| record.work_stop_pending(thread))
        {
            error_reply(ErrorCode::StorageError, STOP_UNSAVED)
        } else {
            ok_reply()
        };
        RequestOutcome {
            reply: Some(reply),
            subscribe: None,
            broadcasts,
        }
    }

    pub(super) fn escalate_command_stop(&mut self, thread: &str, call: &str, log: &mut Log) -> Option<Broadcast> {
        if self.force_stop_process(thread, call) {
            return None;
        }
        let (turn, helper) = self.recorded().command_owner(thread, call)?;
        let patch = crate::store::ActPatch {
            thread_id: thread,
            turn_number: turn,
            harness_call_id: call,
            is_new: true,
            kind: None,
            title: None,
            state: Some(&crowbar_protocol::lever::ActState::Background),
            detail: Some("The harness hasn’t stopped this command. Stop the thread to end all its work."),
            replace_detail: true,
        };
        self.record().command_state(&patch, helper.as_deref(), log)
    }

    pub(super) fn handle_stop_command(&mut self, thread: &str, act: &str) -> RequestOutcome {
        if !self.stop_running_command(thread, act) {
            return error_outcome(ErrorCode::Refused, "That command has stopped or is already stopping.");
        }
        RequestOutcome {
            reply: Some(ok_reply()),
            ..Default::default()
        }
    }

    pub(super) fn handle_stop(
        &mut self,
        thread_id: &str,
        requested_turn: Option<u64>,
        log: &mut Log,
    ) -> RequestOutcome {
        self.stop_in_scope(thread_id, requested_turn, None, log)
    }

    pub(super) fn stop_in_scope(
        &mut self,
        thread_id: &str,
        requested_turn: Option<u64>,
        reviewed: Option<&std::collections::HashSet<&str>>,
        log: &mut Log,
    ) -> RequestOutcome {
        if requested_turn.is_none() {
            self.cancel_saved_starts(Some(thread_id), None);
        }
        let mut current = self.recorded().working_turn_number(thread_id);
        let mut unreadable = false;
        let known = self.recorded().known_children(thread_id, requested_turn);
        if current.is_none() && (requested_turn.is_some() || (!self.has_work_to_stop(thread_id) && known.is_empty())) {
            match self.recorded().meta(thread_id) {
                Ok(None) => return error_outcome(ErrorCode::NoThread, &format!("There is no thread {thread_id}.")),
                Ok(Some(meta)) => current = meta.current_turn,
                Err(err) if requested_turn.is_none() => {
                    self.cancel_checks(Some(thread_id), None);
                    return RequestOutcome {
                        broadcasts: self.cancel_suggestions(Some(thread_id)),
                        ..error_outcome(ErrorCode::StorageError, &err)
                    };
                }
                Err(err) => {
                    store_failed(log, &err);
                    unreadable = true;
                }
            }
        }
        let scoped = requested_turn.is_some() && requested_turn != current;
        let returns_from = requested_turn.filter(|_| scoped);
        if let Some(turn) = returns_from
            && !self.recorded().knows_turn(thread_id, turn)
        {
            match self.recorded().turn_state(thread_id, turn) {
                Ok(Some(_)) => {}
                Ok(None) => {
                    return RequestOutcome {
                        reply: Some(ok_reply()),
                        ..Default::default()
                    };
                }
                Err(err) => {
                    store_failed(log, &err);
                    return error_outcome(
                        ErrorCode::StorageError,
                        "Lever could not check that turn. Try Stop again.",
                    );
                }
            }
        }
        self.cancel_checks(Some(thread_id), returns_from);
        self.cancel_launches(Some(thread_id), returns_from);
        self.stop_project_actions(Some(thread_id), returns_from);
        self.cancel_image_gen_for_thread(thread_id, requested_turn, log);
        let (children, mut read) = match self.recorded().attached_children(thread_id, requested_turn) {
            Ok(children) => (children, true),
            Err(err) => {
                store_failed(log, &err);
                (known, false)
            }
        };
        let input_turns = self
            .recorded()
            .inputs_to_stop(Some(thread_id), requested_turn, &children)
            .unwrap_or_else(|err| {
                store_failed(log, &err);
                read = false;
                Vec::new()
            });
        let mut broadcasts = if scoped {
            let mut events = self.withdraw_messages(thread_id, requested_turn, log);
            events.extend(self.withdraw_stopped_work(thread_id, requested_turn, false, log));
            events.extend(self.stop_turn(thread_id, requested_turn, false, log));
            events
        } else {
            Vec::new()
        };
        broadcasts.extend(self.stop_attached_in_scope(&children, reviewed, log));
        if requested_turn.is_some() {
            let separate = input_turns
                .iter()
                .filter(|input| input.thread != thread_id && !children.contains(&input.thread));
            broadcasts.extend(self.stop_input_turns(separate, log));
        }
        if !scoped {
            broadcasts.extend(self.cancel_suggestions(Some(thread_id)));
            broadcasts.extend(self.stop_thread(thread_id, requested_turn, log));
        }
        let children_saved = !children
            .iter()
            .chain(input_turns.iter().map(|input| &input.thread))
            .any(|id| self.recorded().stop_pending(Some(id)));
        let tasks_saved = self.record_stop(
            PendingStop::Tasks {
                thread: Some(thread_id.into()),
                turn: requested_turn,
                returns_from,
                children,
                input_turns,
            },
            &mut broadcasts,
            log,
        );
        let reply = if !tasks_saved || !children_saved || self.recorded().parent_stop_pending(thread_id, requested_turn)
        {
            error_reply(ErrorCode::StorageError, STOP_UNSAVED)
        } else if unreadable {
            error_reply(
                ErrorCode::StorageError,
                "Lever could not check the latest turn. It only asked work on the requested turn to stop.",
            )
        } else if !read {
            error_reply(
                ErrorCode::StorageError,
                "Lever asked the work it knows about to stop but could not check all attached threads.",
            )
        } else {
            ok_reply()
        };
        RequestOutcome {
            reply: Some(reply),
            subscribe: None,
            broadcasts,
        }
    }

    pub(super) fn stop_incompatible_delegates(&mut self, thread: &str, mode: &str, log: &mut Log) -> Vec<Broadcast> {
        if super::sides::known(mode) {
            return Vec::new();
        }
        let mut events = Vec::new();
        for child in self.recorded().known_children(thread, None) {
            if matches!(self.recorded().read_only_thread(&child), Ok(None)) {
                continue;
            }
            if self.has_work_to_stop(&child) || self.recorded().waits_for_delegates(&child) {
                events.extend(self.handle_stop(&child, None, log).broadcasts);
            }
        }
        events
    }

    fn withdraw_messages(&mut self, owner: &str, turn: Option<u64>, log: &mut Log) -> Vec<Broadcast> {
        let mut broadcasts = self.record().withdraw_sent(owner, turn, log);
        broadcasts.extend(self.stop_unprompted(owner, turn, log));
        broadcasts
    }

    pub(super) fn keep_sides_within_parents(&mut self, log: &mut Log) -> Vec<Broadcast> {
        let mut broadcasts = Vec::new();
        let mut changed = false;
        let mut judged = super::sides::Judged::default();
        for mut link in self.links_to_keep() {
            if changed {
                match self.recorded().held_link(&link.side) {
                    Ok(Some(now)) => link = now,
                    _ => continue,
                }
            }
            let above = self.troubles_from(&link.parent, &mut judged);
            let stops = self.over_parent(&link, &self.modes_in_use(&link.side), &above);
            if stops {
                broadcasts.extend(self.stop_side_over_parent(&link, log));
            }
            let mut new_mode = false;
            if !link.archived {
                let (kept, events) = self.keep_idle_side(&link, &above, log);
                new_mode = kept;
                broadcasts.extend(events);
            }
            if stops || new_mode {
                changed = true;
            } else {
                judged.remember(link);
            }
        }
        broadcasts.extend(self.take_deferred_broadcasts());
        broadcasts
    }

    fn stop_side_over_parent(&mut self, link: &crate::store::SideLink, log: &mut Log) -> Vec<Broadcast> {
        let side = link.side.as_str();
        let mut broadcasts = Vec::new();
        let key = super::HarnessKey::Thread(side.to_owned());
        let turn_works = self.recorded().working_turn_number(side).is_some();
        let undelivered = self.withdraw_messages(side, None, log);
        if !undelivered.is_empty() {
            let why = super::sides::NOT_DELIVERED;
            broadcasts.extend(self.record_note(side, why, why, !turn_works, log));
            broadcasts.extend(undelivered);
        }
        let works = self.has_work_to_stop(side);
        if (works || self.recorded().waits_for_delegates(side)) && !self.recorded().is_stopping(side) {
            let why = if link.delegate {
                "Stopped because a child can’t have more access than its parent or work in another folder. Check what it changed. The parent can give the rest again."
            } else {
                "Stopped because Side can’t have more access than its parent or work in another folder. Send a message to go on with the parent’s access."
            };
            broadcasts.extend(self.record_note(side, why, why, !turn_works, log));
            broadcasts.extend(self.handle_stop(side, None, log).broadcasts);
        }
        if !turn_works {
            let why = if link.delegate {
                "to keep the child within its parent’s access"
            } else {
                "to keep Side within its parent’s access"
            };
            if works {
                let ended = self.kill_harness_slot(&key, why, log);
                self.reply_later_all(ended.replies);
                broadcasts.extend(ended.broadcasts);
            } else {
                self.stop_harness_slot(&key, why, log);
                broadcasts.extend(self.recover_recorded_thread(side, log));
            }
        }
        broadcasts
    }

    pub(super) fn stop_attached(&mut self, children: &[String], log: &mut Log) -> Vec<Broadcast> {
        self.stop_attached_in_scope(children, None, log)
    }

    fn stop_attached_in_scope(
        &mut self,
        children: &[String],
        reviewed: Option<&std::collections::HashSet<&str>>,
        log: &mut Log,
    ) -> Vec<Broadcast> {
        let mut broadcasts = Vec::new();
        for child in children {
            if reviewed.is_some_and(|ids| !ids.contains(child.as_str())) {
                self.prevent_idle_compaction(child);
                continue;
            }
            broadcasts.extend(self.stop_attached_thread(child, false, log));
        }
        broadcasts
    }

    fn stop_attached_thread(&mut self, child: &str, group_inputs: bool, log: &mut Log) -> Vec<Broadcast> {
        self.cancel_checks(Some(child), None);
        self.cancel_launches(Some(child), None);
        self.stop_project_actions(Some(child), None);
        self.cancel_image_gen_for_thread(child, None, log);
        let mut broadcasts = self.cancel_suggestions(Some(child));
        broadcasts.extend(self.stop_thread_work(child, None, group_inputs, log));
        broadcasts
    }

    fn stop_thread(&mut self, thread_id: &str, requested_turn: Option<u64>, log: &mut Log) -> Vec<Broadcast> {
        self.stop_thread_work(thread_id, requested_turn, false, log)
    }

    fn stop_thread_work(
        &mut self,
        thread_id: &str,
        requested_turn: Option<u64>,
        group_inputs: bool,
        log: &mut Log,
    ) -> Vec<Broadcast> {
        self.cancel_compaction(&super::HarnessKey::Thread(thread_id.to_owned()));
        let mut broadcasts = self.withdraw_messages(thread_id, None, log);
        broadcasts.extend(self.withdraw_stopped_work(thread_id, requested_turn, !group_inputs, log));
        broadcasts.extend(self.stop_turn(thread_id, requested_turn, true, log));
        if self.thread_harness(thread_id).is_some_and(Harness::scheduling) || self.stop_process_group(thread_id) {
            let ended = self.end_thread_processes(thread_id, ProcessEnd::Stop, log);
            self.reply_later_all(ended.replies);
            broadcasts.extend(ended.broadcasts);
        }
        if requested_turn.is_none() && self.recorded().working_turn_number(thread_id).is_none() {
            broadcasts.extend(self.record().settle_thread_compactions(
                thread_id,
                &crowbar_protocol::lever::CompactionState::Cancelled,
                log,
            ));
        }
        if !group_inputs {
            broadcasts.extend(self.drop_stopped_queue(thread_id, log));
            broadcasts.extend(self.hold_archived_waits(thread_id, log));
        }
        broadcasts
    }

    /// Holds a thread's waits until the person's next message to it.
    pub(super) fn hold_archived_waits(&mut self, thread_id: &str, log: &mut Log) -> Vec<Broadcast> {
        let mut broadcasts = self.save_stop(PendingStop::NewWaits(Some(thread_id.into())), log);
        broadcasts.extend(self.save_stop(PendingStop::Waits(Some(thread_id.into())), log));
        broadcasts
    }

    pub(super) fn stop_for_restart(&mut self, thread_id: &str, turn: u64, log: &mut Log) -> Vec<Broadcast> {
        self.cancel_checks(Some(thread_id), Some(turn));
        self.cancel_image_gen_for_thread(thread_id, Some(turn), log);
        self.cancel_compaction(&super::HarnessKey::Thread(thread_id.to_owned()));
        let mut events = self.cancel_suggestions(Some(thread_id));
        events.extend(self.withdraw_stopped_work(thread_id, Some(turn), true, log));
        events.extend(self.stop_turn_work(thread_id, Some(turn), true, false, log));
        events
    }

    pub(super) fn drop_stopped_queue(&mut self, thread_id: &str, log: &mut Log) -> Vec<Broadcast> {
        self.save_stop(PendingStop::Queue(thread_id.into()), log)
    }

    pub(super) fn retry_stops(&mut self, log: &mut Log) -> Vec<Broadcast> {
        let mut events = Vec::new();
        let (tasks, stops): (Vec<_>, Vec<_>) = self
            .record()
            .take_stops()
            .into_iter()
            .partition(|stop| matches!(stop, PendingStop::Tasks { .. }));
        for stop in tasks {
            events.extend(self.save_stop(stop, log));
        }
        for stop in stops {
            let reports_pending = match &stop {
                PendingStop::AllQueues => self.recorded().stop_pending(None),
                PendingStop::Queue(thread) => self.recorded().stop_pending(Some(thread)),
                _ => false,
            };
            if reports_pending {
                self.record().retry_stop(stop);
                continue;
            }
            events.extend(self.save_stop(stop, log));
        }
        events
    }

    fn save_stop(&mut self, stop: PendingStop, log: &mut Log) -> Vec<Broadcast> {
        let mut updates = Vec::new();
        self.record_stop(stop, &mut updates, log);
        updates
    }

    fn record_stop(&mut self, stop: PendingStop, updates: &mut Vec<Broadcast>, log: &mut Log) -> bool {
        let result = match &stop {
            PendingStop::Group(group) => {
                updates.push(thread_updated(&group.parent, ThreadChange::default()));
                self.record().stop_group(group)
            }
            PendingStop::Delegate(stop) => self.record().cancel_task(stop).map(|()| Vec::new()),
            PendingStop::AllQueues => self.recorded().queued_threads().map(|threads| {
                threads
                    .into_iter()
                    .flat_map(|thread| self.stop_thread(&thread, None, log))
                    .collect()
            }),
            PendingStop::Queue(thread) => self.drop_queued(thread),
            PendingStop::GroupQueue { thread, .. } => self
                .record()
                .drop_stopped_group_queue(thread)
                .map(|dropped| self.announce_dropped(thread, dropped)),
            PendingStop::Turn { thread, turn, .. } => self.record().retry_turn_stop(thread, *turn).map(|()| Vec::new()),
            PendingStop::Subagent { id, .. } => self.record().retry_subagent_stop(id, log).map(|()| Vec::new()),
            PendingStop::SubagentLaunch(launch) => self.retry_stopped_launch(launch, log),
            PendingStop::FindDesktopAsks(scope) => {
                let threads = match scope {
                    Some(thread) => vec![thread.clone()],
                    None => self.root_ask_thread_ids(log),
                };
                for thread in threads {
                    self.withdraw_root_asks(&thread, "The person stopped the thread.", log);
                    if !self.recorded().finding_desktop_asks(&thread) {
                        self.desktop_stop_changed(&thread);
                    }
                }
                Ok(Vec::new())
            }
            PendingStop::DesktopAsks { thread, ids } => self.record().stop_desktop_asks(thread, ids).map(|()| {
                self.desktop_stop_changed(thread);
                Vec::new()
            }),
            PendingStop::Waits(thread) => self.hold_waits_for_stop(thread.as_deref(), log),
            PendingStop::NewWaits(thread) => self.record().stop_new_waits(thread.as_deref()).map(|()| Vec::new()),
            PendingStop::Tasks {
                thread,
                turn,
                returns_from,
                children,
                input_turns,
            } => {
                updates.extend(
                    self.recorded()
                        .active_task_parents(thread.as_deref(), *returns_from)
                        .into_iter()
                        .map(|parent| thread_updated(parent, ThreadChange::default())),
                );
                self.record()
                    .stop_tasks(thread.as_deref(), *turn, *returns_from, children, input_turns)
                    .map(|()| Vec::new())
            }
        };
        let mut saved = true;
        let result = result.and_then(|mut events| {
            if matches!(
                stop,
                PendingStop::Group(_) | PendingStop::Tasks { .. } | PendingStop::Delegate(_)
            ) {
                let inputs = self.record().take_stopped_group_inputs()?;
                events.extend(self.moved_waits(&inputs.waits));
                for ask in inputs.asks {
                    self.withdraw_root_asks_for(&ask.thread, Some(ask.turn), "The assignment was stopped.", log);
                }
                for (thread, mut groups) in inputs.queues {
                    if let PendingStop::Group(stop) = &stop {
                        groups.push(stop.group.clone());
                    }
                    groups.sort_unstable();
                    groups.dedup();
                    saved &= self.record_stop(PendingStop::GroupQueue { thread, groups }, &mut events, log);
                }
            }
            Ok(events)
        });
        match result {
            Ok(events) => {
                updates.extend(events);
                saved
            }
            Err(err) => {
                store_failed(log, &err);
                self.record().retry_stop(stop);
                false
            }
        }
    }
}
