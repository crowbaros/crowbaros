//! Starting an assignment again after a start that failed before its prompt
//! left Lever. The turn stays open while it waits, so Stop, its queue and a
//! restart of Lever treat it as any turn whose prompt was not sent.

use super::{HarnessKey, Service, SessionStart, TurnDispatch, TurnTracker};
use crate::harness::Failure;
use crate::harness::task_failure::{INDEPENDENT, UNAVAILABLE};
use crate::log::Log;
use crate::service::wire::{Broadcast, store_failed};
use crate::store::NextStart;
use crowbar_protocol::lever::{FailureCause, StartFailure, TaskSummary};
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

const START_AGAIN_AFTER: Duration = Duration::from_secs(2);
const LONGER_EACH_TIME: u32 = 4;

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

#[derive(Default)]
pub(super) struct TaskStarts {
    put_off: HashMap<String, PutOff>,
    look_again: Option<Instant>,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(in crate::service) enum Missing {
    Folder,
    Models,
    Efforts,
}

pub(in crate::service) enum NextRead {
    Now,
    AfterARest,
    Never,
}

#[derive(Default)]
struct PutOff {
    tries: HashMap<Missing, u32>,
    rested_for: Option<Missing>,
    until: Option<Instant>,
}

impl TurnTracker {
    pub(in crate::service) fn look_at_waiting_tasks_again(&mut self, at: Option<Instant>) {
        self.task_starts.look_again = at;
    }

    pub(in crate::service) fn keep_task_starts(&mut self, due: &HashSet<&str>) {
        self.task_starts.put_off.retain(|task, _| due.contains(task.as_str()));
    }

    pub(in crate::service) fn put_off_task_start(&mut self, task: &str, until: Instant) {
        self.task_starts.put_off.entry(task.to_owned()).or_default().until = Some(until);
    }

    pub(in crate::service) fn task_start_unanswered(&mut self, task: &str, now: Instant) -> bool {
        let start = self.task_starts.put_off.entry(task.to_owned()).or_default();
        *start.tries.entry(Missing::Folder).or_default() += 1;
        self.rests_before_next_try(task, Missing::Folder, now)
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
            .filter_map(|(_, active)| match active.dispatch {
                TurnDispatch::WaitingToStartAgain { due } => Some(due.saturating_duration_since(now)),
                _ => None,
            })
            .min()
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
    fn forget_changes(&mut self, thread: &str, turn: u64, log: &mut Log) {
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

    pub(in crate::service) fn start_again(&mut self, now: Instant, log: &mut Log) -> Vec<Broadcast> {
        let mut broadcasts = Vec::new();
        for (thread, turn) in self.turns.starts_due(now) {
            broadcasts.extend(self.start_turn_again(&thread, turn, log));
        }
        broadcasts
    }

    fn start_turn_again(&mut self, thread: &str, turn: u64, log: &mut Log) -> Vec<Broadcast> {
        let instance = self
            .recorded()
            .meta(thread)
            .ok()
            .flatten()
            .and_then(|meta| self.resolve_thread_instance(&meta))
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
        match self.record().start_again(thread, turn) {
            Ok(true) => {}
            Ok(false) => return self.end_turn_as_stopped(thread, turn, log),
            Err(err) => return self.fail_turn(thread, turn, &err, log),
        }
        let mut broadcasts = self.record().task_changed(thread, turn, log);
        let Some(active) = self.turns.working_turn_mut(thread) else {
            return broadcasts;
        };
        active.dispatch = TurnDispatch::WaitingForInit;
        let folder = active.folder;
        if let Err(failure) = self.ensure_harness(HarnessKey::Thread(thread.to_owned()), &instance, log) {
            broadcasts.extend(self.fail_turn(thread, turn, failure, log));
            return broadcasts;
        }
        self.note_starting_session_folder(thread, folder);
        if self
            .thread_harness(thread)
            .is_some_and(|harness| harness.is_initialized() && !harness.has_background_archive())
        {
            broadcasts.extend(self.dispatch_turn(thread, log));
        }
        broadcasts
    }
}

#[cfg(test)]
mod tests {
    use super::{START_AGAIN_AFTER, wait_before};
    use crate::store::NextStart;
    use std::time::Duration;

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
