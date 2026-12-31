//! Subagent lifecycle, nested launcher tracking, and turn attribution.

use super::journal::{HelperStop, PendingStop, StoppedLaunch};
pub(super) use super::turns::SubagentUpdate;
use super::turns::{SessionTurn, Source, WorkingSubagent};
use super::wire::{
    Broadcast, Effects, RequestOutcome, STOP_UNSAVED, UNFOLLOWED_MESSAGE, error_outcome, error_reply, ok_reply,
    store_failed, subagent_event, unix_now,
};
use super::{HarnessKey, Service};
use crate::harness::{OwnTurnSource, SubagentLaunch};
use crate::log::Log;
use crate::store::{SubagentOrigin, SubagentPatch, SubagentRecord};
use crowbar_protocol::lever::{ErrorCode, SubagentControls, SubagentState};
use std::collections::HashMap;
use std::time::Instant;

impl WorkingSubagent {
    fn live_record(&self) -> SubagentRecord {
        SubagentRecord {
            parent: self.parent.clone(),
            controls: self.controls.clone(),
            id: self.subagent_id.clone(),
            title: self.title.clone(),
            state: SubagentState::Working,
            error: None,
            started: self.started,
            ended: None,
            at: None,
            seq: None,
            messages: Vec::new(),
            acts: Vec::new(),
        }
    }
}

impl HelperStop {
    pub(super) fn combine(earlier: Option<Self>, later: Option<Self>) -> Option<Self> {
        match (earlier, later) {
            (Some(Self::Thread(a)), Some(Self::Thread(b))) => Some(Self::Thread(a.min(b))),
            (Some(Self::Thread(at)), _) | (_, Some(Self::Thread(at))) => Some(Self::Thread(at)),
            (Some(Self::Individual(a)), Some(Self::Individual(b))) => Some(Self::Individual(a.min(b))),
            _ => earlier.or(later),
        }
    }

    pub(super) fn individual() -> Self {
        Self::Individual(Instant::now())
    }

    pub(super) fn asked(self) -> Instant {
        match self {
            Self::Thread(when) | Self::Individual(when) => when,
        }
    }

    pub(super) fn thread_time(self) -> Option<Instant> {
        match self {
            Self::Thread(when) => Some(when),
            Self::Individual(_) => None,
        }
    }
}

impl Service {
    pub(super) fn live_subagent_controls(&self, thread: &str, id: &str) -> Option<SubagentControls> {
        let sub = self.recorded().working_subagent(id)?;
        if sub.thread_id != thread {
            return None;
        }
        self.offered_controls(thread, id, &sub.harness_session_id, sub.stop_asked)
    }

    fn offered_controls(
        &self,
        thread: &str,
        id: &str,
        session: &str,
        stop_asked: Option<HelperStop>,
    ) -> Option<SubagentControls> {
        if stop_asked.is_some() || self.recorded().being_deleted(thread) || self.recorded().launch_pending(thread, id) {
            return None;
        }
        self.thread_harness(thread)?.subagent_controls(session)
    }

    pub(super) fn subagent_target(&self, thread: &str, id: &str, run: u64, steer: bool) -> Option<(String, u64)> {
        let controls = self.live_subagent_controls(thread, id)?;
        if controls.run != run || controls.stopping || !(if steer { controls.steer } else { controls.stop }) {
            return None;
        }
        let sub = self.recorded().working_subagent(id)?;
        Some((sub.harness_session_id.clone(), sub.turn))
    }

    pub(super) fn stop_one_subagent(&mut self, thread: &str, id: &str, run: u64, log: &mut Log) -> RequestOutcome {
        let Some((session, _)) = self.subagent_target(thread, id, run, false).filter(|(session, _)| {
            self.thread_harness_mut(thread)
                .is_some_and(|h| h.stop_subagent(session))
        }) else {
            return error_outcome(
                ErrorCode::Refused,
                "This subagent can’t be stopped individually in its current run.",
            );
        };
        self.stop_helper_commands(thread, id, HelperStop::individual());
        let mut effects = self.handle_subagent_updated(
            thread,
            &session,
            SubagentUpdate {
                title: None,
                state: None,
                error: None,
                launch: None,
            },
            log,
        );
        effects.broadcasts.extend(self.withdraw_requests(
            |w| w.thread_id == thread && w.record.subagent.as_deref() == Some(id),
            log,
        ));
        effects.broadcasts.extend(self.stop_subagent_images(thread, id));
        let saved = self.recorded().working_subagent(id).is_some_and(|sub| {
            sub.stop_saved == Some(true)
                && sub
                    .controls
                    .as_ref()
                    .is_some_and(|controls| controls.run == run && controls.stopping)
        });
        RequestOutcome {
            reply: Some(if saved {
                ok_reply()
            } else {
                error_reply(ErrorCode::StorageError, STOP_UNSAVED)
            }),
            broadcasts: effects.broadcasts,
            ..Default::default()
        }
    }

    pub(super) fn track_working_subagent(
        &mut self,
        thread_id: &str,
        recorded_turn: u64,
        harness_subagent_id: &str,
        record: &mut SubagentRecord,
        stop_asked: Option<HelperStop>,
        launch: Option<SubagentLaunch>,
    ) -> bool {
        let previous = self.recorded().working_subagent(&record.id);
        let stop_saved = match previous {
            Some(sub) => sub.stop_saved,
            None => stop_asked.map(|_| true),
        };
        let cancelled_run = previous.and_then(|sub| sub.cancelled_run);
        let stop_target = self
            .thread_harness(thread_id)
            .and_then(|h| h.subagent_controls(harness_subagent_id))
            .filter(|controls| controls.stop)
            .map(|controls| controls.run);
        let first_turn = launch.is_some()
            && previous.is_some_and(|sub| sub.controls.is_none())
            && stop_target.is_some()
            && stop_target != cancelled_run;
        let starting = previous.is_none() || first_turn;
        let stop_asked = stop_asked.or_else(|| {
            if !starting {
                return None;
            }
            if self.recorded().launch_pending(thread_id, &record.id) {
                return self
                    .recorded()
                    .held_launch_stop(thread_id, recorded_turn)
                    .map(HelperStop::Thread);
            }
            self.stop_for_new_subagent(thread_id, harness_subagent_id, recorded_turn, launch)
        });
        let cancelled = starting
            && self
                .record()
                .release_report_helper(thread_id, harness_subagent_id, recorded_turn);
        if starting && let Some(stop) = stop_asked {
            if first_turn {
                self.stop_helper_commands(thread_id, &record.id, stop);
            }
            if !cancelled {
                self.cancel_late_subagent(thread_id, &record.id, harness_subagent_id);
            }
        }
        record.controls = self.offered_controls(thread_id, &record.id, harness_subagent_id, stop_asked);
        let changed = self
            .recorded()
            .working_subagent(&record.id)
            .is_none_or(|existing| existing.title != record.title || existing.controls != record.controls);
        self.clear_idle_since(&HarnessKey::Thread(thread_id.to_string()));
        self.record().subagent_works(WorkingSubagent {
            parent: record.parent.clone(),
            controls: record.controls.clone(),
            cancelled_run: if starting && stop_asked.is_some() {
                stop_target
            } else {
                cancelled_run
            },
            thread_id: thread_id.to_string(),
            turn: recorded_turn,
            subagent_id: record.id.clone(),
            harness_session_id: harness_subagent_id.to_string(),
            title: record.title.clone(),
            started: record.started,
            stop_asked,
            stop_saved,
        });
        changed
    }

    /// Whether a newly reported subagent belongs to work the person stopped.
    pub(super) fn stop_for_new_subagent(
        &self,
        thread_id: &str,
        harness_subagent_id: &str,
        recorded_turn: u64,
        launch: Option<SubagentLaunch>,
    ) -> Option<HelperStop> {
        if let Some(Source::Stopped { turn, asked }) = self.recorded().report_helper(thread_id, harness_subagent_id)
            && turn == recorded_turn
        {
            return Some(HelperStop::Thread(asked));
        }
        if let Some(launch) = launch {
            if launch.pending.is_some() {
                return self
                    .recorded()
                    .held_launch_stop(thread_id, recorded_turn)
                    .map(HelperStop::Thread);
            }
            if let Some(asked) = launch.run.and_then(|run| self.recorded().stopped_run(thread_id, run)) {
                return Some(HelperStop::Thread(asked));
            }
            if launch.turn.is_some() {
                return self.stop_for_identified_launch(
                    thread_id,
                    harness_subagent_id,
                    recorded_turn,
                    self.launcher_session(thread_id, harness_subagent_id),
                );
            }
        }
        if self
            .thread_harness(thread_id)
            .and_then(|h| h.retired_turn_of(harness_subagent_id))
            == Some(recorded_turn)
            && self
                .recorded()
                .stopped_launch(thread_id, harness_subagent_id, recorded_turn)
        {
            return Some(HelperStop::Thread(
                self.recorded().helper_stop_time(thread_id, recorded_turn),
            ));
        }
        match self.launcher_session(thread_id, harness_subagent_id) {
            Some(session) => self
                .recorded()
                .stop_over_launcher(thread_id, session, harness_subagent_id, recorded_turn),
            None => self
                .recorded()
                .stop_over_new_subagent(thread_id, recorded_turn)
                .map(HelperStop::Thread),
        }
    }

    /// The turn that what a thread's own session says goes to. A thread that
    /// has no turn working is woken by it, when `opens` and its subagents ran
    /// in this harness or the harness says when its own turns end: the harness began a turn of its own, as OpenCode
    /// does when a subagent reports back. That turn is the thread's newest
    /// when the harness began the newest and Lever ended it as quiet;
    /// otherwise, and for a harness that ends its own, it is a new one. Each heard from keeps its turn working.
    pub(super) fn turn_for_session_update(
        &mut self,
        thread_id: &str,
        opens: bool,
        broadcasts: &mut Vec<Broadcast>,
        log: &mut Log,
    ) -> Option<u64> {
        self.turn_for_session_message(thread_id, opens, "", OwnTurnSource::Callback, broadcasts, log)
    }

    pub(super) fn turn_for_session_message(
        &mut self,
        thread: &str,
        opens: bool,
        message: &str,
        source: OwnTurnSource,
        broadcasts: &mut Vec<Broadcast>,
        log: &mut Log,
    ) -> Option<u64> {
        let SessionTurn { turn, matched, helpers } =
            self.record_session_turn(thread, opens, message, source, broadcasts, log)?;
        for run in matched {
            broadcasts.extend(
                self.identify_launch(thread, run, None, Some(turn), Default::default(), log)
                    .broadcasts,
            );
        }
        let mut helpers = helpers;
        while let Some(first) = helpers.pop_first() {
            let chain = std::iter::successors(Some(first), |(session, _)| {
                helpers.remove_entry(self.launcher_session(thread, session)?)
            })
            .collect::<Vec<_>>();
            for (session, helper) in chain.into_iter().rev() {
                let update = SubagentUpdate {
                    title: helper.title.as_deref(),
                    state: Some(helper.state),
                    error: helper.error.as_deref(),
                    launch: helper.launch.map(|launch| SubagentLaunch {
                        turn: Some(turn),
                        ..launch
                    }),
                };
                broadcasts.extend(self.handle_subagent_updated(thread, &session, update, log).broadcasts);
            }
        }
        self.restore_report_commands(thread, turn, broadcasts, log);
        Some(turn)
    }

    fn hold_report_helper(&mut self, thread: &str, session: &str, update: &SubagentUpdate<'_>, log: &mut Log) -> bool {
        let source = match self.recorded().report_helper_source(
            thread,
            session,
            update,
            self.launcher_session(thread, session),
            self.thread_harness(thread)
                .and_then(|h| h.retired_turn_of(session))
                .is_some(),
        ) {
            Ok(Some(source @ Source::Unrecorded(_))) => source,
            Ok(None) if update.state == Some(SubagentState::Working) => {
                self.record().release_finished_report_helper(thread, session);
                return false;
            }
            Ok(_) => return false,
            Err(error) => {
                store_failed(log, &error);
                return true;
            }
        };
        if self.record().keep_report_helper(thread, session, source, update)
            && let Some(harness) = self.thread_harness_mut(thread)
        {
            harness.cancel_session(session);
        }
        true
    }

    /// Ensures a subagent row exists in the store for `(thread_id, harness_subagent_id)`.
    /// If this creates or marks a working subagent for the first time, tracks it
    /// in `working_subagents` and pushes a `subagent` event to `broadcasts`.
    pub(super) fn ensure_subagent(
        &mut self,
        thread_id: &str,
        harness_subagent_id: &str,
        title: Option<&str>,
        call: Option<&str>,
        broadcasts: &mut Vec<Broadcast>,
        log: &mut Log,
    ) -> Option<(u64, SubagentRecord)> {
        if self.recorded().being_deleted(thread_id)
            || self.subagent_owned_by_other_in_instance(thread_id, harness_subagent_id)
        {
            return None;
        }
        if self.hold_report_helper(
            thread_id,
            harness_subagent_id,
            &SubagentUpdate {
                title,
                state: None,
                error: None,
                launch: None,
            },
            log,
        ) {
            return None;
        }
        let turn = self.turn_for_subagent(thread_id, harness_subagent_id)?;
        self.record().heard_of_subagent_session(thread_id, harness_subagent_id);
        let title = title.map(|value| self.redact_private(thread_id, value));
        let patch = SubagentPatch {
            thread_id,
            turn_number: turn,
            harness_session_id: harness_subagent_id,
            title: title.as_deref(),
            origin: call.map_or(SubagentOrigin::Update, SubagentOrigin::Call),
            state: None,
            error: None,
        };
        let inherited = if self
            .recorded()
            .working_subagent_of_session(thread_id, harness_subagent_id)
            .is_none()
        {
            self.stop_for_new_subagent(thread_id, harness_subagent_id, turn, None)
        } else {
            None
        };
        let saved = self.record().subagent(&patch, unix_now(), inherited.is_some());
        let (recorded_turn, mut record, _) = match saved {
            Ok(saved) => saved,
            Err(err) => {
                self.record().could_not_save(thread_id, &err, log);
                self.stop_untracked_subagent(thread_id, harness_subagent_id, turn, None);
                return None;
            }
        };
        if record.state == SubagentState::Working {
            let prev_stop = self
                .recorded()
                .working_subagent(&record.id)
                .and_then(|existing| existing.stop_asked);
            let changed = self.track_working_subagent(
                thread_id,
                recorded_turn,
                harness_subagent_id,
                &mut record,
                prev_stop.or(inherited.filter(|_| recorded_turn == turn)),
                None,
            );
            self.record().save_subagent_stop(&record.id, log);
            if changed {
                broadcasts.push(Broadcast {
                    thread_id: thread_id.to_string(),
                    message: subagent_event(thread_id, recorded_turn, &record),
                });
            }
        }
        Some((recorded_turn, record))
    }

    fn stop_for_identified_launch(
        &self,
        thread: &str,
        session: &str,
        turn: u64,
        launcher: Option<&str>,
    ) -> Option<HelperStop> {
        let record = self.recorded();
        if let Some(when) = record.stop_for_launch(thread, turn) {
            return Some(HelperStop::Thread(when));
        }
        let launcher = launcher?;
        if let Some((owner, scope)) = record.unsaved_launch_stop(thread, launcher) {
            return (owner == turn).then_some(scope);
        }
        let owner = match record.working_subagent_of_session(thread, launcher) {
            Some(parent) => parent.turn,
            None => record.subagent_turn(thread, launcher).ok()??,
        };
        if owner != turn {
            return None;
        }
        record.stop_over_launcher(thread, launcher, session, turn)
    }

    fn stops_for_launch(
        &self,
        thread: &str,
        pending: u64,
        owner: Option<u64>,
        launchers: &HashMap<String, String>,
    ) -> HashMap<String, HelperStop> {
        let record = self.recorded();
        let helpers = record.awaiting_launch(thread, pending);
        let prior = record.stopped_run(thread, pending);
        let by_session: HashMap<_, _> = helpers.iter().filter_map(|h| Some((h.current_session?, h))).collect();
        let mut children: HashMap<&str, Vec<&str>> = HashMap::new();
        let mut stops = HashMap::new();
        let mut stopped = Vec::new();
        for helper in &helpers {
            let turn = owner.unwrap_or(helper.turn);
            let launcher = helper.current_session.and_then(|session| {
                launchers
                    .get(session)
                    .map(String::as_str)
                    .or_else(|| self.launcher_session(thread, session))
            });
            let stop = if let Some(asked) = prior {
                Some(HelperStop::Thread(asked))
            } else if let Some(parent) = launcher.and_then(|session| by_session.get(session)) {
                if owner.unwrap_or(parent.turn) == turn {
                    children.entry(parent.id).or_default().push(helper.id);
                }
                record.stop_for_launch(thread, turn).map(HelperStop::Thread)
            } else if let Some(session) = helper.current_session {
                self.stop_for_identified_launch(thread, session, turn, launcher)
            } else {
                record.stop_for_launch(thread, turn).map(HelperStop::Thread)
            };
            if let Some(stop) = HelperStop::combine(helper.stop, stop) {
                stops.insert(helper.id.to_owned(), stop);
                stopped.push((helper.id, stop));
            }
        }
        while let Some((id, stop)) = stopped.pop() {
            for child in children.remove(id).into_iter().flatten() {
                if !stops.contains_key(child) {
                    stops.insert(child.to_owned(), stop);
                    stopped.push((child, stop));
                }
            }
        }
        stops
    }

    pub(super) fn identify_launch(
        &mut self,
        thread: &str,
        pending: u64,
        parent: Option<u64>,
        owner: Option<u64>,
        launchers: HashMap<String, String>,
        log: &mut Log,
    ) -> Effects {
        let stops = if parent.is_none() {
            self.stops_for_launch(thread, pending, owner, &launchers)
        } else {
            HashMap::new()
        };
        let broadcasts = match self
            .record()
            .identify_launch(thread, pending, parent, owner, |id| stops.contains_key(id))
        {
            Ok(records) => self.publish_launch(thread, records, |id| stops.get(id).copied(), log),
            Err(error) if !stops.is_empty() && stops.values().all(|stop| matches!(stop, HelperStop::Individual(_))) => {
                store_failed(log, &error);
                let mut updates = Vec::new();
                for (id, &stop) in &stops {
                    self.stop_helper_commands(thread, id, stop);
                    if let Some(sub) = self.recorded().working_subagent(id)
                        && sub.stop_asked.is_none()
                    {
                        let session = sub.harness_session_id.clone();
                        let mut live = sub.live_record();
                        self.track_working_subagent(thread, sub.turn, &session, &mut live, Some(stop), None);
                        updates.extend(self.cancel_inherited_helper(thread, id, &session, log));
                    }
                }
                self.record().retry_stop(PendingStop::SubagentLaunch(StoppedLaunch {
                    thread: thread.into(),
                    pending,
                    owner,
                    helpers: stops.into_iter().collect(),
                    launchers,
                }));
                updates
            }
            Err(error) => {
                self.record().could_not_save(thread, &error, log);
                self.request_kill_for_thread(thread, "Lever could not record which turn launched a subagent");
                Vec::new()
            }
        };
        Effects {
            broadcasts,
            ..Default::default()
        }
    }

    pub(super) fn retry_stopped_launch(
        &mut self,
        launch: &StoppedLaunch,
        log: &mut Log,
    ) -> Result<Vec<Broadcast>, String> {
        let stops = self.stops_for_launch(&launch.thread, launch.pending, launch.owner, &launch.launchers);
        let stop_for = |id: &str| HelperStop::combine(stops.get(id).copied(), launch.helpers.get(id).copied());
        let records = self
            .record()
            .identify_launch(&launch.thread, launch.pending, None, launch.owner, |id| {
                stop_for(id).is_some()
            })?;
        Ok(self.publish_launch(&launch.thread, records, stop_for, log))
    }

    fn publish_launch(
        &mut self,
        thread: &str,
        records: Vec<(String, u64, SubagentRecord)>,
        stop_for: impl Fn(&str) -> Option<HelperStop>,
        log: &mut Log,
    ) -> Vec<Broadcast> {
        let mut broadcasts = Vec::new();
        for (session, turn, mut record) in records {
            let stop = stop_for(&record.id);
            if let Some(scope) = stop {
                self.stop_helper_commands(thread, &record.id, scope);
            }
            if record.state == SubagentState::Working
                && let Some(sub) = self.recorded().working_subagent(&record.id)
            {
                let prior = sub.stop_asked;
                self.track_working_subagent(
                    thread,
                    turn,
                    &session,
                    &mut record,
                    HelperStop::combine(prior, stop),
                    None,
                );
                self.record().save_subagent_stop(&record.id, log);
                if stop.is_some() && prior.is_none() {
                    broadcasts.extend(self.cancel_inherited_helper(thread, &record.id, &session, log));
                }
            }
            broadcasts.push(Broadcast {
                thread_id: thread.into(),
                message: subagent_event(thread, turn, &record),
            });
        }
        broadcasts
    }

    fn cancel_inherited_helper(&mut self, thread: &str, id: &str, session: &str, log: &mut Log) -> Vec<Broadcast> {
        self.cancel_late_subagent(thread, id, session);
        let mut broadcasts = self.withdraw_requests(
            |w| w.thread_id == thread && w.record.subagent.as_deref() == Some(id),
            log,
        );
        broadcasts.extend(self.stop_subagent_images(thread, id));
        broadcasts
    }

    pub(super) fn handle_subagent_updated(
        &mut self,
        thread_id: &str,
        harness_subagent_id: &str,
        update: SubagentUpdate<'_>,
        log: &mut Log,
    ) -> Effects {
        if self.recorded().being_deleted(thread_id)
            || self.subagent_owned_by_other_in_instance(thread_id, harness_subagent_id)
        {
            return Effects::default();
        }
        if self.hold_report_helper(thread_id, harness_subagent_id, &update, log) {
            return Effects::default();
        }
        let SubagentUpdate {
            title,
            state,
            error,
            launch,
        } = update;
        let from_launcher = launch.is_some();
        // Snapshot prior DB state so duplicate terminal updates emit no redundant broadcast.
        let before = self
            .recorded()
            .subagent_summary(thread_id, harness_subagent_id)
            .ok()
            .flatten();
        if from_launcher
            && state.is_none()
            && before
                .as_ref()
                .is_some_and(|prior| prior.state != SubagentState::Working)
        {
            return Effects::default();
        }
        let origin = if let Some(pending) = launch.and_then(|l| l.pending) {
            SubagentOrigin::Pending(pending)
        } else if from_launcher && (state.is_some() || before.is_none()) {
            SubagentOrigin::Launch
        } else {
            SubagentOrigin::Update
        };
        self.record().heard_of_subagent_session(thread_id, harness_subagent_id);
        let (state, error) = if launch.is_some_and(|launch| launch.unfollowed)
            && before.is_some()
            && state == Some(SubagentState::Working)
        {
            self.record().thread_had_subagent(thread_id);
            (Some(SubagentState::Failed), Some(UNFOLLOWED_MESSAGE))
        } else {
            (state, error)
        };
        let Some(turn) = launch
            .and_then(|launch| launch.turn)
            .or_else(|| {
                launch.filter(|launch| launch.run.is_none())?.pending?;
                self.recorded()
                    .subagent_turn(thread_id, harness_subagent_id)
                    .ok()
                    .flatten()
            })
            .or_else(|| self.turn_for_subagent(thread_id, harness_subagent_id))
        else {
            return Effects::default();
        };
        let existing_id = self
            .recorded()
            .working_subagent_of_session(thread_id, harness_subagent_id)
            .map(|s| s.subagent_id.clone());
        // Known subagents keep their own stop_asked so a later turn's Stop does not catch older subagents.
        let stop_asked = match existing_id
            .as_deref()
            .and_then(|id| self.recorded().working_subagent(id))
        {
            Some(sub) => sub.stop_asked,
            None => self.stop_for_new_subagent(thread_id, harness_subagent_id, turn, launch),
        };
        let effective_state = match state {
            Some(SubagentState::Interrupted)
                if stop_asked.is_some()
                    || existing_id
                        .as_deref()
                        .is_some_and(|id| self.recorded().subagent_stop_asked(id))
                    || before
                        .as_ref()
                        .is_some_and(|prior| prior.state == SubagentState::Stopped) =>
            {
                Some(SubagentState::Stopped)
            }
            other => other,
        };
        let now = unix_now();
        let title = title.map(|value| self.redact_private(thread_id, value));
        let error = error.map(|value| self.redact_private(thread_id, value));
        let parent = match (origin, &effective_state) {
            (SubagentOrigin::Launch, None | Some(SubagentState::Working)) => self
                .launcher_session(thread_id, harness_subagent_id)
                .and_then(|session| {
                    let record = self.recorded();
                    if let Some(parent) = record.working_subagent_of_session(thread_id, session) {
                        let owner = record
                            .unsaved_launch_stop(thread_id, session)
                            .map_or(parent.turn, |(owner, _)| owner);
                        return (owner == turn).then(|| parent.subagent_id.clone());
                    }
                    if launch?.turn.is_some() {
                        return None;
                    }
                    record
                        .launched_subagent(thread_id, session, turn, None)
                        .map(|(_, id)| id)
                }),
            _ => None,
        };
        let origin = parent.as_deref().map_or(origin, SubagentOrigin::Nested);
        let patch = SubagentPatch {
            thread_id,
            turn_number: turn,
            harness_session_id: harness_subagent_id,
            title: title.as_deref(),
            origin,
            state: effective_state.clone(),
            error: error.as_deref(),
        };
        let mut broadcasts = Vec::new();
        let inherited = existing_id.is_none() && stop_asked.is_some();
        let saved = self.record().subagent(&patch, now, inherited).or_else(|err| {
            let Some(active) = existing_id
                .as_deref()
                .and_then(|id| self.recorded().working_subagent(id))
                .filter(|_| effective_state.is_none() && launch.is_none())
            else {
                return Err(err);
            };
            let live = (active.turn, active.live_record(), false);
            self.record().could_not_save(thread_id, &err, log);
            Ok(live)
        });
        let (recorded_turn, mut record, ended_unsaved) = match saved {
            Ok(saved) => saved,
            Err(err) => {
                self.record().could_not_save(thread_id, &err, log);
                let terminal = effective_state.filter(|state| {
                    matches!(
                        state,
                        SubagentState::Done
                            | SubagentState::Stopped
                            | SubagentState::Interrupted
                            | SubagentState::Failed
                    )
                });
                if existing_id.is_none() {
                    if terminal.is_none() {
                        self.stop_untracked_subagent(thread_id, harness_subagent_id, turn, launch);
                    } else if let Some(source @ Source::Stopped { turn: owner, .. }) =
                        self.recorded().report_helper(thread_id, harness_subagent_id)
                        && owner == turn
                    {
                        self.record().keep_report_helper(
                            thread_id,
                            harness_subagent_id,
                            source,
                            &SubagentUpdate {
                                title: title.as_deref(),
                                state: terminal.clone(),
                                error: error.as_deref(),
                                launch,
                            },
                        );
                        self.work_beside_a_turn_ended(thread_id);
                    }
                }
                // Release terminal subagents and queue their ending in journal on store error so the thread never wedges.
                if let Some(terminal) = terminal
                    && let Some(sub_id) = existing_id
                    && let Some(active) = self.record().subagent_let_go(&sub_id)
                {
                    let err_owned = error.as_deref().map(str::to_string);
                    self.record().keep_subagent_end(
                        &active.thread_id,
                        &active.subagent_id,
                        terminal.clone(),
                        err_owned.clone(),
                    );
                    broadcasts.extend(self.withdraw_requests(
                        |w| {
                            w.thread_id == thread_id
                                && w.record.subagent.as_deref() == Some(active.subagent_id.as_str())
                        },
                        log,
                    ));
                    broadcasts.extend(self.stop_subagent_images(thread_id, &active.subagent_id));
                    let synthetic = SubagentRecord {
                        parent: active.parent,
                        controls: None,
                        id: active.subagent_id,
                        title: title
                            .as_deref()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_string)
                            .unwrap_or(active.title),
                        state: terminal,
                        error: err_owned,
                        started: active.started,
                        ended: Some(now),
                        at: None,
                        seq: None,
                        messages: Vec::new(),
                        acts: Vec::new(),
                    };
                    broadcasts.push(Broadcast {
                        thread_id: thread_id.to_string(),
                        message: subagent_event(thread_id, active.turn, &synthetic),
                    });
                    self.finish_foreground_commands(thread_id, active.turn, Some(&synthetic.id));
                    self.work_beside_a_turn_ended(thread_id);
                }
                return Effects {
                    broadcasts,
                    replies: Vec::new(),
                };
            }
        };
        let tracked_changed = if record.state == SubagentState::Working {
            let changed = self.track_working_subagent(
                thread_id,
                recorded_turn,
                harness_subagent_id,
                &mut record,
                stop_asked.filter(|_| !inherited || recorded_turn == turn),
                launch,
            );
            self.record().save_subagent_stop(&record.id, log);
            changed
        } else {
            self.record()
                .release_report_helper(thread_id, harness_subagent_id, recorded_turn);
            let launcher = if launch.is_none() {
                self.launcher_session(thread_id, harness_subagent_id).map(str::to_owned)
            } else {
                None
            };
            let was_working =
                self.record()
                    .subagent_stopped_working(&patch, recorded_turn, &record, stop_asked, launcher.as_deref());
            broadcasts.extend(
                self.record()
                    .flush_subagent_text(thread_id, recorded_turn, &record.id, None, log),
            );
            broadcasts.extend(self.withdraw_requests(
                |w| w.thread_id == thread_id && w.record.subagent.as_deref() == Some(record.id.as_str()),
                log,
            ));
            broadcasts.extend(self.stop_subagent_images(thread_id, &record.id));
            if was_working {
                self.finish_foreground_commands(thread_id, recorded_turn, Some(&record.id));
                self.work_beside_a_turn_ended(thread_id);
            }
            was_working
        };
        if let Some(run) = launch.and_then(|launch| launch.run) {
            self.record()
                .remember_launch(thread_id, harness_subagent_id, &record.id, run);
        }
        let unchanged = before.is_some_and(|prior| {
            prior.id == record.id
                && prior.title == record.title
                && (ended_unsaved || prior.state == record.state && prior.error == record.error)
        });
        if tracked_changed || !unchanged {
            broadcasts.push(Broadcast {
                thread_id: thread_id.to_string(),
                message: subagent_event(thread_id, recorded_turn, &record),
            });
        }
        Effects {
            broadcasts,
            replies: Vec::new(),
        }
    }

    /// A subagent Lever could not record, and so does not follow, that belongs
    /// to work the person stopped: with nothing to stop it by, the harness is
    /// stopped.
    fn stop_untracked_subagent(
        &mut self,
        thread_id: &str,
        harness_subagent_id: &str,
        turn: u64,
        launch: Option<SubagentLaunch>,
    ) {
        let tracked = self
            .recorded()
            .working_subagent_of_session(thread_id, harness_subagent_id)
            .is_some();
        if tracked
            || self
                .recorded()
                .report_helper(thread_id, harness_subagent_id)
                .and_then(Source::turn)
                == Some(turn)
        {
            return;
        }
        match self.stop_for_new_subagent(thread_id, harness_subagent_id, turn, launch) {
            Some(HelperStop::Thread(_)) => self.request_kill_for_thread(
                thread_id,
                "a subagent went on under a Stop, and Lever could not record it",
            ),
            Some(HelperStop::Individual(_)) => {
                if let Some(harness) = self.thread_harness_mut(thread_id) {
                    harness.cancel_session(harness_subagent_id);
                }
            }
            None => {}
        }
    }

    fn launcher_session(&self, thread_id: &str, harness_subagent_id: &str) -> Option<&str> {
        self.thread_harness(thread_id)?.launcher_of(harness_subagent_id)
    }

    /// The turn a subagent's update belongs to: a nested subagent's is the
    /// turn of the subagent that launched it (whether still working or already
    /// recorded in SQLite), a delayed direct subagent from a retired pre-move
    /// session keeps that session's turn, and otherwise the thread's current or
    /// latest turn.
    pub(super) fn turn_for_subagent(&self, thread_id: &str, harness_subagent_id: &str) -> Option<u64> {
        self.recorded()
            .working_subagent_of_session(thread_id, harness_subagent_id)
            .map(|s| s.turn)
            .or_else(|| self.recorded().report_helper(thread_id, harness_subagent_id)?.turn())
            .or_else(|| {
                let launcher = self.launcher_session(thread_id, harness_subagent_id)?;
                let record = self.recorded();
                record
                    .report_helper(thread_id, launcher)
                    .and_then(Source::turn)
                    .or_else(|| record.unsaved_launch_stop(thread_id, launcher).map(|(owner, _)| owner))
                    .or_else(|| record.working_subagent_of_session(thread_id, launcher).map(|s| s.turn))
                    .or_else(|| record.subagent_turn(thread_id, launcher).ok().flatten())
            })
            .or_else(|| {
                self.thread_harness(thread_id)
                    .and_then(|h| h.retired_turn_of(harness_subagent_id))
            })
            .or_else(|| self.recorded().session_turn(thread_id))
            .or_else(|| self.turn_for_update(thread_id))
    }
}
