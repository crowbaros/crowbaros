//! Starting an assignment again after a start that failed before its prompt
//! left Lever. The turn stays open while it waits, so Stop, its queue and a
//! restart of Lever treat it as any turn whose prompt was not sent.

use super::{HarnessKey, Service, SessionStart, TaskContext, TurnDispatch, TurnTracker, WorkingTurn};
use crate::harness::Failure;
use crate::harness::task_failure::{INDEPENDENT, UNAVAILABLE};
use crate::log::Log;
use crate::project::ProjectError;
use crate::service::reminder::{Authority, Effect, Event, Facts, Reminder, State};
use crate::service::wire::{Broadcast, store_failed};
use crate::store::NextStart;
use crowbar_protocol::lever::{FailureCause, StartFailure, TaskSummary};
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

const START_AGAIN_AFTER: Duration = Duration::from_secs(2);
const LONGER_EACH_TIME: u32 = 4;
const MOST_BETWEEN_COPIES: u32 = 30;

/// What follows a start that failed.
pub(super) enum AfterFailure {
    StartsAgain(Vec<Broadcast>),
    /// Nothing was sent, and every start is used.
    Spent(Vec<Broadcast>),
    /// The failure ends the turn as any other does.
    Ends,
}

fn wait_before(first: Duration, start: u32) -> Duration {
    first.saturating_mul(LONGER_EACH_TIME.saturating_pow(start.saturating_sub(2)))
}

fn wait_before_copy(first: Duration, lost: u32) -> Duration {
    if lost < NextStart::LIMIT {
        wait_before(first, lost + 1)
    } else {
        first.saturating_mul(MOST_BETWEEN_COPIES)
    }
}

#[derive(Default)]
pub(super) struct TaskStarts {
    put_off: HashMap<String, PutOff>,
    look_again: Option<Instant>,
    restore_reminders: Option<Instant>,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(in crate::service) enum Missing {
    Folder,
    Models,
    Efforts,
    Source,
}

pub(in crate::service) enum NextRead {
    Now,
    AfterARest,
    Never,
}

#[derive(Default)]
struct PutOff {
    queue_policy: Option<(u64, String)>,
    tries: HashMap<Missing, u32>,
    rested_for: Option<Missing>,
    lost_copies: u32,
    until: Option<Instant>,
}

impl TurnTracker {
    pub(in crate::service) fn look_at_waiting_tasks_again(&mut self, at: Option<Instant>) {
        self.task_starts.look_again = at;
    }

    pub(in crate::service) fn keep_task_starts(&mut self, due: &HashSet<&str>) {
        self.task_starts.put_off.retain(|task, _| due.contains(task.as_str()));
    }

    pub(in crate::service) fn queue_policy_changed(&mut self, task: &str, revision: u64, mode: String) -> bool {
        let state = self.task_starts.put_off.entry(task.to_owned()).or_default();
        let policy = (revision, mode);
        if state.queue_policy.as_ref() == Some(&policy) {
            return false;
        }
        state.queue_policy = Some(policy);
        true
    }

    pub(in crate::service) fn put_off_task_start(&mut self, task: &str, until: Instant) {
        self.task_starts.put_off.entry(task.to_owned()).or_default().until = Some(until);
    }

    pub(in crate::service) fn task_start_unanswered(&mut self, task: &str, now: Instant) -> bool {
        let start = self.task_starts.put_off.entry(task.to_owned()).or_default();
        *start.tries.entry(Missing::Folder).or_default() += 1;
        self.rests_before_next_try(task, Missing::Folder, now)
    }

    pub(in crate::service) fn copies_again(&mut self, task: &str, counts: bool, now: Instant) -> bool {
        let first = self.start_again_after.unwrap_or(START_AGAIN_AFTER);
        let start = self.task_starts.put_off.entry(task.to_owned()).or_default();
        let before = start.tries.get(&Missing::Source).copied().unwrap_or_default();
        let counted = if counts { before + 1 } else { 0 };
        start.tries = HashMap::from([(Missing::Source, counted)]);
        start.lost_copies = start.lost_copies.saturating_add(1);
        start.until = Some(now + wait_before_copy(first, start.lost_copies));
        counted < NextStart::LIMIT
    }

    pub(in crate::service) fn next_read(&mut self, task: &str, missing: Missing, now: Instant) -> NextRead {
        let start = self.task_starts.put_off.entry(task.to_owned()).or_default();
        let tried = start.tries.entry(missing).or_default();
        if *tried == 0 || start.rested_for == Some(missing) {
            *tried += 1;
            start.rested_for = None;
            return NextRead::Now;
        }
        if !self.rests_before_next_try(task, missing, now) {
            return NextRead::Never;
        }
        self.task_starts.put_off.entry(task.to_owned()).or_default().rested_for = Some(missing);
        NextRead::AfterARest
    }

    fn rests_before_next_try(&mut self, task: &str, missing: Missing, now: Instant) -> bool {
        let first = self.start_again_after.unwrap_or(START_AGAIN_AFTER);
        let start = self.task_starts.put_off.entry(task.to_owned()).or_default();
        let next = start.tries.get(&missing).copied().unwrap_or_default() + 1;
        start.until = Some(now + wait_before(first, next));
        next <= NextStart::LIMIT
    }

    pub(in crate::service) fn task_start_waits(&mut self, task: &str, now: Instant) -> bool {
        self.task_starts.put_off.get_mut(task).is_some_and(|start| {
            start.until.take_if(|until| *until <= now);
            start.until.is_some()
        })
    }

    pub(in crate::service) fn retrying_copy(&self, task: &str) -> bool {
        self.task_starts
            .put_off
            .get(task)
            .is_some_and(|start| start.lost_copies > 0)
    }

    fn starts_due(&self, now: Instant) -> Vec<(String, u64)> {
        let mut due: Vec<_> = self
            .working_turns()
            .filter_map(|(thread, active)| match active.dispatch {
                TurnDispatch::WaitingToStartAgain { due } if due <= now => Some((due, thread.clone(), active.turn)),
                _ => None,
            })
            .collect();
        due.sort();
        due.into_iter().map(|(_, thread, turn)| (thread, turn)).collect()
    }
}

impl Service {
    /// Sets how long an assignment waits before its second start. The third
    /// waits longer.
    pub fn set_start_again_after(&mut self, wait: Duration) {
        self.turns.start_again_after = Some(wait);
    }

    pub(in crate::service) fn waits_to_start_again(&self, thread: &str) -> bool {
        self.turns
            .working_turn(thread)
            .is_some_and(|active| matches!(active.dispatch, TurnDispatch::WaitingToStartAgain { .. }))
    }

    pub(in crate::service) fn next_start_again(&self) -> Option<Duration> {
        let now = Instant::now();
        self.turns
            .working_turns()
            .filter_map(|(thread, active)| match active.dispatch {
                TurnDispatch::WaitingToStartAgain { due } => match self.recorded().assignment_paused(thread) {
                    Ok(false) => Some(due),
                    Err(_) if active.reminder.is_some() => Some(due),
                    _ => None,
                },
                _ => None,
            })
            .chain(self.turns.task_starts.restore_reminders)
            .min()
            .map(|due| due.saturating_duration_since(now))
    }

    pub(in crate::service) fn next_task_start(&self) -> Option<Duration> {
        let starts = &self.turns.task_starts;
        let next = starts
            .look_again
            .or_else(|| starts.put_off.values().filter_map(|start| start.until).min())?;
        Some(next.saturating_duration_since(Instant::now()))
    }

    pub(super) fn start_failed(
        &mut self,
        thread: &str,
        turn: u64,
        reason: &StartFailure,
        log: &mut Log,
    ) -> AfterFailure {
        let Some(active) = self.turns.working_turn(thread).filter(|active| {
            active.turn == turn
                && active.stop_asked.is_none()
                && active.recovery.is_none()
                && active.reminder.is_none()
                && !active.unsaved
                && !matches!(
                    active.dispatch,
                    TurnDispatch::WaitingToStartAgain { .. }
                        | TurnDispatch::PromptInFlight { .. }
                        | TurnDispatch::HarnessStarted { .. }
                )
        }) else {
            return AfterFailure::Ends;
        };
        let session = active.existing_session_id.clone();
        let next = match self.record().start_failed(thread, turn, session.as_deref(), reason) {
            Ok(NextStart::No) => return AfterFailure::Ends,
            Ok(next) => next,
            Err(err) => {
                store_failed(log, &err);
                return AfterFailure::Ends;
            }
        };
        let mut broadcasts = match reason {
            StartFailure::Exited => self.note_last_words(thread, log),
            _ => Vec::new(),
        };
        self.stop_harness_slot(
            &HarnessKey::Thread(thread.to_owned()),
            "after its assignment could not start",
            log,
        );
        self.cancel_prompt_check(thread, turn);
        self.forget_changes(thread, turn, log);
        self.catalog.forget_pending_effort(thread);
        self.catalog.mode_settled(thread);
        let NextStart::Waits(start) = next else {
            return AfterFailure::Spent(broadcasts);
        };
        let due = Instant::now() + wait_before(self.turns.start_again_after.unwrap_or(START_AGAIN_AFTER), start);
        if let Some(active) = self.turns.working_turn_mut(thread) {
            active.dispatch = TurnDispatch::WaitingToStartAgain { due };
            if active.system_copy.take().is_some() {
                self.pending_actions
                    .cancel_for_turn(thread, Some(turn), "Retrying system copy setup.");
            }
            active.auto_verified = false;
            active.model_before_switch = None;
            active.heard_before_prompt = false;
            active.instructions = SessionStart::default();
        }
        broadcasts.extend(self.record().task_changed(thread, turn, log));
        AfterFailure::StartsAgain(broadcasts)
    }

    /// Keeps what a harness that could not start wrote outside its protocol.
    fn note_last_words(&mut self, thread: &str, log: &mut Log) -> Vec<Broadcast> {
        let said = self
            .thread_harness(thread)
            .and_then(crate::harness::Harness::off_protocol)
            .and_then(crate::harness::OffProtocolTail::collect);
        said.map_or_else(Vec::new, |said| self.note_harness_exit(thread, &said.tail, log))
    }

    /// Drops the folder as an earlier start saw it, so that the next one looks
    /// again.
    pub(super) fn forget_changes(&mut self, thread: &str, turn: u64, log: &mut Log) {
        if let Some(target) = self.turns.changes.forget(thread, turn)
            && let Err(error) = self.record().forget_changes(&target)
        {
            store_failed(log, error.message());
        }
    }

    /// Ends the turn of a harness that exited by itself before its prompt was
    /// sent, or leaves it open for the next start.
    pub(in crate::service) fn exited_before_prompt(
        &mut self,
        thread: &str,
        why: &str,
        log: &mut Log,
    ) -> Option<Vec<Broadcast>> {
        let turn = self.turns.working_turn_number(thread)?;
        match self.start_failed(thread, turn, &StartFailure::Exited, log) {
            AfterFailure::StartsAgain(broadcasts) => Some(broadcasts),
            AfterFailure::Spent(mut broadcasts) => {
                let failure = Failure::new(why.to_owned(), Some(FailureCause::HarnessStopped));
                broadcasts.extend(self.fail_turn(thread, turn, failure, log));
                Some(broadcasts)
            }
            AfterFailure::Ends => None,
        }
    }

    pub(in crate::service) fn restore_due_reminders(&mut self, now: Instant) {
        if self.turns.task_starts.restore_reminders.is_some_and(|due| due <= now) {
            self.restore_unsent_turns();
        }
    }

    pub(in crate::service) fn restore_reminder_history(
        &self,
        thread: &str,
        active: &mut WorkingTurn,
        harness: &str,
    ) -> Result<(), String> {
        let reason = crate::handoff::HandoffReason::Harness {
            from_harness: harness,
            to_harness: harness,
        };
        active.handoff_prompt = self.handoff_history(thread, active.turn, reason)?;
        active.handoff_pending = active.handoff_prompt.is_some();
        Ok(())
    }

    pub(in crate::service) fn restore_reminders(&mut self, saved: Result<Vec<crate::store::UnsentReminder>, String>) {
        let due = Instant::now();
        let retry = Some(due + START_AGAIN_AFTER);
        let Ok(saved) = saved else {
            self.turns.task_starts.restore_reminders = retry;
            return;
        };
        self.turns.task_starts.restore_reminders = None;
        for saved in saved {
            let thread = saved.owner.child.thread.clone();
            let turn = saved.turn;
            let Some(index) = self
                .turns
                .recovering_reminders
                .iter()
                .position(|run| run.thread == thread && run.turn == turn)
            else {
                continue;
            };
            if !self.turns.has_working_turn(&thread) {
                let Ok(Some(meta)) = self.recorded().meta(&thread) else {
                    self.turns.task_starts.restore_reminders = retry;
                    continue;
                };
                if saved.held_access {
                    self.turns.task_starts.restore_reminders = retry;
                    continue;
                }
                let mut active = WorkingTurn::harness(turn, meta.clone(), TurnDispatch::WaitingToStartAgain { due });
                if saved.retired
                    && self
                        .restore_reminder_history(&thread, &mut active, &meta.harness_name)
                        .is_err()
                {
                    self.turns.task_starts.restore_reminders = retry;
                    continue;
                }
                active.message = saved.message;
                active.desired_model = meta.model;
                active.desired_effort = meta.effort;
                active.desired_switches = meta.switches;
                self.turns.begin_working_turn(thread.clone(), active);
            }
            let Some(active) = self.turns.working_prompt_mut(&thread, turn) else {
                self.turns.task_starts.restore_reminders = retry;
                continue;
            };
            if active.reminder.is_none() {
                active.folder = saved.folder;
                active.task_context =
                    (!saved.independent).then_some(TaskContext::FollowUp(Some(saved.owner.child.turn)));
                active.reminder = Some(Box::new(Reminder {
                    owner: saved.owner,
                    wait: saved.wait_id,
                    state: State::Unsent(turn),
                }));
            }
            self.turns.recovering_reminders.swap_remove(index);
        }
    }

    fn restored_session(&self, thread: &str, active: &WorkingTurn) -> Result<(String, Option<String>), Facts> {
        let storage = |_: String| Facts::Storage;
        let record = self.recorded();
        let authority = record.reminder_authority(thread, active.turn)?;
        if record.assignment_paused(thread).map_err(storage)? {
            return Err(Facts::Paused);
        }
        let owner = &active.reminder.as_ref().ok_or(Facts::Missing)?.owner;
        let meta = record.meta(thread).map_err(storage)?.ok_or(Facts::Missing)?;
        if authority == Authority::Attached {
            let Some((_, task)) = record
                .request_assignment(&crowbar_protocol::lever::TaskChild {
                    thread: thread.to_owned(),
                    turn: active.turn,
                })
                .map_err(storage)?
            else {
                return Err(Facts::Withdrawn);
            };
            if task.id != owner.task
                || task.child.as_ref() != Some(&owner.child)
                || task.independent
                || task.access.limited()
                || task.instance != meta.harness_instance
                || self.delegate_permission(&task.instance, Some(&[])).is_err()
            {
                return Err(Facts::Withdrawn);
            }
        }
        if meta.working_turn != Some(active.turn)
            || meta.has_pending_move()
            || meta.needs_handoff && !active.handoff_pending
            || meta.mode != active.mode
            || meta.cwd != active.cwd
        {
            return Err(Facts::Withdrawn);
        }
        record
            .assignment_parents(thread, active.turn)
            .map_err(|error| match error {
                ProjectError::Storage(_) => Facts::Storage,
                _ => Facts::Withdrawn,
            })?;
        record.check_kept_copy(thread).map_err(|error| match error {
            ProjectError::Storage(_) => Facts::Storage,
            _ => Facts::Moved,
        })?;
        let access = if self.configured_access(&meta.harness_instance) {
            let chosen = match record.access_config(thread).map_err(storage)? {
                Some((_, cwd)) if cwd == active.cwd => false,
                None if crowbar_protocol::lever::AccessMode::parse(&active.mode).is_some()
                    && record.reminder_access_choice(thread, active.turn).map_err(storage)? =>
                {
                    true
                }
                _ => return Err(Facts::Withdrawn),
            };
            Some(
                record
                    .saved_access(thread)
                    .map_err(storage)?
                    .next_request(&active.mode, chosen)
                    .ok_or(Facts::Missing)?,
            )
        } else {
            None
        };
        Ok((meta.harness_instance, access))
    }

    fn resume_reminder(&mut self, thread: &str, turn: u64, log: &mut Log) -> Vec<Broadcast> {
        let Some(active) = self.turns.working_turn(thread) else {
            return Vec::new();
        };
        let session = self.restored_session(thread, active);
        let unavailable = session
            .as_ref()
            .ok()
            .and_then(|(instance, _)| self.resolve_send_instance(instance, true, None).err());
        let facts = if unavailable.is_some() {
            Facts::Busy
        } else {
            session.as_ref().err().copied().unwrap_or(Facts::Current)
        };
        let effect = self.reminder_event(thread, turn, Event::Resume(turn), facts);
        match (effect, session) {
            (Effect::StartSession, Ok((instance, access))) => {
                if let Some(active) = self.turns.working_turn_mut(thread) {
                    active.access = access;
                }
                self.restart_session(thread, turn, &instance, log)
            }
            (Effect::Defer(reason), _) => {
                self.defer_reminder_session(thread, reason, log);
                if let Some(message) = unavailable
                    .as_ref()
                    .and_then(|outcome| outcome.reply.as_ref())
                    .and_then(|reply| reply.refusal_message())
                {
                    return self.record().reminder_waiting(thread, turn, message, log);
                }
                Vec::new()
            }
            _ => self.reminder_blocked(thread, turn, effect, log),
        }
    }

    pub(super) fn session_check_failed(
        &mut self,
        thread: &str,
        turn: u64,
        error: &ProjectError,
        log: &mut Log,
    ) -> Vec<Broadcast> {
        let facts = match error {
            ProjectError::Storage(_) => Facts::Storage,
            _ => Facts::Withdrawn,
        };
        if let Effect::Defer(reason) = self.reminder_event(thread, turn, Event::Resume(turn), facts) {
            self.defer_reminder_session(thread, reason, log);
            return Vec::new();
        }
        self.fail_turn(thread, turn, error.message().to_owned(), log)
    }

    fn defer_reminder_session(&mut self, thread: &str, reason: Facts, log: &mut Log) {
        if reason != Facts::Paused
            && let Some(active) = self.turns.working_turn_mut(thread)
        {
            active.dispatch = TurnDispatch::WaitingToStartAgain {
                due: Instant::now() + START_AGAIN_AFTER,
            };
        }
        if reason == Facts::Storage {
            store_failed(log, reason.message());
        }
    }

    pub(in crate::service) fn start_again(&mut self, now: Instant, log: &mut Log) -> Vec<Broadcast> {
        let mut broadcasts = Vec::new();
        for (thread, turn) in self.turns.starts_due(now) {
            if self
                .turns
                .working_turn(&thread)
                .is_some_and(|active| active.reminder.is_some())
            {
                broadcasts.extend(self.resume_reminder(&thread, turn, log));
            } else if self.recorded().assignment_paused(&thread) == Ok(false) {
                broadcasts.extend(self.start_turn_again(&thread, turn, log));
            }
        }
        broadcasts
    }

    fn start_turn_again(&mut self, thread: &str, turn: u64, log: &mut Log) -> Vec<Broadcast> {
        let instance = self
            .recorded()
            .meta(thread)
            .ok()
            .flatten()
            .map(|meta| meta.harness_instance)
            .filter(|_| self.is_thread_instance_runnable(thread));
        let Some(instance) = instance else {
            return self.fail_turn(thread, turn, UNAVAILABLE, log);
        };
        if let Err(status) = self.delegate_permission(&instance, Some(&[])) {
            return self.fail_turn(thread, turn, status.label(), log);
        }
        let needs_parent = |task: TaskSummary| task.independent && !task.access.limited();
        if self
            .recorded()
            .task_for_child(thread)
            .is_ok_and(|assignment| assignment.is_some_and(|(_, task)| needs_parent(task)))
        {
            return self.fail_turn(thread, turn, INDEPENDENT, log);
        }
        if !matches!(
            self.recorded().goal_turn(thread, turn),
            Ok(crate::store::GoalTurn::Open | crate::store::GoalTurn::Unscoped)
        ) {
            return self.stop_turn_work(thread, Some(turn), false, false, log);
        }
        if let Err(reason) = self.check_goal_inputs(thread, turn) {
            return self.fail_turn(thread, turn, reason, log);
        }
        match self.record().start_again(thread, turn) {
            Ok(true) => {}
            Ok(false) => return self.end_turn_as_stopped(thread, turn, log),
            Err(err) => return self.fail_turn(thread, turn, &err, log),
        }
        let mut broadcasts = self.record().task_changed(thread, turn, log);
        broadcasts.extend(self.restart_session(thread, turn, &instance, log));
        broadcasts
    }

    fn restart_session(&mut self, thread: &str, turn: u64, instance: &str, log: &mut Log) -> Vec<Broadcast> {
        let Some(active) = self.turns.working_turn_mut(thread) else {
            return Vec::new();
        };
        active.dispatch = TurnDispatch::WaitingForInit;
        let folder = active.folder;
        if let Err(failure) = self.ensure_harness(HarnessKey::Thread(thread.to_owned()), instance, log) {
            return self.fail_turn(thread, turn, failure, log);
        }
        self.note_starting_session_folder(thread, folder);
        if self
            .thread_harness(thread)
            .is_some_and(|harness| harness.is_initialized() && !harness.has_background_archive())
        {
            return self.dispatch_turn(thread, log);
        }
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::{START_AGAIN_AFTER, TurnTracker, wait_before, wait_before_copy};
    use crate::store::NextStart;
    use std::time::{Duration, Instant};

    #[test]
    fn a_lost_copy_is_made_again_after_two_and_eight_seconds_and_then_every_minute() {
        let waits: Vec<_> = (1..=5)
            .map(|n| wait_before_copy(START_AGAIN_AFTER, n).as_secs())
            .collect();
        assert_eq!(waits, [2, 8, 60, 60, 60]);
    }

    #[test]
    fn only_three_copies_in_a_row_that_were_lost_for_a_reason_that_counts_end_a_start() {
        for order in 0..1_u32 << 8 {
            let mut turns = TurnTracker::default();
            let mut in_a_row = 0;
            for step in 0..8 {
                let counts = order & (1 << step) != 0;
                in_a_row = if counts { in_a_row + 1 } else { 0 };
                let goes_on = turns.copies_again("task", counts, Instant::now());
                assert_eq!(goes_on, in_a_row < 3, "{order:08b} {step}");
                if !goes_on {
                    break;
                }
            }
        }
    }

    #[test]
    fn each_wait_is_longer_and_all_of_them_are_short() {
        let waits: Vec<_> = (2..=NextStart::LIMIT)
            .map(|start| wait_before(START_AGAIN_AFTER, start))
            .collect();
        assert!(waits.is_sorted_by(|a, b| a < b), "{waits:?}");
        assert_eq!(waits.iter().sum::<Duration>(), Duration::from_secs(10));
        for start in [0, 1, 2, 40, u32::MAX] {
            assert_eq!(wait_before(Duration::ZERO, start), Duration::ZERO);
            assert!(wait_before(Duration::MAX, start) >= START_AGAIN_AFTER);
        }
    }
}
