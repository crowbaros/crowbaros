//! Waits that outlast their turn, and schedules (#592).
//!
//! A thread sets one with the `set_wait` tool. When its event comes, the
//! thread's next turn starts and is told which event it was. A schedule is a
//! wait on the clock, once or again and again. Lever keeps each wait in the
//! thread's record, through a restart of Lever or the machine.
//!
//! - **Bounds.** A thread has at most [`MAX_WAITS_PER_THREAD`] waits, and the
//!   machine [`MAX_WAITS`]. A repeating event wait keeps the newest match
//!   during the minute between turns. A 13th turn in an hour holds the
//!   wait as `too-often`.
//! - **A Stop holds every wait** of the threads it stops (`stop`), until the
//!   person's next message to that thread. A message from inside a thread's
//!   control group lifts no hold. A held wait starts no turn, and what came
//!   while it was held starts none later: a wait for once whose time passed,
//!   or whose process ended, while it was held stays listed as `passed`,
//!   and starts nothing, until the person or the Agent ends it. A sender that
//!   is not the process that connected any more lifts nothing either.
//! - **The person sees every wait.** The `waits` op lists them, with a `wait`
//!   event on each change, and `end-wait` ends one.

mod clock;
mod goals;
mod retry;
mod schedule;
#[cfg(test)]
mod tests;

use schedule::{
    CLOCK_LOOK, FILES_RETRY, HELD_FOR_TOO_OFTEN, HELD_PASSED, Live, MAX_WAITS, MAX_WAITS_PER_THREAD, MIN_TURN_GAP, On,
    START_RETRY, Unsaved, WATCHER_RETRY, WaitLoad, advance_time, calendar, file_what, gap_after_restart, hour_full,
    parse_on, parse_set_wait, state_of, wait_event, wait_wire,
};
pub(super) use schedule::{LaterWaits, parse_wait_note, wait_note};

use super::Service;
use super::instance_resolve::InstanceUse;
use super::machine_events::{format_machine_event_json, project_path};
use super::waits::{EventMatcher, format_process_event_json, format_window_event_json};
use super::wire::{
    Broadcast, ReplyFrame, RequestOutcome, WAITS_SUBSCRIPTION, error_outcome, mcp_result, ok_reply, store_failed,
    unix_now,
};
use crate::log::Log;
use crate::store::{WaitLift, WaitPlanCheck, WaitRecord};
use crate::sys::{self, PidFd, ProcessExitStatus};
use crowbar_protocol::lever::{ErrorCode, Reply as WireReply, TaskChild, TurnState, WaitWire};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::time::{Duration, Instant};

pub(super) struct LaterTurn {
    pub(super) record: WaitRecord,
    pub(super) text: String,
    pub(super) retry_folder: Option<crate::project::FolderFingerprint>,
}

fn repeating_wait_tail(id: &str) -> String {
    format!("The wait {id} waits again. End it with end_wait when it is no longer needed.")
}

fn matching_event(repeat: bool, mut matches: impl DoubleEndedIterator<Item = Value>) -> Option<Value> {
    if repeat { matches.next_back() } else { matches.next() }
}

#[derive(Default)]
pub(super) struct SessionClock(clock::Clock);

impl SessionClock {
    pub(super) fn event(&self, wait: &WaitWire, state: &str) -> Broadcast {
        schedule::wire_event(self.0.session_wait(wait), state, (state == "ended").then_some("ended"))
    }
}

impl Service {
    pub(crate) fn set_wait_home(&mut self, home: &std::path::Path) {
        self.later.clock.set_home(home);
        self.set_session_clock(SessionClock(self.later.clock.clone()));
    }

    /// Reads the waits from the record once, after Lever starts.
    pub(super) fn load_later_waits(&mut self, log: &mut Log) {
        if self.later.load == WaitLoad::Loaded {
            return;
        }
        self.later.load = WaitLoad::Retry;
        match self.record().recheck_wait_plans(WaitPlanCheck::Sources) {
            Ok(held) => {
                let events = self.moved_waits(&held);
                self.defer_broadcasts(events);
            }
            Err(err) => {
                store_failed(log, &err);
                return;
            }
        }
        let waits = match self.store.waits(None) {
            Ok(waits) => waits,
            Err(err) => {
                store_failed(log, &err);
                return;
            }
        };
        match self.store.waits_stopped_threads() {
            Ok(threads) => self.later.stopped.extend(threads),
            Err(err) => {
                store_failed(log, &err);
                return;
            }
        }
        self.later.load = WaitLoad::Loaded;
        for record in waits {
            if !self.later.live.contains_key(&record.id) {
                self.watch_later_wait(&record);
                self.recover_goal_file(&record, log);
            }
        }
    }

    /// Clears any start retry backoff for pending waits belonging to `thread_id`.
    pub(super) fn rearm_later_waits_for_thread(&mut self, thread_id: &str) {
        let live = &self.later.live;
        self.later
            .start_retry
            .retain(|id, _| live.get(id).is_none_or(|l| l.thread_id != thread_id));
    }

    /// Clears any start retry backoff for pending waits whose thread's target
    /// harness instance is now runnable.
    pub(super) fn rearm_later_waits_for_runnable_instances(&mut self) {
        let ready_ids: Vec<String> = self
            .later
            .start_retry
            .keys()
            .filter(|id| {
                self.later
                    .live
                    .get(*id)
                    .is_some_and(|l| self.is_thread_instance_runnable(&l.thread_id))
            })
            .cloned()
            .collect();
        for id in ready_ids {
            self.later.start_retry.remove(&id);
        }
    }

    pub(super) fn queue_can_follow(&self, thread: &str, turn: u64, state: &TurnState) -> bool {
        match state {
            TurnState::Done => true,
            TurnState::Failed | TurnState::Stopped if self.recorded().goal_closed(thread, turn) => {
                !self.recorded().work_stop_pending(thread) && self.allows_machine_turns(thread)
            }
            TurnState::Failed => true,
            _ => false,
        }
    }

    fn queued_drainable(&self, thread_id: &str) -> bool {
        matches!(self.recorded().archived(thread_id), Ok(false))
            && self.recorded().has_queued(thread_id)
            && self.recorded().latest_turn(thread_id).is_ok_and(|latest| {
                latest.is_none_or(|(turn, state, _)| self.queue_can_follow(thread_id, turn, &state))
            })
            && !self.recorded().waits_for_retry(thread_id)
    }

    pub(super) fn restore_queued_work(&mut self) {
        for thread in self.recorded().queued_threads().unwrap_or_default() {
            if self.recorded().queue_needs_recovery(&thread) == Ok(true) {
                self.rearm_thread_for_runnable_instance(&thread);
            } else {
                self.rearm_queue_after_goal_stop(&thread, None);
            }
        }
    }

    pub(super) fn rearm_queue_after_goal_stop(&mut self, thread: &str, stopped: Option<&[TaskChild]>) {
        if let Ok(Some((turn, TurnState::Stopped | TurnState::Failed, _))) = self.recorded().latest_turn(thread)
            && stopped.is_none_or(|turns| turns.iter().any(|child| child.turn == turn))
            && self.recorded().goal_closed(thread, turn)
            && self.is_thread_instance_runnable(thread)
            && self.queued_drainable(thread)
        {
            self.rearm_queued_for_thread(thread);
        }
    }

    /// Re-arms pending waits and queued messages for `thread_id` once its
    /// target harness instance is runnable.
    pub(super) fn rearm_thread_for_runnable_instance(&mut self, thread_id: &str) {
        if !self.is_thread_instance_runnable(thread_id) {
            return;
        }
        self.rearm_later_waits_for_thread(thread_id);
        if self.queued_drainable(thread_id) {
            self.rearm_queued_for_thread(thread_id);
        }
    }

    pub(super) fn refresh_report_harnesses(&mut self) -> Result<(), String> {
        let mut runnable = Vec::new();
        let mut active_only = Vec::new();
        for inst in self.enabled_instances() {
            if self.resolve_send_instance(&inst.id, true, None).is_ok() {
                runnable.push(inst.id.clone());
            } else if self
                .resolve_instance(&inst.id, true, None, InstanceUse::ActiveTurn)
                .is_ok()
            {
                active_only.push(inst.id.clone());
            }
        }
        self.record().set_report_harnesses(&runnable, &active_only)
    }

    /// Re-arms pending waits and queued messages for every non-archived thread
    /// whose target harness instance is now runnable.
    pub(super) fn rearm_threads_for_runnable_instances(&mut self, log: &mut Log) {
        if let Err(err) = self.refresh_report_harnesses() {
            store_failed(log, &err);
        }
        self.rearm_later_waits_for_runnable_instances();
        let Ok(threads) = self.recorded().threads(None) else {
            return;
        };
        for thread in threads {
            if !thread.archived && self.is_thread_instance_runnable(&thread.id) && self.queued_drainable(&thread.id) {
                self.rearm_queued_for_thread(&thread.id);
            }
        }
    }

    /// A Stop holds the waits of the thread it stops, or of every thread.
    pub(super) fn hold_waits_for_stop(
        &mut self,
        thread_id: Option<&str>,
        log: &mut Log,
    ) -> Result<Vec<Broadcast>, String> {
        self.load_later_waits(log);
        self.later.hold_for_stop(&self.store, thread_id)
    }

    pub(super) fn moved_waits(&mut self, held: &[WaitRecord]) -> Vec<Broadcast> {
        held.iter()
            .map(|record| {
                self.later.pending.remove(&record.id);
                self.later.start_retry.remove(&record.id);
                if record.held_by_goal() {
                    self.later.live.remove(&record.id);
                }
                if let Some(live) = self.later.live.get_mut(&record.id) {
                    live.unsaved = None;
                    live.seen_seq = self.waits.current_seq();
                }
                wait_event(record, "held", None, &self.later.clock)
            })
            .collect()
    }

    fn watch_later_wait(&mut self, record: &WaitRecord) {
        if record.held_by_goal() {
            return;
        }
        let Some(on) = parse_on(record) else {
            return;
        };
        if record.pending.is_some() {
            self.later.pending.insert(record.id.clone());
        }
        let pidfd = match &on {
            On::Process { pid, start_time, .. } => {
                // Reject recycled PIDs whose start_time changed while Lever was not running.
                if start_time.is_some() && sys::start_time(*pid) != *start_time {
                    None
                } else {
                    PidFd::open(*pid).ok()
                }
            }
            _ => None,
        };
        let file = match &on {
            On::Event(EventMatcher::FileChanged { path }) => Some(path.clone()),
            _ => None,
        };
        self.later.live.insert(
            record.id.clone(),
            Live {
                retry: retry::plan(record).is_some(),
                thread_id: record.thread_id.clone(),
                on,
                repeat: record.repeat,
                seen_seq: self.waits.current_seq(),
                pidfd,
                came: false,
                unsaved: None,
                started_turn: None,
                event_ready_at: Instant::now() + gap_after_restart(&record.kind, &record.fired, unix_now()),
            },
        );
        if let Some(path) = file
            && !self.waits.has_file_scope(&record.id)
            && self
                .add_file_scope(&record.id, &record.thread_id, path.as_deref())
                .is_err()
        {
            self.later.files_tried.insert(record.id.clone(), Instant::now());
        }
    }

    /// Reads what changed in the projects before a harness is heard, and
    /// marks it as taken by each file wait whose turn still works: the
    /// turn's last write and its end can come in one wake, and the write is
    /// the turn's own.
    pub(super) fn mark_own_turn_changes(&mut self) {
        if self.later.live.values().all(|l| l.started_turn.is_none()) {
            return;
        }
        // Drain unboundedly so a turn's whole burst of writes is marked as its own.
        self.drain_machine_sources_fully();
        let seq = self.waits.current_seq();
        let working = self.recorded().working_turn_numbers();
        for live in self.later.live.values_mut() {
            if matches!(live.on, On::Event(EventMatcher::FileChanged { .. }))
                && live.started_turn.is_some()
                && working.get(&live.thread_id).copied() == live.started_turn
            {
                live.seen_seq = live.seen_seq.max(seq);
            }
        }
    }

    /// Watches the files of each wait on one whose folders are not watched,
    /// as after a restart when its folder was not there, and reads what
    /// Base and the projects say changed.
    fn watch_later_machine(&mut self, log: &mut Log) -> Vec<Broadcast> {
        let mut broadcasts = Vec::new();
        // Retry lost scopes immediately and drop retry state for ended waits.
        let lost = self.waits.take_lost_file_scopes();
        for owner in &lost {
            self.later.files_tried.remove(owner);
        }
        let live = &self.later.live;
        self.later.files_tried.retain(|id, _| live.contains_key(id));
        let due: Vec<(String, String, Option<String>)> = self
            .later
            .live
            .iter()
            .filter_map(|(id, live)| match &live.on {
                On::Event(EventMatcher::FileChanged { path }) if !self.waits.has_file_scope(id) => {
                    Some((id.clone(), live.thread_id.clone(), path.clone()))
                }
                _ => None,
            })
            .filter(|(id, _, _)| {
                self.later
                    .files_tried
                    .get(id)
                    .is_none_or(|at| at.elapsed() >= FILES_RETRY)
            })
            .collect();
        for (id, thread_id, path) in due {
            if self.add_file_scope(&id, &thread_id, path.as_deref()).is_err() {
                self.later.files_tried.insert(id.clone(), Instant::now());
            } else {
                self.later.files_tried.remove(&id);
                // Advance seen_seq only on initial watch so a re-watched lost folder keeps its removal event.
                let seq = self.waits.current_seq();
                if !lost.contains(&id)
                    && let Some(live) = self.later.live.get_mut(&id)
                {
                    live.seen_seq = live.seen_seq.max(seq);
                }
            }
            if self.later.live.get(&id).is_some_and(|live| live.unsaved.is_none())
                && let Ok(Some(record)) = self.store.wait(&id)
            {
                broadcasts.extend(self.recover_goal_file(&record, log));
            }
        }
        self.sync_machine_sources();
        self.drain_machine_sources();
        broadcasts
    }

    /// How long until a wait on the clock comes, a turn a wait could not
    /// start is tried again, or Lever tries again to watch a thread's windows.
    pub(super) fn later_next_timeout(&self, checking: impl Fn(&str) -> bool) -> Option<Duration> {
        let now = unix_now();
        let mut earliest = (self.later.load == WaitLoad::Retry).then_some(START_RETRY);
        let mut take = |d: Duration| earliest = Some(earliest.map_or(d, |e: Duration| e.min(d)));
        for (id, live) in &self.later.live {
            match &live.unsaved {
                Some(Unsaved::Hold { retry, .. }) => {
                    take(retry.saturating_duration_since(Instant::now()));
                    continue;
                }
                Some(Unsaved::Event(_)) => take(START_RETRY),
                None => {}
            }
            if let On::Event(matcher) = &live.on
                && live.unsaved.is_none()
                && self.waits.has_unseen_events(&live.thread_id, matcher, live.seen_seq)
            {
                return Some(Duration::ZERO);
            }
            if let On::Time = live.on
                && (live.retry || !self.later.stopped.contains(&live.thread_id))
                && !self.later.pending.contains(id)
                && let Ok(Some(record)) = self.store.wait(id)
                && record.held.is_none()
                && let Some(next) = record.next_at
            {
                // Re-check at least every minute in case the system clock jumps forward.
                take(if self.later.schedule_pending(&record) {
                    START_RETRY
                } else {
                    Duration::from_secs(next.saturating_sub(now).max(0) as u64).min(CLOCK_LOOK)
                });
            }
            if let On::Event(m) = &live.on
                && m.is_window()
                && !self.waits.has_thread_watcher(&live.thread_id)
            {
                let since = self
                    .later
                    .watcher_tried
                    .get(&live.thread_id)
                    .map_or(WATCHER_RETRY, Instant::elapsed);
                take(WATCHER_RETRY.saturating_sub(since));
            }
        }
        for (id, live) in &self.later.live {
            if let On::Event(EventMatcher::FileChanged { .. }) = live.on
                && !self.waits.has_file_scope(id)
            {
                let since = self.later.files_tried.get(id).map_or(FILES_RETRY, Instant::elapsed);
                take(FILES_RETRY.saturating_sub(since));
            }
        }
        for id in &self.later.pending {
            let Some(live) = self.later.live.get(id) else {
                continue;
            };
            if live.unsaved.is_some() || checking(&live.thread_id) {
                continue;
            }
            if let Some(at) = self.later.start_retry.get(id)
                && *at > Instant::now()
            {
                take(at.saturating_duration_since(Instant::now()));
            } else if self.ready_for_wait(id, &live.thread_id, live.retry) {
                take(live.event_ready_at.saturating_duration_since(Instant::now()));
            }
        }
        earliest
    }

    fn refresh_wait_schedule(&mut self, record: &mut WaitRecord, now: i64) -> Result<bool, String> {
        if let Some(mut calendar) = calendar(record) {
            if self.later.clock.zone().is_err() || !calendar.refresh_schedule(record, now, &self.later.clock)? {
                return Ok(false);
            }
        } else if let Some(lifted) = schedule::pending_release(record) {
            advance_time(record, lifted, &self.later.clock)?;
        } else {
            return Ok(false);
        }
        self.record().wait_comes_next(record)?;
        Ok(true)
    }

    fn refresh_wait_clock(&mut self, now: i64, log: &mut Log) -> Vec<Broadcast> {
        let mut broadcasts = Vec::new();
        if !self.later.live.values().any(|live| matches!(live.on, On::Time)) {
            return broadcasts;
        }
        self.later.refresh_zone(log);
        if self.later.schedules_current {
            return broadcasts;
        }
        let waits = match self.store.waits(None) {
            Ok(waits) => waits,
            Err(err) => {
                store_failed(log, &err);
                return broadcasts;
            }
        };
        let mut retry = false;
        for mut record in waits {
            if self
                .later
                .live
                .get(&record.id)
                .is_some_and(|live| live.unsaved.is_some())
            {
                continue;
            }
            match self.refresh_wait_schedule(&mut record, now) {
                Ok(true) => broadcasts.push(wait_event(&record, state_of(&record), None, &self.later.clock)),
                Ok(false) => {}
                Err(err) => {
                    store_failed(log, &err);
                    retry = true;
                }
            }
        }
        self.later.schedules_current = !retry;
        broadcasts
    }

    fn skip_held_time(&mut self, record: &mut WaitRecord, now: i64) -> Result<(), String> {
        if self.later.schedule_pending(record) {
            return Ok(());
        }
        if record.kind == "time" && record.repeat && record.next_at.is_some_and(|at| at <= now) {
            advance_time(record, now, &self.later.clock)?;
            self.record().wait_comes_next(record)?;
        }
        Ok(())
    }

    /// Looks at what every wait waits on, and keeps the event of each that
    /// came. Gives what to tell who watches, and the waits whose turns are
    /// to start, in the order they are tried.
    pub(super) fn look_at_later_waits(&mut self, log: &mut Log) -> (Vec<Broadcast>, Vec<String>) {
        self.load_later_waits(log);
        if self.later.live.is_empty() {
            self.sync_machine_sources();
            return (Vec::new(), Vec::new());
        }
        self.watch_later_windows();
        let mut broadcasts = self.watch_later_machine(log);
        let now = unix_now();
        broadcasts.extend(self.refresh_wait_clock(now, log));
        let ids: Vec<String> = self.later.live.keys().cloned().collect();
        for id in ids {
            if let Some(live) = self.later.live.get_mut(&id)
                && let Some(Unsaved::Hold { reason, retry }) = live.unsaved
            {
                if retry <= Instant::now() {
                    live.unsaved = None;
                    self.hold_goal_wait(&id, Some(reason), &mut broadcasts, log);
                }
                continue;
            }
            let Some(event) = self.later_wait_came(&id, now) else {
                continue;
            };
            broadcasts.extend(self.later_wait_has_event(&id, event, log));
        }
        let mut due: Vec<String> = self.later.pending.iter().cloned().collect();
        due.sort();
        (broadcasts, due)
    }

    /// Keeps a context watcher for each thread with a wait on a window.
    fn watch_later_windows(&mut self) {
        let threads: HashSet<String> = self
            .later
            .live
            .values()
            .filter(|live| matches!(&live.on, On::Event(m) if m.is_window()))
            .map(|live| live.thread_id.clone())
            .collect();
        for tid in threads {
            if self.waits.has_thread_watcher(&tid) {
                continue;
            }
            if self
                .later
                .watcher_tried
                .get(&tid)
                .is_some_and(|at| at.elapsed() < WATCHER_RETRY)
            {
                continue;
            }
            self.later.watcher_tried.insert(tid.clone(), Instant::now());
            if self.ensure_thread_context_watcher(&tid).is_ok() {
                // Advance seen_seq to skip events emitted before the thread's watcher existed.
                let seq = self.waits.current_seq();
                for live in self
                    .later
                    .live
                    .values_mut()
                    .filter(|l| l.thread_id == tid && matches!(&l.on, On::Event(m) if m.is_window()))
                {
                    live.seen_seq = live.seen_seq.max(seq);
                }
            }
        }
        self.drain_thread_watchers();
    }

    /// The event a wait's thread is to be told of, when it came.
    fn later_wait_came(&mut self, id: &str, now: i64) -> Option<Value> {
        let live = self.later.live.get_mut(id)?;
        let unsaved = match live.unsaved.take() {
            Some(Unsaved::Event(event)) => Some(event),
            hold @ Some(Unsaved::Hold { .. }) => {
                live.unsaved = hold;
                return None;
            }
            None => None,
        };
        let pending = self.later.pending.contains(id);
        let live = self.later.live.get(id)?;
        if unsaved.is_some() && !(live.repeat && matches!(live.on, On::Event(_))) {
            return unsaved;
        }
        match &live.on {
            On::Event(matcher) => {
                let own_turn_works = matches!(matcher, EventMatcher::FileChanged { .. })
                    && live.started_turn.is_some()
                    && self.recorded().working_turn_number(&live.thread_id) == live.started_turn;
                let skip = own_turn_works || pending && !live.repeat;
                let (last, found) = if matcher.is_machine() {
                    let events = self.waits.machine_events_after(&live.thread_id, live.seen_seq);
                    let last = events.last().map(|ev| ev.seq);
                    let matches = events
                        .into_iter()
                        .filter(|ev| matcher.matches_machine_event(&ev.event))
                        .map(|ev| format_machine_event_json(&ev.event));
                    (last, (!skip).then(|| matching_event(live.repeat, matches)).flatten())
                } else {
                    let events = self.waits.window_events_after(&live.thread_id, live.seen_seq);
                    let last = events.last().map(|(seq, _)| *seq);
                    let matches = events
                        .iter()
                        .filter(|(_, ev)| matcher.matches_window_event(ev))
                        .map(|(_, ev)| format_window_event_json(ev));
                    (last, (!skip).then(|| matching_event(live.repeat, matches)).flatten())
                };
                if let (Some(last), Some(live)) = (last, self.later.live.get_mut(id)) {
                    live.seen_seq = last;
                }
                found.or(unsaved)
            }
            On::Process {
                pid,
                start_time,
                command,
            } => {
                if live.came || pending {
                    return None;
                }
                let (pid, start_time, command) = (*pid, *start_time, command.clone());
                let tid = live.thread_id.clone();
                let event = match &live.pidfd {
                    Some(pidfd) if !pidfd.has_exited() => return None,
                    Some(pidfd) => {
                        let status = pidfd.read_exit_status();
                        match self.waits.seen_exit(&tid, pid, start_time) {
                            Some(ev) => format_process_event_json(&ev),
                            None => format_process_event_json(&super::waits::SequencedProcessEvent {
                                seq: 0,
                                pid,
                                pid_only: false,
                                start_time,
                                command,
                                status: status.unwrap_or(ProcessExitStatus {
                                    exit_code: None,
                                    signal: None,
                                }),
                            }),
                        }
                    }
                    None => json!({
                        "matched": true,
                        "event": "process_exited",
                        "process": { "pid": pid, "command": command, "exit_code": null, "signal": null },
                        "note": "It ended while Lever was not running, so how it ended is not known.",
                    }),
                };
                if let Some(live) = self.later.live.get_mut(id) {
                    live.came = true;
                }
                Some(event)
            }
            On::Time => {
                if pending {
                    return None;
                }
                let record = self.store.wait(id).ok().flatten()?;
                if self.later.schedule_pending(&record) {
                    return None;
                }
                let next = record.next_at?;
                (next <= now).then(|| {
                    json!({
                        "matched": true,
                        "event": "time",
                        "at": next,
                        "date": self.later.clock.local(next).map(jiff::civil::DateTime::date),
                    })
                })
            }
        }
    }

    /// A held wait drops its match. Other waits keep it until the thread
    /// is free and the gap between turns has elapsed.
    fn later_wait_has_event(&mut self, id: &str, mut event: Value, log: &mut Log) -> Vec<Broadcast> {
        let mut record = match self.store.wait(id) {
            Ok(Some(record)) => record,
            Ok(None) => {
                self.later.live.remove(id);
                return Vec::new();
            }
            Err(err) => {
                store_failed(log, &err);
                if let Some(live) = self.later.live.get_mut(id)
                    && !self.later.stopped.contains(&live.thread_id)
                {
                    live.unsaved = Some(Unsaved::Event(event));
                }
                return Vec::new();
            }
        };
        if self.later.held(&record) {
            // Held/stopped waits drop events, except repeating schedules still advance next_at.
            if let Err(err) = self.skip_held_time(&mut record, unix_now()) {
                store_failed(log, &err);
            }
            return Vec::new();
        }
        if record.pending.is_some() && !record.repeat {
            return Vec::new();
        }
        if self.observe_goal_file(&record, &mut event).is_err() {
            let mut broadcasts = Vec::new();
            if self.hold_goal_wait(id, Some("goal-folder"), &mut broadcasts, log) {
                return broadcasts;
            }
        }
        let data = event.to_string();
        if let Err(err) = self.store.set_wait_pending(id, Some(&data)) {
            store_failed(log, &err);
            if let Some(live) = self.later.live.get_mut(id) {
                live.unsaved = Some(Unsaved::Event(event));
            }
            return Vec::new();
        }
        self.later.pending.insert(id.to_string());
        if record.pending.is_some() {
            return Vec::new();
        }
        let mut came = record;
        came.pending = Some(data);
        vec![wait_event(&came, state_of(&came), None, &self.later.clock)]
    }

    pub(super) fn instance_ready_for_return(&self, meta: &crate::store::ThreadMeta) -> bool {
        !self.any_free_models_stale_for(&meta.harness_instance)
            && self
                .resolve_send_instance(&meta.harness_instance, true, Some(&meta.harness_name))
                .is_ok()
    }

    fn retry_wait_after_error(&mut self, id: &str, err: &str, log: &mut Log) {
        store_failed(log, err);
        self.delay_wait_start(id);
    }

    fn delay_wait_start(&mut self, id: &str) {
        self.later
            .start_retry
            .insert(id.to_owned(), Instant::now() + START_RETRY);
    }

    pub(super) fn ready_for_machine_turn(&self, thread_id: &str, retry: bool) -> bool {
        (if retry {
            self.free_for_retry(thread_id)
        } else {
            self.free_for_machine_turn(thread_id)
        }) && matches!(self.recorded().meta(thread_id), Ok(Some(meta)) if self.instance_ready_for_return(&meta))
            && self.recorded().assignment_paused(thread_id) == Ok(false)
            && self.recorded().pending_task_move(thread_id) == Ok(false)
    }

    fn ready_for_wait(&self, id: &str, thread: &str, retry: bool) -> bool {
        self.ready_for_machine_turn(thread, retry) && self.recorded().wait_paused(id) == Ok(false)
    }

    fn wait_start_delayed(&self, id: &str) -> bool {
        let now = Instant::now();
        self.later.start_retry.get(id).is_some_and(|at| now < *at)
            || self
                .later
                .live
                .get(id)
                .is_some_and(|live| live.unsaved.is_some() || live.event_ready_at > now)
    }

    pub(super) fn assignments_with_ready_waits(&self) -> HashSet<String> {
        self.later
            .pending
            .iter()
            .filter(|id| !self.wait_start_delayed(id))
            .filter_map(|id| {
                let live = self.later.live.get(id)?;
                (self.recorded().has_open_task(&live.thread_id) && self.ready_for_wait(id, &live.thread_id, live.retry))
                    .then(|| live.thread_id.clone())
            })
            .collect()
    }

    pub(super) fn active_wait_ids(&self, thread: &str) -> Option<Vec<String>> {
        Some(
            self.store
                .waits(Some(thread))
                .ok()?
                .into_iter()
                .filter(|wait| wait.held.is_none())
                .map(|wait| wait.id)
                .collect(),
        )
    }

    /// Whether the thread waits on something a program in its windows may
    /// bring about, a window, a process, a notification or a file, and not
    /// the clock or a service, or a wait of any kind is about to start a
    /// turn. Waits that cannot be read count as such.
    pub(super) fn waits_on_its_windows(&self, thread: &str) -> bool {
        self.store.waits(Some(thread)).map_or(true, |waits| {
            waits.iter().any(|wait| {
                wait.held.is_none()
                    && (wait.pending.is_some()
                        || !matches!(wait.kind.as_str(), "time" | "service_started" | "service_failed"))
            })
        })
    }

    pub(super) fn allows_machine_turns(&self, thread: &str) -> bool {
        !self.machine_turns_stopped(thread) && self.store.waits_allowed(thread).unwrap_or(false)
    }

    pub(super) fn allows_paired_work(&self, thread: &str) -> bool {
        !self.later.stopped.contains(thread)
            && !self.recorded().stop_holds_paired_work(thread)
            && self.store.waits_allowed(thread).unwrap_or(false)
    }

    pub(super) fn machine_turns_stopped(&self, thread_id: &str) -> bool {
        self.later.stopped.contains(thread_id) || self.recorded().stop_stands(thread_id)
    }

    pub(super) fn free_for_machine_turn(&self, thread_id: &str) -> bool {
        !self.updating_review(thread_id) && self.free_for_assignment(thread_id)
    }

    pub(super) fn free_for_assignment(&self, thread_id: &str) -> bool {
        !self.machine_turns_stopped(thread_id)
            && self.at_rest(thread_id)
            && !self.recorded().has_work_beside_a_turn(thread_id)
    }

    pub(super) fn free_for_thread_message(&self, thread_id: &str) -> bool {
        !self.updating_review(thread_id) && !self.machine_turns_stopped(thread_id) && self.at_rest(thread_id)
    }

    pub(super) fn results_stopped(&self, thread: &str) -> bool {
        self.later.stopped.contains(thread) || self.recorded().stop_holds_results(thread)
    }

    pub(super) fn free_for_results(&self, thread: &str) -> bool {
        !self.updating_review(thread)
            && !self.results_stopped(thread)
            && self.at_rest(thread)
            && !self.recorded().has_work_beside_a_turn(thread)
    }

    fn at_rest(&self, thread_id: &str) -> bool {
        !self.thread_busy(thread_id)
            && !self.recorded().holds_a_message_back(thread_id)
            && !self.loading_history(thread_id)
            && !self.captures.has_work_for_thread(thread_id)
    }

    pub(super) fn prepare_later_turn(
        &mut self,
        id: &str,
        started_threads: &HashSet<String>,
        broadcasts: &mut Vec<Broadcast>,
        log: &mut Log,
    ) -> Option<LaterTurn> {
        if self.wait_start_delayed(id) {
            return None;
        }
        let mut record = match self.store.wait(id) {
            Ok(Some(record)) => record,
            Ok(None) => {
                self.later.pending.remove(id);
                return None;
            }
            Err(err) => {
                self.retry_wait_after_error(id, &err, log);
                return None;
            }
        };
        let Some(event) = &record.pending else {
            self.later.pending.remove(id);
            return None;
        };
        if self.later.held(&record) {
            self.later.pending.remove(id);
            return None;
        }
        // Hold waits for archived threads (e.g. archived while Lever was stopped) instead of starting a turn.
        match self.recorded().archived(&record.thread_id) {
            Ok(true) => {
                let held = self
                    .record()
                    .stop_new_waits(Some(&record.thread_id))
                    .and_then(|()| self.hold_waits_for_stop(Some(&record.thread_id), log));
                match held {
                    Ok(held) => broadcasts.extend(held),
                    Err(err) => self.retry_wait_after_error(id, &err, log),
                }
                return None;
            }
            Ok(false) => {}
            Err(err) => {
                self.retry_wait_after_error(id, &err, log);
                return None;
            }
        }
        if !self.goal_wait_ready(&record, broadcasts, log) {
            return None;
        }
        let retry = retry::plan(&record);
        if started_threads.contains(&record.thread_id) || !self.ready_for_wait(id, &record.thread_id, retry.is_some()) {
            self.later.start_retry.remove(id);
            return None;
        }
        let now = unix_now();
        if hour_full(&record.kind, &record.fired, now) {
            self.later.pending.remove(id);
            match self.record().wait_held(id, HELD_FOR_TOO_OFTEN, now) {
                Ok(Some(held)) => broadcasts.push(wait_event(&held, "held", None, &self.later.clock)),
                Ok(None) => {}
                Err(err) => store_failed(log, &err),
            }
            let _ = log.write(
                crate::log::Event::Harness,
                &format!("held wait {id} of {}: it came too often", record.thread_id),
            );
            return None;
        }
        if let Some(plan) = retry {
            return Some(LaterTurn {
                record,
                retry_folder: plan.folder,
                text: String::new(),
            });
        }
        let ends = !record.repeat;
        let note = match wait_note(&record) {
            Some(note) => format!("{note}\n\n"),
            None if record.kind == "time" => {
                self.later.pending.remove(id);
                self.later.live.remove(id);
                return None;
            }
            None => String::new(),
        };
        let timing;
        let event = if record.kind == "time" {
            if self.later.schedule_pending(&record) {
                self.later
                    .start_retry
                    .insert(id.to_string(), Instant::now() + START_RETRY);
                return None;
            }
            timing = self.later.clock.event(event, record.next_at?, now);
            &timing
        } else {
            event
        };
        let text = format!(
            "{note}[A wait you set came: {}.]\n{}\n{}",
            self.later.label(&record),
            event,
            if ends {
                format!("The wait {id} has ended.")
            } else {
                repeating_wait_tail(id)
            }
        );
        record.fired.retain(|t| *t > now - 3600);
        record.fired.push(now);
        if record.kind == "time"
            && record.repeat
            && let Err(err) = advance_time(&mut record, now, &self.later.clock)
        {
            store_failed(log, &err);
            self.later
                .start_retry
                .insert(id.to_string(), Instant::now() + START_RETRY);
            return None;
        }
        Some(LaterTurn {
            record,
            text,
            retry_folder: None,
        })
    }

    pub(super) fn retried_wait(&mut self, thread: &str, turn: u64, message: &str, log: &mut Log) -> Vec<Broadcast> {
        let Some(tail) = message.lines().next_back() else {
            return Vec::new();
        };
        self.load_later_waits(log);
        let Some((id, _)) = self.later.live.iter().find(|(id, live)| {
            live.thread_id == thread
                && live.repeat
                && matches!(live.on, On::Event(EventMatcher::FileChanged { .. }))
                && tail == repeating_wait_tail(id)
        }) else {
            return Vec::new();
        };
        let id = id.clone();
        self.drain_machine_sources_fully();
        let before = self.later_wait_came(&id, unix_now());
        if let Some(live) = self.later.live.get_mut(&id) {
            live.started_turn = Some(turn);
        }
        before.map_or_else(Vec::new, |event| self.later_wait_has_event(&id, event, log))
    }

    pub(super) fn later_turn_sent(
        &mut self,
        mut record: WaitRecord,
        outcome: RequestOutcome,
        broadcasts: &mut Vec<Broadcast>,
    ) -> Option<String> {
        broadcasts.extend(outcome.broadcasts);
        let Some(turn) = outcome.reply.as_ref().and_then(ReplyFrame::sent_turn) else {
            self.delay_wait_start(&record.id);
            return None;
        };
        self.later.pending.remove(&record.id);
        self.later.start_retry.remove(&record.id);
        record.turns += 1;
        record.pending = None;
        if record.repeat {
            if let Some(live) = self.later.live.get_mut(&record.id) {
                live.started_turn = Some(turn);
                if matches!(live.on, On::Event(_)) {
                    live.event_ready_at = Instant::now() + MIN_TURN_GAP;
                }
            }
            broadcasts.push(wait_event(&record, "waiting", None, &self.later.clock));
        } else {
            if self.later.live.remove(&record.id).is_some_and(|live| live.retry) {
                self.later.stopped.remove(&record.thread_id);
            }
            broadcasts.push(wait_event(&record, "ended", Some("came"), &self.later.clock));
        }
        Some(record.thread_id)
    }

    /// `set_wait`: keeps a wait that outlasts the turn.
    pub(super) fn handle_mcp_set_wait(
        &mut self,
        thread_id: &str,
        turn: u64,
        arguments: &Value,
        log: &mut Log,
    ) -> RequestOutcome {
        self.keep_wait(thread_id, turn, arguments, None, log)
    }

    fn keep_wait(
        &mut self,
        thread_id: &str,
        turn: u64,
        arguments: &Value,
        retry: Option<retry::RetryPlan>,
        log: &mut Log,
    ) -> RequestOutcome {
        self.load_later_waits(log);
        let fail = |text: String| {
            if retry.is_some() {
                return error_outcome(ErrorCode::Refused, &text);
            }
            RequestOutcome {
                reply: Some(mcp_result(false, text, None)),
                ..Default::default()
            }
        };
        if retry.is_none() && self.machine_turns_stopped(thread_id) {
            return fail("The person stopped this thread. No wait is set until their next message.".to_string());
        }
        let now = unix_now();
        if arguments["on"] == "time" {
            if retry.is_none()
                && let Err(reason) = self.recorded().check_time_wait(thread_id, turn)
            {
                return fail(reason);
            }
            self.later.refresh_zone(log);
        }
        let new = match parse_set_wait(arguments, now, &self.later.clock) {
            Ok(new) => new,
            Err(msg) => return fail(msg),
        };
        let all = match self.store.waits(None) {
            Ok(all) => all,
            Err(err) => return fail(format!("Lever could not read the waits: {err}")),
        };
        if retry.is_some() && all.iter().any(|w| w.thread_id == thread_id && retry::plan(w).is_some()) {
            return fail("This thread is already waiting to try again.".into());
        }
        if all.iter().filter(|w| w.thread_id == thread_id).count() >= MAX_WAITS_PER_THREAD {
            return fail(format!(
                "This thread has {MAX_WAITS_PER_THREAD} waits, the most it may have. End one with end_wait first."
            ));
        }
        let record = self.recorded();
        let live = all.iter().filter(|w| !record.archived(&w.thread_id).unwrap_or(false));
        if live.count() >= MAX_WAITS {
            return fail(format!("The machine has {MAX_WAITS} waits, the most it may have."));
        }
        let mut spec = new.spec;
        if let Some(plan) = &retry {
            spec["retry"] = json!(plan);
        }
        let linked = match self.recorded().goal_turn(thread_id, turn) {
            Ok(crate::store::GoalTurn::Open) => true,
            Ok(crate::store::GoalTurn::Unscoped) => false,
            Ok(crate::store::GoalTurn::Closed) => {
                return fail("The goal changed. Check the current instructions.".into());
            }
            Err(error) => return fail(error),
        };
        if linked && let Some(folder) = self.session_catalog_folder(thread_id) {
            spec["goal_folder"] = json!(folder);
        }
        let mut what = new.what;
        let mut on = new.on;
        if let On::Process { pid, .. } = on {
            let (harness_pid, others) = self.thread_harness_identity(thread_id);
            if !self.cgroups.pid_belongs_to_thread(thread_id, pid, harness_pid, &others) {
                return fail(format!("Process {pid} is not running in this thread's control group."));
            }
            // Capture start_time to distinguish this process from later PID reuse.
            let Some(start_time) = sys::start_time(pid) else {
                return fail(format!(
                    "Lever could not read when process {pid} started. It may have ended already."
                ));
            };
            let start_time = Some(start_time);
            let command = sys::process_command(pid);
            if let Some(cmd) = &command {
                what = format!("Process {pid} ({cmd}) ends");
            }
            spec["start_time"] = json!(start_time);
            spec["command"] = json!(command);
            on = On::Process {
                pid,
                start_time,
                command,
            };
        }
        let id = format!("w-{}", sys::random_hex(6));
        match &on {
            On::Event(m) if m.is_window() => {
                if let Err(msg) = self.ensure_thread_context_watcher(thread_id) {
                    return fail(msg);
                }
            }
            On::Event(m) if m.is_service() => {
                if let Err(msg) = self.waits.ensure_services_report() {
                    return fail(msg);
                }
            }
            On::Event(EventMatcher::FileChanged { path }) => {
                let root = match self.thread_project_root(thread_id) {
                    Ok(root) => root,
                    Err(msg) => return fail(msg),
                };
                let rel = match project_path(&root, path.as_deref()) {
                    Ok(rel) => rel,
                    Err(msg) => return fail(msg),
                };
                if linked && let Err(msg) = self.remember_goal_file(thread_id, &mut spec, rel.as_deref(), new.repeat) {
                    return fail(msg);
                }
                if let Err(msg) = self.add_file_scope(&id, thread_id, rel.as_deref()) {
                    return fail(msg);
                }
                what = file_what(rel.as_deref());
                spec["path"] = json!(rel);
                on = On::Event(EventMatcher::FileChanged { path: rel });
            }
            _ => {}
        }
        let record = WaitRecord {
            id,
            thread_id: thread_id.to_string(),
            kind: new.kind.to_string(),
            spec: spec.to_string(),
            what,
            repeat: new.repeat,
            held: None,
            held_at: None,
            lifted_at: None,
            next_at: new.next_at,
            pending: None,
            fired: Vec::new(),
            turns: 0,
            created_at: now,
        };
        if let Err(err) = self.record().wait_kept(&record, turn, retry.is_some()) {
            if matches!(on, On::Event(EventMatcher::FileChanged { .. })) {
                self.sync_machine_sources();
            }
            store_failed(log, &err);
            return fail(format!("Lever could not keep the wait: {err}"));
        }
        self.watch_later_wait(&record);
        if retry.is_some() {
            return RequestOutcome {
                reply: Some(ok_reply()),
                broadcasts: vec![wait_event(&record, "waiting", None, &self.later.clock)],
                subscribe: None,
            };
        }
        if let On::Process { .. } = on
            && self.later.live.get(&record.id).is_some_and(|l| l.pidfd.is_none())
        {
            let _ = self.record().wait_ended(&record.id);
            self.later.live.remove(&record.id);
            return fail("Lever could not watch that process. It may have ended already.".to_string());
        }
        let mut reply = serde_json::to_value(wait_wire(&record, &self.later.clock)).unwrap_or_default();
        reply["instructions"] = json!(if record.repeat && matches!(on, On::Event(_)) {
            "The latest match starts a turn at least a minute after the last. End the wait with end_wait."
        } else if record.repeat {
            "Your thread's next turn starts each time it comes. End it with end_wait."
        } else {
            "Your thread's next turn starts when it comes, and the wait ends."
        });
        let mut broadcasts = vec![wait_event(&record, "waiting", None, &self.later.clock)];
        broadcasts.extend(self.recover_goal_file(&record, log));
        RequestOutcome {
            reply: Some(mcp_result(true, reply.to_string(), None)),
            subscribe: None,
            broadcasts,
        }
    }

    fn listed_waits(&self, waits: &[WaitRecord], thread: Option<&str>) -> Vec<WaitWire> {
        waits
            .iter()
            .map(|wait| wait_wire(wait, &self.later.clock))
            .chain(
                self.session_waits()
                    .filter(|wait| thread.is_none_or(|id| wait.thread == id))
                    .map(|wait| self.later.clock.session_wait(&wait)),
            )
            .collect()
    }

    /// `list_waits`: the calling thread's waits.
    pub(super) fn handle_mcp_list_waits(&mut self, thread_id: &str, turn: u64, log: &mut Log) -> RequestOutcome {
        self.load_later_waits(log);
        let broadcasts = self.refresh_wait_clock(unix_now(), log);
        let reply = match self.record().receive_waits(thread_id, turn) {
            Ok(waits) => {
                let list = self.listed_waits(&waits, Some(thread_id));
                mcp_result(true, json!({ "waits": list }).to_string(), None)
            }
            Err(err) => mcp_result(false, format!("Lever could not read the waits: {err}"), None),
        };
        RequestOutcome {
            reply: Some(reply),
            subscribe: None,
            broadcasts,
        }
    }

    /// `end_wait`: ends one of the calling thread's waits.
    pub(super) fn handle_mcp_end_wait(&mut self, thread_id: &str, arguments: &Value, log: &mut Log) -> RequestOutcome {
        self.load_later_waits(log);
        let Some(id) = arguments.get("wait").and_then(Value::as_str) else {
            return RequestOutcome {
                reply: Some(mcp_result(
                    false,
                    "end_wait needs 'wait', the wait's ID.".to_string(),
                    None,
                )),
                subscribe: None,
                broadcasts: Vec::new(),
            };
        };
        match self.store.wait(id) {
            Ok(Some(record)) if record.thread_id == thread_id => match self.end_later_wait(record, "ended", log) {
                Ok(broadcasts) => RequestOutcome {
                    reply: Some(mcp_result(true, format!("The wait {id} has ended."), None)),
                    subscribe: None,
                    broadcasts,
                },
                Err(err) => RequestOutcome {
                    reply: Some(mcp_result(false, format!("Lever could not end the wait: {err}"), None)),
                    subscribe: None,
                    broadcasts: Vec::new(),
                },
            },
            Ok(_) if self.session_wait(thread_id).is_some_and(|wait| wait.wait == id) => RequestOutcome {
                reply: Some(mcp_result(
                    false,
                    "Use the harness’s scheduling tools to end its jobs while it is working.".into(),
                    None,
                )),
                subscribe: None,
                broadcasts: Vec::new(),
            },
            Ok(_) => RequestOutcome {
                reply: Some(mcp_result(false, format!("This thread has no wait {id}."), None)),
                subscribe: None,
                broadcasts: Vec::new(),
            },
            Err(err) => RequestOutcome {
                reply: Some(mcp_result(false, format!("Lever could not read the wait: {err}"), None)),
                subscribe: None,
                broadcasts: Vec::new(),
            },
        }
    }

    /// Ends a wait: the record first, and Lever stops watching it only once
    /// the record has let it go.
    fn end_later_wait(&mut self, record: WaitRecord, why: &str, log: &mut Log) -> Result<Vec<Broadcast>, String> {
        let ended = self
            .record()
            .wait_ended(&record.id)
            .inspect_err(|err| store_failed(log, err))?;
        self.later.live.remove(&record.id);
        self.later.pending.remove(&record.id);
        self.later.start_retry.remove(&record.id);
        Ok(if ended {
            vec![wait_event(&record, "ended", Some(why), &self.later.clock)]
        } else {
            Vec::new()
        })
    }

    /// `waits`: every wait, or one thread's. With `watch`, the peer is told of
    /// each change after.
    pub(super) fn handle_waits(&mut self, thread: Option<&str>, watch: bool, log: &mut Log) -> RequestOutcome {
        self.load_later_waits(log);
        if watch && self.later.load != WaitLoad::Loaded {
            return error_outcome(ErrorCode::StorageError, "Lever could not read all waits. Try again.");
        }
        let broadcasts = self.refresh_wait_clock(unix_now(), log);
        match self.recorded().listed_waits(thread) {
            Ok(waits) => {
                let list = self.listed_waits(&waits, thread);
                RequestOutcome {
                    reply: Some(WireReply::Waits { waits: list }.into()),
                    subscribe: watch.then(|| WAITS_SUBSCRIPTION.to_string()),
                    broadcasts,
                }
            }
            Err(err) => error_outcome(ErrorCode::StorageError, &err),
        }
    }

    /// `end-wait`: the person ends a wait.
    pub(super) fn end_saved_wait(&mut self, id: &str, log: &mut Log) -> RequestOutcome {
        self.load_later_waits(log);
        match self.store.wait(id) {
            Ok(Some(record)) => match self.end_later_wait(record, "ended", log) {
                Ok(broadcasts) => RequestOutcome {
                    reply: Some(ok_reply()),
                    subscribe: None,
                    broadcasts,
                },
                Err(err) => error_outcome(ErrorCode::StorageError, &err),
            },
            Ok(None) => error_outcome(ErrorCode::NoWait, &format!("There is no wait {id}.")),
            Err(err) => error_outcome(ErrorCode::StorageError, &err),
        }
    }

    /// The person's next message to a thread lifts the hold on its waits.
    /// A wait for once whose time passed, or whose process ended, while it
    /// was held stays held as `passed`: what came then starts no turn.
    pub(super) fn lift_waits(&mut self, thread_id: &str, lift: WaitLift, log: &mut Log) -> Vec<Broadcast> {
        self.load_later_waits(log);
        let now = unix_now();
        let mut broadcasts = self.refresh_wait_clock(now, log);
        let mut held = match self.store.waits_to_lift(thread_id, lift) {
            Ok(waits) => waits,
            Err(err) => {
                store_failed(log, &err);
                return broadcasts;
            }
        };
        if !held.is_empty() {
            let hidden = match self.record().recheck_wait_plans(WaitPlanCheck::Lift(thread_id, lift)) {
                Ok(hidden) => hidden,
                Err(err) => {
                    store_failed(log, &err);
                    return broadcasts;
                }
            };
            held.retain(|record| !hidden.iter().any(|h| h.id == record.id));
            broadcasts.extend(self.moved_waits(&hidden));
        }
        // Mark already-passed waits as HELD_PASSED before lifting so a crash mid-lift cannot fire them.
        for record in &held {
            if !self.later.live.contains_key(&record.id) {
                self.watch_later_wait(record);
            }
            let Some(live) = self.later.live.get_mut(&record.id) else {
                return broadcasts;
            };
            live.unsaved = None;
            let gone = match live.on {
                On::Time if !record.repeat => record.next_at.is_none_or(|at| at <= now),
                On::Process { .. } => live.came || live.pidfd.as_ref().is_none_or(PidFd::has_exited),
                _ => false,
            };
            if gone && record.held.as_deref() != Some(HELD_PASSED) {
                match self.record().wait_held(&record.id, HELD_PASSED, now) {
                    Ok(Some(passed)) => broadcasts.push(wait_event(&passed, "held", None, &self.later.clock)),
                    Ok(None) => {}
                    Err(err) => {
                        store_failed(log, &err);
                        return broadcasts;
                    }
                }
            }
        }
        // Drain events emitted while held before advancing seen_seq so held waits ignore them.
        if !held.is_empty() {
            self.drain_thread_watchers();
            self.drain_machine_sources_fully();
        }
        let seq = self.waits.current_seq();
        for record in &held {
            match self.resume_goal_file(record, now) {
                Ok(Some(held)) => broadcasts.extend(self.moved_waits(&[held])),
                Ok(None) => {}
                Err(err) => {
                    store_failed(log, &err);
                    return broadcasts;
                }
            }
        }
        let result = match lift {
            WaitLift::Message => self.store.lift_waits(thread_id, now),
            WaitLift::DeferredSteer => self.store.lift_selected_waits(thread_id, now, lift),
        };
        let lifted = match result {
            Ok(lifted) => lifted,
            Err(err) => {
                store_failed(log, &err);
                return broadcasts;
            }
        };
        self.later.stopped.remove(thread_id);
        for mut record in lifted {
            if record.kind == "time" && record.repeat {
                let mut next = record.clone();
                match self.refresh_wait_schedule(&mut next, now) {
                    Ok(true) => record = next,
                    Ok(false) => {}
                    Err(err) => {
                        self.later.schedules_current = false;
                        store_failed(log, &err);
                    }
                }
            }
            if let Some(live) = self.later.live.get_mut(&record.id) {
                live.seen_seq = live.seen_seq.max(seq);
                if record.fired.is_empty() {
                    live.event_ready_at = Instant::now();
                }
            }
            broadcasts.push(wait_event(&record, "waiting", None, &self.later.clock));
        }
        broadcasts
    }

    /// Ends the waits of a deleted thread.
    pub(super) fn end_thread_waits(&mut self, thread_id: &str, log: &mut Log) -> Vec<Broadcast> {
        self.load_later_waits(log);
        self.later.stopped.remove(thread_id);
        self.later.watcher_tried.remove(thread_id);
        match self.store.delete_thread_waits(thread_id) {
            Ok(ended) => ended
                .into_iter()
                .map(|record| {
                    self.later.live.remove(&record.id);
                    self.later.pending.remove(&record.id);
                    self.later.start_retry.remove(&record.id);
                    wait_event(&record, "ended", Some("thread"), &self.later.clock)
                })
                .collect(),
            Err(err) => {
                store_failed(log, &err);
                Vec::new()
            }
        }
    }
}
