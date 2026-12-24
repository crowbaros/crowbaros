//! In-memory write-behind journal for terminal turn, subagent, and request
//! state transitions when SQLite rejects a write, retried on every wake and
//! overlaid onto `list`/`resume` reads so peers never observe stale `working`
//! or `waiting` state.

use super::wire::unix_now;
use crate::store::{GroupStop, ReviewReturn, Store, SubagentRecord, ThreadRecord, ThreadSummary};
use crowbar_protocol::lever::{RequestState, SubagentState, TaskChild, ThreadState, TurnState};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::time::{Duration, Instant};

/// How long Lever waits before it tries again to save how a turn ended.
pub(super) const UNSAVED_RETRY: Duration = Duration::from_millis(250);

/// How a turn ended, kept until the database has it.
struct Ending {
    thread_id: String,
    turn: u64,
    state: TurnState,
    error: Option<String>,
}

/// How a subagent ended, kept until the database has it.
struct SubagentEnding {
    thread_id: String,
    subagent_id: String,
    state: SubagentState,
    error: Option<String>,
}

/// How a request ended, kept until the database has it.
struct RequestEnd {
    request_id: String,
    thread_id: String,
    state: RequestState,
    answer: Option<String>,
}

#[derive(PartialEq, Eq)]
pub(super) enum PendingStop {
    AllQueues,
    Queue(String),
    Review(TaskChild),
    Group(GroupStop),
    Waits(Option<String>),
    NewWaits(Option<String>),
    Tasks {
        thread: Option<String>,
        turn: Option<u64>,
        returns_from: Option<u64>,
        children: Vec<String>,
    },
}

impl PendingStop {
    fn covers(&self, id: &str) -> bool {
        match self {
            Self::AllQueues => true,
            Self::Queue(thread) => thread == id,
            Self::Review(child) => child.thread == id,
            Self::Group(stop) => stop.children.iter().any(|child| child.thread == id),
            Self::Waits(thread) | Self::NewWaits(thread) => thread.as_deref().is_none_or(|t| t == id),
            Self::Tasks { thread, children, .. } => {
                thread.as_deref().is_none_or(|t| t == id) || children.iter().any(|c| c == id)
            }
        }
    }
}

#[derive(Default)]
pub(super) struct WriteBehindJournal {
    /// Ends the database did not take, tried again on each wake.
    unsaved_endings: Vec<Ending>,
    incomplete_turns: BTreeSet<(String, u64)>,
    /// Ends of subagents the database did not take, tried again on each wake.
    unsaved_subagent_endings: Vec<SubagentEnding>,
    /// Ends of requests the database did not take, tried again on each wake.
    unsaved_request_ends: Vec<RequestEnd>,
    task_endings: BTreeSet<(String, u64)>,
    retry_tasks: bool,
    returns: Vec<(ReviewReturn, Option<Instant>)>,
    announced_returns: HashSet<(String, String)>,
    changed_groups: HashSet<(String, String)>,
    parents_to_tell: BTreeSet<String>,
    retry_return_updates: bool,
    stops: Vec<PendingStop>,
    withdrawals: HashMap<String, HashSet<String>>,
    recorded_recoveries: BTreeSet<String>,
}

impl WriteBehindJournal {
    pub(super) fn keep_recorded_recovery(&mut self, thread_id: &str) {
        self.recorded_recoveries.insert(thread_id.to_string());
    }

    pub(super) fn take_recorded_recoveries(&mut self) -> BTreeSet<String> {
        std::mem::take(&mut self.recorded_recoveries)
    }

    pub(super) fn retry_wait(&self) -> Option<Duration> {
        (!self.unsaved_endings.is_empty()
            || !self.unsaved_subagent_endings.is_empty()
            || !self.unsaved_request_ends.is_empty()
            || !self.incomplete_turns.is_empty()
            || !self.stops.is_empty()
            || !self.withdrawals.is_empty()
            || !self.recorded_recoveries.is_empty()
            || self.retry_return_updates
            || self.retry_tasks)
            .then_some(UNSAVED_RETRY)
            .into_iter()
            .chain(
                self.returns
                    .iter()
                    .filter_map(|(_, at)| at.map(|t| t.saturating_duration_since(Instant::now()))),
            )
            .min()
    }

    pub(super) fn keep_return(&mut self, target: ReviewReturn, retry: bool) {
        if self.group_stop_pending(&target.group) {
            return;
        }
        let at = retry.then(|| Instant::now() + UNSAVED_RETRY);
        if let Some(waiting) = self.returns.iter_mut().find(|(kept, _)| kept.group == target.group) {
            self.changed_groups
                .insert((target.parent.clone(), target.group.clone()));
            *waiting = (target, waiting.1.max(at));
        } else {
            self.returns.push((target, at));
        }
    }

    pub(super) fn group_changed(&mut self, parent: &str, group: &str) {
        self.changed_groups.insert((parent.to_owned(), group.to_owned()));
    }

    pub(super) fn tell_parent(&mut self, parent: &str) {
        self.parents_to_tell.insert(parent.to_owned());
    }

    pub(super) fn parents_to_tell(&self) -> Vec<String> {
        self.parents_to_tell.iter().cloned().collect()
    }

    pub(super) fn parent_told(&mut self, parent: &str) {
        self.parents_to_tell.remove(parent);
    }

    pub(super) fn move_returns(&mut self, thread: &str, from: &str, to: &str) {
        for (target, _) in &mut self.returns {
            if target.parent == thread && target.instance.as_deref() == Some(from) {
                target.instance = Some(to.to_owned());
            }
        }
    }

    pub(super) fn take_returns(&mut self) -> Vec<ReviewReturn> {
        let now = Instant::now();
        self.returns
            .extract_if(.., |(_, at)| at.is_none_or(|t| t <= now))
            .map(|(target, _)| target)
            .collect()
    }

    pub(super) fn forget_returns(&mut self, thread: Option<&str>, turn: Option<u64>) {
        self.returns.retain(|(target, _)| {
            thread.is_some_and(|id| target.parent != id) || turn.is_some_and(|n| target.turn != n)
        });
    }

    pub(super) fn forget_group_return(&mut self, group: &str) {
        self.returns.retain(|(target, _)| target.group != group);
        self.announced_returns.retain(|(_, id)| id != group);
        self.changed_groups.retain(|(_, id)| id != group);
    }

    pub(super) fn suppressed_promoted_returns(&mut self, groups: Vec<(String, String)>) {
        self.announced_returns.extend(groups);
    }

    pub(super) fn announce_returns(&mut self, mut announce: impl FnMut(&str, &str) -> bool) {
        let waiting = self
            .returns
            .iter()
            .map(|(target, _)| (target.parent.clone(), target.group.clone()))
            .collect();
        let mut changes: HashSet<_> = std::mem::take(&mut self.changed_groups);
        changes.extend(self.announced_returns.symmetric_difference(&waiting).cloned());
        self.retry_return_updates = false;
        for key in changes {
            if !announce(&key.0, &key.1) {
                self.retry_return_updates = true;
                self.changed_groups.insert(key);
            } else if waiting.contains(&key) {
                self.announced_returns.insert(key);
            } else {
                self.announced_returns.remove(&key);
            }
        }
    }

    pub(super) fn group_stop_pending(&self, group: &str) -> bool {
        self.stops
            .iter()
            .any(|s| matches!(s, PendingStop::Group(stop) if stop.group == group))
    }

    pub(super) fn retry_withdrawal(&mut self, thread: String, ids: HashSet<String>) {
        self.withdrawals.entry(thread).or_default().extend(ids);
    }

    pub(super) fn take_withdrawals(&mut self) -> HashMap<String, HashSet<String>> {
        std::mem::take(&mut self.withdrawals)
    }

    pub(super) fn retry_stop(&mut self, stop: PendingStop) {
        if !self.stops.contains(&stop) {
            self.stops.push(stop);
        }
    }

    pub(super) fn take_stops(&mut self) -> Vec<PendingStop> {
        std::mem::take(&mut self.stops)
    }

    pub(super) fn stop_pending(&self, thread: Option<&str>) -> bool {
        self.stops.iter().any(|s| thread.is_none_or(|t| s.covers(t)))
    }

    pub(super) fn work_stop_pending(&self, thread: &str) -> bool {
        self.stops
            .iter()
            .any(|s| !matches!(s, PendingStop::NewWaits(_)) && s.covers(thread))
    }

    pub(super) fn task_pending(&self, thread: &str) -> bool {
        self.task_endings.iter().any(|(t, _)| t == thread) || self.stop_pending(Some(thread))
    }

    pub(super) fn keep_task_ending(&mut self, thread: String, turn: u64, retry: bool) {
        self.task_endings.insert((thread, turn));
        self.retry_tasks |= retry;
    }

    pub(super) fn take_task_endings(&mut self) -> BTreeSet<(String, u64)> {
        self.retry_tasks = false;
        std::mem::take(&mut self.task_endings)
    }

    pub(super) fn task_waits_for_writes(&self, thread: &str) -> bool {
        self.stop_pending(Some(thread))
            || self.has_unsaved_for_thread(thread)
            || self.unsaved_request_ends.iter().any(|e| e.thread_id == thread)
    }

    pub(super) fn has_unsaved_turn_ending(&self, thread_id: &str) -> bool {
        self.unsaved_endings.iter().any(|e| e.thread_id == thread_id)
    }

    pub(super) fn turn_ending(&self, thread_id: &str, turn: u64) -> Option<&TurnState> {
        self.unsaved_endings
            .iter()
            .rfind(|ending| ending.thread_id == thread_id && ending.turn == turn)
            .map(|ending| &ending.state)
    }

    pub(super) fn has_unsaved_for_thread(&self, thread_id: &str) -> bool {
        self.unsaved_endings.iter().any(|e| e.thread_id == thread_id)
            || self.unsaved_subagent_endings.iter().any(|e| e.thread_id == thread_id)
    }

    pub(super) fn mark_incomplete(&mut self, thread_id: &str, turn: u64) {
        self.incomplete_turns.insert((thread_id.to_string(), turn));
    }

    pub(super) fn save_incomplete(&mut self, store: &Store) {
        self.incomplete_turns
            .retain(|(thread, turn)| store.mark_turn_incomplete(thread, *turn).is_err());
    }

    pub(super) fn push_turn_ending(&mut self, thread_id: &str, turn: u64, state: TurnState, error: Option<&str>) {
        self.unsaved_endings.push(Ending {
            thread_id: thread_id.to_string(),
            turn,
            state,
            error: error.map(str::to_string),
        });
    }

    pub(super) fn push_subagent_ending(
        &mut self,
        thread_id: &str,
        subagent_id: &str,
        state: SubagentState,
        error: Option<String>,
    ) {
        self.unsaved_subagent_endings.push(SubagentEnding {
            thread_id: thread_id.to_string(),
            subagent_id: subagent_id.to_string(),
            state,
            error,
        });
    }

    pub(super) fn push_request_end(
        &mut self,
        request_id: &str,
        thread_id: &str,
        state: RequestState,
        answer: Option<&str>,
    ) {
        self.unsaved_request_ends.push(RequestEnd {
            request_id: request_id.to_string(),
            thread_id: thread_id.to_string(),
            state,
            answer: answer.map(str::to_string),
        });
    }

    pub(super) fn flush(&mut self, store: &Store) {
        let now = unix_now();
        self.unsaved_request_ends.retain(|end| {
            store
                .end_request(&end.request_id, &end.state, end.answer.as_deref(), now)
                .is_err()
        });
        self.unsaved_subagent_endings.retain(|ending| {
            store
                .finish_subagent(
                    &ending.thread_id,
                    &ending.subagent_id,
                    &ending.state,
                    ending.error.as_deref(),
                    now,
                )
                .is_err()
        });
        self.save_incomplete(store);
        if self.unsaved_endings.is_empty() {
            return;
        }
        self.unsaved_endings.retain(|ending| {
            store
                .finish_turn(
                    &ending.thread_id,
                    ending.turn,
                    &ending.state,
                    ending.error.as_deref(),
                    now,
                )
                .is_err()
        });
    }

    /// Overlays unsaved turn/subagent endings onto a `ThreadSummary` for `list`.
    pub(super) fn overlay_thread_summary(
        &self,
        thread: &mut ThreadSummary,
        has_working_turn: bool,
        has_working_subagent: bool,
        has_waiting_request: bool,
    ) {
        // Turns are 1-based, so `thread.turns` is the newest turn; overlay its unsaved ending.
        if let Some(state) = self.turn_ending(&thread.id, thread.turns) {
            thread.state = ThreadState::from(state);
            thread.working = false;
        }
        if has_working_subagent {
            thread.working = true;
            thread.state = ThreadState::Working;
        } else if thread.working && !has_working_turn {
            // No working turn or subagent remains; DB shows working only because subagent endings are unsaved.
            if self.unsaved_subagent_endings.iter().any(|e| e.thread_id == thread.id) {
                thread.working = false;
                if thread.state == ThreadState::Working {
                    thread.state = ThreadState::Done;
                }
            }
        }
        thread.waiting = has_waiting_request;
    }

    /// Overlays unsaved endings onto a full `ThreadRecord` for `resume`.
    pub(super) fn overlay_thread_record(&self, thread_id: &str, record: &mut ThreadRecord) {
        for ending in self.unsaved_endings.iter().filter(|e| e.thread_id == thread_id) {
            if let Some(turn) = record.turns.iter_mut().find(|turn| turn.turn == ending.turn) {
                turn.state = ending.state.clone();
                turn.error.clone_from(&ending.error);
            }
        }
        for turn in &mut record.turns {
            turn.incomplete |= self.incomplete_turns.contains(&(thread_id.to_string(), turn.turn));
        }
        for end in self.unsaved_request_ends.iter().filter(|e| e.thread_id == thread_id) {
            for turn in &mut record.turns {
                if let Some(request) = turn.requests.iter_mut().find(|r| r.id == end.request_id) {
                    request.state = end.state.clone();
                    request.answer.clone_from(&end.answer);
                }
            }
        }
        for end in self
            .unsaved_subagent_endings
            .iter()
            .filter(|e| e.thread_id == thread_id)
        {
            for turn in &mut record.turns {
                if let Some(sub) = turn.subagents.iter_mut().find(|s| s.id == end.subagent_id) {
                    sub.state = end.state.clone();
                    sub.error.clone_from(&end.error);
                }
            }
        }
    }

    /// Gives a subagent's record the end the database has yet to take, if it
    /// has one, so a late word of the subagent does not bring it back to
    /// work. Says whether it had one.
    pub(super) fn overlay_subagent(&self, record: &mut SubagentRecord) -> bool {
        let Some(end) = self
            .unsaved_subagent_endings
            .iter()
            .find(|e| e.subagent_id == record.id)
        else {
            return false;
        };
        record.state = end.state.clone();
        record.error = end.error.clone();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::{UNSAVED_RETRY, WriteBehindJournal};

    #[test]
    fn recorded_recovery_keeps_the_service_waking_until_retry() {
        let mut journal = WriteBehindJournal::default();
        journal.keep_recorded_recovery("thread");
        assert_eq!(journal.retry_wait(), Some(UNSAVED_RETRY));
        assert_eq!(
            journal.take_recorded_recoveries().into_iter().collect::<Vec<_>>(),
            ["thread"]
        );
    }

    #[test]
    fn task_endings_wake_only_when_retry_is_requested() {
        let mut journal = WriteBehindJournal::default();
        journal.keep_task_ending("thread".into(), 1, false);
        assert_eq!(journal.retry_wait(), None);
        assert_eq!(
            journal.take_task_endings().into_iter().collect::<Vec<_>>(),
            [("thread".into(), 1)]
        );
        journal.keep_task_ending("thread".into(), 1, true);
        assert_eq!(journal.retry_wait(), Some(UNSAVED_RETRY));
        journal.take_task_endings();
        assert_eq!(journal.retry_wait(), None);
    }

    #[test]
    fn task_endings_keep_every_turn_of_a_thread() {
        let mut journal = WriteBehindJournal::default();
        journal.keep_task_ending("thread".into(), 1, false);
        journal.keep_task_ending("thread".into(), 2, false);
        assert_eq!(
            journal.take_task_endings().into_iter().collect::<Vec<_>>(),
            [("thread".into(), 1), ("thread".into(), 2)]
        );
    }
}
