//! In-memory write-behind journal for terminal turn, subagent, and request
//! state transitions when SQLite rejects a write, retried on every wake and
//! overlaid onto `list`/`resume` reads so peers never observe stale `working`
//! or `waiting` state.

use super::reminder::{Effect, Event, Facts, Reminder, State};
use super::wire::unix_now;
use crate::store::{
    GroupStop, InputOwner, Store, SubagentRecord, TaskReturn, TaskStop, ThreadRecord, ThreadSummary, answer_questions,
};
use crowbar_protocol::lever::{CHOOSE_ACCESS, RequestState, SubagentState, TaskChild, ThreadState, TurnState};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::time::{Duration, Instant};

/// How long Lever waits before it tries again to save how a turn ended.
pub(super) const UNSAVED_RETRY: Duration = Duration::from_millis(250);

/// How a turn ended, kept until the database has it.
struct Ending {
    retried: bool,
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
    question_answers: BTreeMap<String, String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum HelperStop {
    Thread(Instant),
    Individual,
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct StoppedLaunch {
    pub(super) thread: String,
    pub(super) pending: u64,
    pub(super) owner: Option<u64>,
    pub(super) helpers: BTreeSet<String>,
    pub(super) launchers: HashMap<String, String>,
    pub(super) scope: HelperStop,
}

#[derive(Clone, PartialEq, Eq)]
pub(super) enum PendingStop {
    AllQueues,
    Queue(String),
    GroupQueue {
        thread: String,
        groups: Vec<String>,
    },
    Turn {
        thread: String,
        turn: u64,
        sender: Option<String>,
    },
    Subagent {
        thread: Option<String>,
        id: String,
    },
    SubagentLaunch(StoppedLaunch),
    FindDesktopAsks(Option<String>),
    DesktopAsks {
        thread: String,
        ids: Vec<String>,
    },
    Delegate(TaskStop),
    Group(GroupStop),
    Waits(Option<String>),
    NewWaits(Option<String>),
    Tasks {
        thread: Option<String>,
        turn: Option<u64>,
        returns_from: Option<u64>,
        children: Vec<String>,
        input_turns: Vec<TaskChild>,
    },
}

impl PendingStop {
    fn is_subagent(&self, subagent: &str) -> bool {
        matches!(self, Self::Subagent { id, .. } if id == subagent)
    }

    fn is_turn(&self, id: &str, number: u64) -> bool {
        matches!(self, Self::Turn {thread, turn, ..} if thread == id && *turn == number)
    }

    fn stops_groups(&self) -> bool {
        matches!(self, Self::Tasks { .. }) || matches!(self, Self::Group(stop) if stop.by_person)
    }

    fn supersedes_steer(&self, thread: &str, turn: u64) -> bool {
        let selected = |input: &TaskChild| input.thread == thread && input.turn == turn;
        match self {
            Self::Group(stop) => {
                stop.by_person && (stop.whole_threads().any(|id| id == thread) || stop.input_turns.iter().any(selected))
            }
            Self::Tasks { input_turns, .. } => input_turns.iter().any(selected),
            Self::NewWaits(scope) => scope.as_deref().is_none_or(|id| id == thread),
            _ => false,
        }
    }

    fn covers(&self, id: &str) -> bool {
        match self {
            Self::AllQueues => true,
            Self::Queue(thread) | Self::GroupQueue { thread, .. } | Self::DesktopAsks { thread, .. } => thread == id,
            Self::Turn { thread, sender, .. } => thread == id || sender.as_deref() == Some(id),
            Self::Subagent { thread, .. } => thread.as_deref() == Some(id),
            Self::SubagentLaunch(launch) => launch.thread == id && matches!(launch.scope, HelperStop::Thread(_)),
            Self::Delegate(stop) => stop.turns().any(|child| child.thread == id),
            Self::Group(stop) => stop.threads().any(|thread| thread == id),
            Self::FindDesktopAsks(thread) | Self::Waits(thread) | Self::NewWaits(thread) => {
                thread.as_deref().is_none_or(|t| t == id)
            }
            Self::Tasks {
                thread,
                children,
                input_turns,
                ..
            } => {
                thread.as_deref().is_none_or(|t| t == id)
                    || children.iter().any(|c| c == id)
                    || input_turns.iter().any(|input| input.thread == id)
            }
        }
    }
}

#[derive(Clone)]
pub(super) struct PendingChoices {
    endings: Vec<(String, u64, TurnState)>,
    stops: Vec<PendingStop>,
}

impl PendingChoices {
    pub(super) fn is_empty(&self) -> bool {
        self.endings.is_empty() && self.stops.is_empty()
    }

    pub(super) fn covers(&self, current: &Self) -> bool {
        current.endings.iter().all(|ending| self.endings.contains(ending))
            && current.stops.iter().all(|stop| self.stops.contains(stop))
    }
}

#[derive(Default)]
pub(super) struct WriteBehindJournal {
    receipts: Vec<Reminder>,
    withdrawing_access: BTreeMap<String, (u64, u64)>,
    /// Ends the database did not take, tried again on each wake.
    unsaved_endings: Vec<Ending>,
    incomplete_turns: BTreeSet<(String, u64)>,
    /// Ends of subagents the database did not take, tried again on each wake.
    unsaved_subagent_endings: Vec<SubagentEnding>,
    /// Ends of requests the database did not take, tried again on each wake.
    unsaved_request_ends: Vec<RequestEnd>,
    unsaved_ask_ends: BTreeSet<String>,
    task_endings: BTreeSet<(String, u64)>,
    retry_tasks: bool,
    retry_steers: bool,
    returns: Vec<(TaskReturn, Option<Instant>)>,
    announced_returns: HashSet<(String, String)>,
    changed_groups: HashSet<(String, String)>,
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

    pub(super) fn retry_steers(&mut self, retry: bool) {
        self.retry_steers = retry;
    }

    pub(super) fn retry_wait(&self) -> Option<Duration> {
        (!self.receipts.is_empty()
            || !self.withdrawing_access.is_empty()
            || !self.unsaved_endings.is_empty()
            || !self.unsaved_subagent_endings.is_empty()
            || !self.unsaved_request_ends.is_empty()
            || !self.unsaved_ask_ends.is_empty()
            || !self.incomplete_turns.is_empty()
            || !self.stops.is_empty()
            || !self.withdrawals.is_empty()
            || !self.recorded_recoveries.is_empty()
            || self.retry_return_updates
            || self.retry_steers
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

    pub(super) fn keep_return(&mut self, target: TaskReturn, retry: bool) {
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

    pub(super) fn move_returns(&mut self, thread: &str, from: &str, to: &str) {
        for (target, _) in &mut self.returns {
            if target.parent == thread && target.instance == from {
                to.clone_into(&mut target.instance);
            }
        }
    }

    pub(super) fn take_returns(&mut self) -> Vec<TaskReturn> {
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

    pub(super) fn stopping_groups(&self) -> impl Iterator<Item = &str> {
        self.stops
            .iter()
            .flat_map(|stop| match stop {
                PendingStop::Group(stop) => std::slice::from_ref(&stop.group),
                PendingStop::GroupQueue { groups, .. } => groups.as_slice(),
                _ => &[],
            })
            .map(String::as_str)
    }

    pub(super) fn group_stop_pending(&self, group: &str) -> bool {
        self.stopping_groups().any(|id| id == group)
    }

    pub(super) fn input_stop_pending(&self, store: &Store, owner: &InputOwner) -> bool {
        self.stops.iter().any(|stop| match stop {
            PendingStop::Group(stop) => {
                stop.group == owner.group || stop.by_person && stop.whole_threads().any(|id| id == &owner.parent.thread)
            }
            PendingStop::Delegate(stop) => owner.stops_with_task && stop.child == owner.child,
            PendingStop::Tasks {
                thread,
                turn,
                children,
                input_turns,
                ..
            } => {
                if thread.as_ref().is_none_or(|id| {
                    id == &owner.parent.thread
                        && turn.is_none_or(|n| owner.stops_with_parent_turn && n == owner.parent.turn)
                }) || children.contains(&owner.parent.thread)
                {
                    return true;
                }
                owner.stops_with_task
                    && (thread.as_ref() == Some(&owner.child.thread)
                        && (owner.open && turn.is_none_or(|n| owner.child.turn <= n)
                            || owner.interrupted_on_hold && turn.is_none_or(|n| owner.child.turn == n))
                        || input_turns.iter().any(|input| {
                            input.thread == owner.child.thread
                                && store
                                    .input_assignment(&input.thread, input.turn)
                                    .map_or(true, |assigned| assigned == Some(owner.child.turn))
                        }))
            }
            _ => false,
        })
    }

    pub(super) fn retry_withdrawal(&mut self, thread: String, ids: HashSet<String>) {
        self.withdrawals.entry(thread).or_default().extend(ids);
    }

    pub(super) fn take_withdrawals(&mut self) -> HashMap<String, HashSet<String>> {
        std::mem::take(&mut self.withdrawals)
    }

    pub(super) fn clear_subagent_stop(&mut self, id: &str) {
        self.stops.retain(|stop| !stop.is_subagent(id));
    }

    pub(super) fn subagent_ending(&self, id: &str) -> Option<&SubagentState> {
        self.unsaved_subagent_endings
            .iter()
            .rfind(|ending| ending.subagent_id == id)
            .map(|ending| &ending.state)
    }

    pub(super) fn pending_turn_stops(&self, id: &str) -> Vec<u64> {
        self.stops
            .iter()
            .filter_map(|stop| match stop {
                PendingStop::Turn { thread, turn, .. } if thread == id => Some(*turn),
                _ => None,
            })
            .collect()
    }

    pub(super) fn turn_stop_saved(&mut self, thread: &str, turn: u64) {
        self.stops.retain(|stop| !stop.is_turn(thread, turn));
    }

    pub(super) fn withdrawn_turn(&mut self, parent: &str, turn: u64, side: &str) {
        if let Some(PendingStop::Turn { sender, .. }) = self.stops.iter_mut().find(|stop| stop.is_turn(parent, turn)) {
            *sender = Some(side.into());
        }
    }

    pub(super) fn stopped_launch(&self, thread: &str, id: &str) -> Option<(u64, HelperStop)> {
        self.stops.iter().find_map(|stop| match stop {
            PendingStop::SubagentLaunch(launch) if launch.thread == thread && launch.helpers.contains(id) => {
                Some((launch.owner?, launch.scope))
            }
            _ => None,
        })
    }

    pub(super) fn stop_launches(&mut self, thread: &str, turn: Option<u64>, now: Instant) -> Vec<String> {
        let mut stopping = Vec::new();
        for stop in &mut self.stops {
            if let PendingStop::SubagentLaunch(launch) = stop
                && launch.thread == thread
                && (turn.is_none() || turn == launch.owner)
            {
                if matches!(launch.scope, HelperStop::Individual) {
                    launch.scope = HelperStop::Thread(now);
                }
                stopping.extend(launch.helpers.iter().cloned());
            }
        }
        stopping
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

    fn stopping_input_groups(&self, store: &Store, groups: Vec<String>) -> Result<bool, String> {
        for group in groups {
            for stop in &self.stops {
                let covered = match stop {
                    PendingStop::Group(stop) if stop.by_person => {
                        store.group_stop_includes_group(&stop.group, &group)?
                    }
                    PendingStop::Tasks { thread, turn, .. } => match thread {
                        Some(parent) => store.thread_stop_includes_group(parent, *turn, &group)?,
                        None => true,
                    },
                    _ => false,
                };
                if covered {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    pub(super) fn can_release_steer(&self, store: &Store, thread: &str) -> Result<bool, String> {
        if self.stop_pending(Some(thread)) {
            return Ok(false);
        }
        Ok(!self.stops.iter().any(PendingStop::stops_groups)
            || !self.stopping_input_groups(store, store.deferred_hold_groups(thread)?)?)
    }

    pub(super) fn steer_stop_pending(&self, store: &Store, thread: &str, turn: u64) -> bool {
        let direct = self.stops.iter().any(|stop| stop.supersedes_steer(thread, turn));
        if !direct && !self.stops.iter().any(PendingStop::stops_groups) {
            return false;
        }
        store.has_deferred_steer(thread, Some(turn)).unwrap_or(true)
            && (direct
                || store
                    .releasable_input_groups(thread)
                    .and_then(|groups| self.stopping_input_groups(store, groups))
                    .unwrap_or(true))
    }

    pub(super) fn finding_desktop_asks(&self, thread: &str) -> bool {
        self.stops
            .iter()
            .any(|stop| matches!(stop, PendingStop::FindDesktopAsks(_)) && stop.covers(thread))
    }

    pub(super) fn desktop_ask_ended(&self, id: &str) -> bool {
        self.unsaved_ask_ends.contains(id)
            || self.stops.iter().any(|stop| {
                matches!(stop, PendingStop::DesktopAsks { ids, .. }
                    if ids.iter().any(|withdrawn| withdrawn == id))
            })
    }

    pub(super) fn work_stop_pending(&self, thread: &str) -> bool {
        self.stops
            .iter()
            .any(|s| !matches!(s, PendingStop::NewWaits(_)) && s.covers(thread))
    }

    pub(super) fn task_pending(&self, thread: &str) -> bool {
        self.task_endings.iter().any(|(t, _)| t == thread) || self.stop_pending(Some(thread))
    }

    pub(super) fn saving_assignment(&self, thread: &str, turn: u64) -> bool {
        self.turn_ending(thread, turn).is_some()
            || self
                .task_endings
                .iter()
                .any(|(id, number)| id == thread && *number == turn)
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

    pub(super) fn pending_choices(&self) -> PendingChoices {
        let endings = self
            .unsaved_endings
            .iter()
            .map(|ending| (ending.thread_id.clone(), ending.turn, ending.state.clone()))
            .collect();
        let stops = self
            .stops
            .iter()
            .filter(|stop| match stop {
                PendingStop::Subagent { thread, .. } => thread.is_some(),
                PendingStop::SubagentLaunch(launch) => matches!(launch.scope, HelperStop::Thread(_)),
                _ => true,
            })
            .cloned()
            .collect();
        PendingChoices { endings, stops }
    }

    pub(super) fn turn_ending(&self, thread_id: &str, turn: u64) -> Option<&TurnState> {
        self.unsaved_endings
            .iter()
            .rfind(|ending| ending.thread_id == thread_id && ending.turn == turn)
            .map(|ending| &ending.state)
    }

    pub(super) fn has_unsaved_for_thread(&self, thread_id: &str) -> bool {
        self.withdrawing_access.contains_key(thread_id)
            || self.unsaved_endings.iter().any(|e| e.thread_id == thread_id)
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
            retried: false,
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
        question_answers: &BTreeMap<String, String>,
    ) {
        self.unsaved_request_ends.push(RequestEnd {
            request_id: request_id.to_string(),
            thread_id: thread_id.to_string(),
            state,
            answer: answer.map(str::to_string),
            question_answers: question_answers.clone(),
        });
    }

    pub(super) fn end_desktop_ask(&mut self, store: &Store, id: &str) -> Result<bool, String> {
        let result = store.forget_root_ask(id);
        if result.is_err() {
            self.unsaved_ask_ends.insert(id.to_owned());
        } else {
            self.unsaved_ask_ends.remove(id);
        }
        result
    }

    pub(super) fn save_reminder_receipt(&mut self, store: &Store, mut reminder: Reminder) -> Result<(), String> {
        let State::Recording(check) = reminder.state else {
            return Ok(());
        };
        let Some((turn, _)) = check.run else { return Ok(()) };
        let saved = store.reminder_receipt(&reminder.owner.child.thread, turn, &reminder.owner, &reminder.wait);
        if reminder.advance(Event::Receipt(check, saved.is_ok()), Facts::Current) == Effect::RetryReceipt {
            self.receipts.push(reminder);
        }
        saved
    }

    pub(super) fn withdrawing_access(&self, thread: &str) -> bool {
        self.withdrawing_access.contains_key(thread)
    }

    pub(super) fn withdraw_reminder_access(
        &mut self,
        store: &Store,
        thread: &str,
        turn: u64,
        active: u64,
    ) -> Result<(), String> {
        let saved = store.withdraw_reminder_access(thread, turn, active);
        if saved.is_err() {
            self.withdrawing_access.insert(thread.to_owned(), (turn, active));
        }
        saved
    }

    pub(super) fn flush(&mut self, store: &Store) {
        self.withdrawing_access
            .retain(|thread, (turn, active)| store.withdraw_reminder_access(thread, *turn, *active).is_err());
        for reminder in std::mem::take(&mut self.receipts) {
            let _ = self.save_reminder_receipt(store, reminder);
        }
        let now = unix_now();
        self.unsaved_ask_ends.retain(|id| store.forget_root_ask(id).is_err());
        self.unsaved_request_ends.retain(|end| {
            store
                .end_request(
                    &end.request_id,
                    &end.state,
                    end.answer.as_deref(),
                    &end.question_answers,
                    now,
                )
                .is_err()
        });
        self.unsaved_subagent_endings.retain(|ending| {
            if store
                .finish_subagent(
                    &ending.thread_id,
                    &ending.subagent_id,
                    &ending.state,
                    ending.error.as_deref(),
                    now,
                )
                .is_err()
            {
                return true;
            }
            self.stops.retain(|stop| !stop.is_subagent(&ending.subagent_id));
            false
        });
        self.save_incomplete(store);
        if self.unsaved_endings.is_empty() {
            return;
        }
        let mut endings = std::mem::take(&mut self.unsaved_endings);
        endings.retain_mut(|ending| {
            if self.steer_stop_pending(store, &ending.thread_id, ending.turn)
                || ending.retried && store.retrying_text(&ending.thread_id)
            {
                return true;
            }
            ending.retried = true;
            if store
                .finish_turn(
                    &ending.thread_id,
                    ending.turn,
                    &ending.state,
                    ending.error.as_deref(),
                    now,
                )
                .is_err()
            {
                return true;
            }
            self.stops.retain(|stop| !stop.is_turn(&ending.thread_id, ending.turn));
            false
        });
        self.unsaved_endings = endings;
    }

    /// Overlays unsaved turn/subagent endings onto a `ThreadSummary` for `list`.
    pub(super) fn overlay_thread_summary(
        &self,
        thread: &mut ThreadSummary,
        has_working_turn: bool,
        works_beside_a_turn: bool,
        waits: bool,
    ) {
        if let Some(state) = thread.current_turn.and_then(|turn| self.turn_ending(&thread.id, turn)) {
            thread.state = ThreadState::from(state);
            thread.working = false;
        }
        if has_working_turn || works_beside_a_turn {
            thread.working = true;
            thread.state = ThreadState::Working;
        } else if thread.working && self.unsaved_subagent_endings.iter().any(|e| e.thread_id == thread.id) {
            thread.working = false;
            if thread.state == ThreadState::Working {
                thread.state = ThreadState::Done;
            }
        }
        if self.withdrawing_access(&thread.id) {
            CHOOSE_ACCESS.clone_into(&mut thread.mode);
        }
        thread.waiting = waits;
    }

    /// Overlays unsaved endings onto a full `ThreadRecord` for `resume`.
    pub(super) fn overlay_thread_record(&self, thread_id: &str, record: &mut ThreadRecord) {
        if let Some(&(prompt, active)) = self.withdrawing_access.get(thread_id) {
            CHOOSE_ACCESS.clone_into(&mut record.mode);
            record.access_source = None;
            for turn in &mut record.turns {
                if turn.turn == prompt || turn.turn == active {
                    turn.mode = Some(CHOOSE_ACCESS.to_owned());
                }
            }
        }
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
                    answer_questions(&mut request.questions, &end.question_answers);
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
    use super::{PendingStop, UNSAVED_RETRY, WriteBehindJournal};
    use crate::store::{NewRequest, NewThread, Store};
    use crowbar_protocol::lever::{RequestQuestion, RequestState};
    use std::collections::BTreeMap;

    #[test]
    fn a_request_end_the_store_did_not_take_keeps_each_question_with_its_answer() {
        let dir = std::env::temp_dir().join(format!(
            "crowbar-lever-journal-question-answers-{}-{}",
            std::process::id(),
            crate::sys::random_hex(4)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let store = Store::open(&dir.join("lever.sqlite"), 1).unwrap();
        let turn = store
            .begin_turn(
                "thread",
                Some(NewThread {
                    project: None,
                    title: "Questions",
                    cwd: "/tmp",
                    harness_instance: "work",
                    harness_name: "Work",
                    mode: crate::harness::STARTING_MODE,
                }),
                "hi",
                None,
                1,
            )
            .unwrap();
        let questions: Vec<_> = ["Pick a fruit", "Say why"]
            .into_iter()
            .enumerate()
            .map(|(index, prompt)| RequestQuestion {
                id: format!("q{}", index + 1),
                header: None,
                prompt: prompt.into(),
                multi_select: false,
                options: Vec::new(),
                answer: None,
            })
            .collect();
        let request = store
            .insert_request(
                &NewRequest {
                    thread_id: "thread",
                    turn_number: turn,
                    act: None,
                    subagent: None,
                    kind: "question",
                    title: "Question",
                    detail: None,
                    path: None,
                    answers: &[("no".to_string(), "Skip".to_string())],
                    questions: &questions,
                },
                2,
            )
            .unwrap();
        let why = "Because it keeps. ".repeat(40);
        let answers = BTreeMap::from([("q1".to_string(), "Pear".to_string()), ("q2".to_string(), why.clone())]);
        let mut journal = WriteBehindJournal::default();
        journal.push_request_end(
            &request.id,
            "thread",
            RequestState::Answered,
            Some("Pick a fruit: Pear; Say why: Because…"),
            &answers,
        );
        assert_eq!(journal.retry_wait(), Some(UNSAVED_RETRY));

        let mut shown = store.get_thread("thread").unwrap().unwrap();
        assert_eq!(shown.turns[0].requests[0].state, RequestState::Waiting);
        journal.overlay_thread_record("thread", &mut shown);
        let overlaid = &shown.turns[0].requests[0];
        assert_eq!(overlaid.state, RequestState::Answered);
        assert_eq!(overlaid.questions[0].answer.as_deref(), Some("Pear"));
        assert_eq!(overlaid.questions[1].answer.as_deref(), Some(why.as_str()));

        journal.flush(&store);
        assert_eq!(journal.retry_wait(), None);
        let kept = store.get_thread("thread").unwrap().unwrap();
        assert_eq!(kept.turns[0].requests[0], *overlaid);
        store.close().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_unsaved_stop_of_a_turn_reading_a_report_does_not_stop_the_reporting_childs_input() {
        use super::{InputOwner, PendingStop, TaskChild, TaskStop};
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("lever.sqlite"), 1).unwrap();
        let assignment = |thread: &str| TaskChild {
            thread: thread.into(),
            turn: 1,
        };
        let mut owner = InputOwner {
            task: "assignment".into(),
            group: "group".into(),
            parent: assignment("parent"),
            child: assignment("middle"),
            open: true,
            interrupted_on_hold: false,
            superseded: false,
            stopped: false,
            stops_with_task: true,
            stops_with_parent_turn: true,
        };
        let stop = |thread: &str, turn| PendingStop::Tasks {
            thread: Some(thread.into()),
            turn: Some(turn),
            returns_from: None,
            children: Vec::new(),
            input_turns: Vec::new(),
        };
        let cancel = PendingStop::Delegate(TaskStop {
            child: owner.child.clone(),
            below: Vec::new(),
            input_turns: Vec::new(),
        });
        for (request, reaches_delivered) in [(stop("middle", 2), false), (cancel, false), (stop("parent", 1), true)] {
            let mut journal = WriteBehindJournal::default();
            journal.retry_stop(request);
            owner.stops_with_task = true;
            assert!(journal.input_stop_pending(&store, &owner));
            owner.stops_with_task = false;
            assert_eq!(journal.input_stop_pending(&store, &owner), reaches_delivered);
        }
    }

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
    fn pending_group_cleanup_holds_the_group_and_child_queue() {
        let mut journal = WriteBehindJournal::default();
        journal.retry_stop(PendingStop::GroupQueue {
            thread: "child".into(),
            groups: vec!["group".into(), "inner".into()],
        });
        assert!(journal.group_stop_pending("group"));
        assert!(journal.group_stop_pending("inner"));
        assert!(!journal.group_stop_pending("other"));
        assert!(journal.work_stop_pending("child"));
        assert!(!journal.work_stop_pending("parent"));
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
