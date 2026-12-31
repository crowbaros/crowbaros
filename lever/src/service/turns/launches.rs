use super::ReportHelper;
use crate::harness::{LaunchEvent, LaunchSender, OwnTurnSource};
use crate::service::command_process::{ReportOpening, ReportedProcess};
use crowbar_protocol::lever::{ActState, SubagentState};
use std::collections::{HashMap, HashSet};
use std::time::Instant;

#[derive(Default)]
pub(super) struct SessionLaunches {
    pub(super) root: Option<u64>,
    calls: HashMap<u64, Option<Source>>,
    runs: HashMap<u64, Source>,
    candidates: HashMap<u64, Vec<Candidate>>,
    stopped: HashMap<u64, LaunchStop>,
    stopped_commands_before: Vec<(u64, Instant)>,
    pub(super) helpers: HashMap<String, ReportHelper>,
    commands: HashMap<ReportCall, ReportCommand>,
    pub(super) unresolved: HashMap<String, Option<Source>>,
    deferred_processes: HashMap<ReportCall, ReportedProcess>,
    pub(super) parent_stop: Option<ParentStop>,
}

#[derive(Default)]
pub(super) struct RecoveredCommand {
    pub(super) cancelled: bool,
    pub(super) opening: Option<ReportOpening>,
    pub(super) process: Option<ReportedProcess>,
}

#[derive(Clone, Copy)]
struct ReportCommand {
    source: Source,
    state: ReportCommandState,
    opening: Option<ReportOpening>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ReportCommandState {
    Foreground,
    Background,
    Stopping,
}

#[derive(PartialEq, Eq, Hash)]
struct ReportCall {
    helper: Option<String>,
    call: String,
}

impl ReportCall {
    fn new(helper: Option<&str>, call: &str) -> Self {
        Self {
            helper: helper.map(str::to_owned),
            call: call.into(),
        }
    }
}

#[derive(Clone, Copy)]
enum LaunchStop {
    Requested(Instant),
    HeldReport(Instant),
}

impl LaunchStop {
    fn asked(self) -> Instant {
        match self {
            Self::Requested(when) | Self::HeldReport(when) => when,
        }
    }
}

pub(super) struct ParentStop {
    pub(super) session: String,
    pub(super) whole_thread: bool,
    pub(super) unrecorded: Option<UnrecordedReport>,
}

#[derive(Clone)]
pub(super) struct UnrecordedReport {
    pub(super) asked: Instant,
    pub(super) source: OwnTurnSource,
    pub(super) activity: ReportActivity,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ReportActivity {
    AwaitingEnd,
    Continued,
    Silent,
}

#[derive(Clone, Copy)]
struct Candidate {
    call: Option<u64>,
    sender: Option<Source>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::service) enum Source {
    Known(u64),
    Unrecorded(Instant),
    Stopped { turn: u64, asked: Instant },
    Pending { display: u64, run: u64 },
}

impl Source {
    pub(in crate::service) fn turn(self) -> Option<u64> {
        match self {
            Self::Known(turn) | Self::Stopped { turn, .. } | Self::Pending { display: turn, .. } => Some(turn),
            Self::Unrecorded(_) => None,
        }
    }

    pub(in crate::service) fn pending(self) -> Option<u64> {
        match self {
            Self::Known(_) | Self::Stopped { .. } | Self::Unrecorded(_) => None,
            Self::Pending { run, .. } => Some(run),
        }
    }

    pub(in crate::service) fn stopped(self) -> Option<Instant> {
        match self {
            Self::Stopped { asked, .. } | Self::Unrecorded(asked) => Some(asked),
            _ => None,
        }
    }
}

impl SessionLaunches {
    pub(super) fn reopen(&mut self, turn: u64) -> bool {
        self.parent_stop = None;
        let Some(asked) = self.stopped.remove(&turn).map(LaunchStop::asked) else {
            return false;
        };
        self.replace_source(Source::Known(turn), Source::Stopped { turn, asked });
        true
    }

    pub(super) fn unrecorded(&self) -> Option<Instant> {
        Some(self.parent_stop.as_ref()?.unrecorded.as_ref()?.asked)
    }

    pub(super) fn report_owns_session(&self, mut pending: impl Iterator<Item = u64>) -> bool {
        let Some(stop) = &self.parent_stop else {
            return false;
        };
        let Some(report) = &stop.unrecorded else {
            return false;
        };
        let owner = Source::Unrecorded(report.asked);
        stop.whole_thread
            || report.activity != ReportActivity::Silent
            || self
                .helpers
                .values()
                .any(|helper| helper.source == owner && helper.state == SubagentState::Working)
            || self.commands.values().any(|command| command.source == owner)
            || self
                .calls
                .values()
                .any(|&sender| self.sender_source(sender) == Some(owner))
            || pending.any(|run| self.owner(run) == Some(owner))
    }

    pub(super) fn unrecorded_work(&self) -> impl Iterator<Item = Instant> {
        self.helpers
            .values()
            .filter(|helper| helper.state == SubagentState::Working)
            .map(|helper| &helper.source)
            .chain(
                self.commands
                    .values()
                    .filter_map(|command| (command.state != ReportCommandState::Foreground).then_some(&command.source)),
            )
            .filter_map(|source| source.stopped())
    }

    pub(super) fn report_command(&self, helper: Option<&str>, call: &str) -> Option<Source> {
        if self.commands.is_empty() {
            return None;
        }
        self.commands
            .get(&ReportCall::new(helper, call))
            .map(|command| command.source)
    }

    pub(super) fn background_commands(&self, turn: u64) -> Vec<(Option<String>, String)> {
        self.commands
            .iter()
            .filter(|(_, command)| {
                command.source.turn() == Some(turn) && command.state != ReportCommandState::Foreground
            })
            .map(|(key, _)| (key.helper.clone(), key.call.clone()))
            .collect()
    }

    pub(super) fn open_report_command(
        &mut self,
        helper: Option<&str>,
        call: &str,
        source: Source,
        opening: Option<ReportOpening>,
    ) {
        self.commands
            .entry(ReportCall::new(helper, call))
            .or_insert(ReportCommand {
                source,
                state: ReportCommandState::Foreground,
                opening,
            });
    }

    pub(super) fn pending_command(
        &mut self,
        helper: Option<&str>,
        call: &str,
        turn: Option<u64>,
    ) -> Option<&mut ReportOpening> {
        if self.commands.is_empty() {
            return None;
        }
        let held = self.unrecorded().map(Source::Unrecorded);
        let command = self.commands.get_mut(&ReportCall::new(helper, call))?;
        if command.source.turn() != turn || turn.is_none() && Some(command.source) != held {
            return None;
        }
        command.opening.as_mut().filter(|opening| opening.command.is_none())
    }

    pub(super) fn stop_report_command(
        &mut self,
        helper: Option<&str>,
        call: &str,
        source: Source,
        state: Option<&ActState>,
        can_stop: bool,
    ) -> bool {
        let key = ReportCall::new(helper, call);
        if matches!(state, Some(ActState::Stopped | ActState::Done | ActState::Failed)) {
            self.commands.remove(&key);
            self.deferred_processes.remove(&key);
            return false;
        }
        let command = self.commands.entry(key).or_insert(ReportCommand {
            source,
            state: ReportCommandState::Foreground,
            opening: None,
        });
        if state != Some(&ActState::Background) || command.state == ReportCommandState::Stopping {
            return false;
        }
        command.state = if can_stop {
            ReportCommandState::Stopping
        } else {
            ReportCommandState::Background
        };
        can_stop
    }

    pub(super) fn defer_process(&mut self, helper: Option<&str>, call: &str, pid: u32) -> Option<&mut ReportedProcess> {
        let key = ReportCall::new(helper, call);
        let command = self.commands.get(&key);
        if command.is_none() && (helper.is_some() || !self.unresolved.contains_key(call)) {
            return None;
        }
        let opening = command
            .filter(|command| {
                command.source.turn().is_some() || Some(command.source) == self.unrecorded().map(Source::Unrecorded)
            })
            .and_then(|command| command.opening);
        Some(
            self.deferred_processes
                .entry(key)
                .or_insert_with(|| ReportedProcess::new(pid, opening)),
        )
    }

    pub(super) fn clear_deferred_background(&mut self, call: &str) {
        self.unresolved.remove(call);
        if !self.deferred_processes.is_empty() {
            self.deferred_processes.remove(&ReportCall::new(None, call));
        }
    }

    pub(super) fn recover_command(
        &mut self,
        helper: Option<&str>,
        call: &str,
        turn: u64,
        state: &ActState,
    ) -> RecoveredCommand {
        if helper.is_none() && *state == ActState::Background {
            self.unresolved.remove(call);
        }
        if self.commands.is_empty() && self.deferred_processes.is_empty() {
            return RecoveredCommand::default();
        }
        let key = ReportCall::new(helper, call);
        let previous = self.commands.get(&key).copied();
        let belongs = previous.is_none_or(|command| command.source.turn() == Some(turn));
        if !belongs || matches!(state, ActState::Done | ActState::Failed | ActState::Stopped) {
            self.commands.remove(&key);
            self.deferred_processes.remove(&key);
            return RecoveredCommand::default();
        }
        if *state != ActState::Background {
            return RecoveredCommand::default();
        }
        self.commands.remove(&key);
        RecoveredCommand {
            cancelled: previous.is_some_and(|command| command.state == ReportCommandState::Stopping),
            opening: previous.and_then(|command| command.opening),
            process: self.deferred_processes.remove(&key),
        }
    }

    pub(super) fn end_report(&mut self) {
        if let Some(asked) = self.unrecorded() {
            self.commands.retain(|call, command| {
                call.helper.is_some()
                    || command.state != ReportCommandState::Foreground
                    || command.source != Source::Unrecorded(asked)
            });
            self.deferred_processes.retain(|call, _| {
                call.helper.is_some()
                    || self.commands.get(call).is_some_and(|command| {
                        command.state != ReportCommandState::Foreground || command.source != Source::Unrecorded(asked)
                    })
            });
            self.parent_stop = None;
        }
    }

    pub(super) fn finish_helper_commands(&mut self, session: &str, owner: Source) {
        self.commands.retain(|key, command| {
            key.helper.as_deref() != Some(session)
                || command.source != owner
                || command.state != ReportCommandState::Foreground
        });
    }

    pub(super) fn release_report_helper(&mut self, session: &str, turn: u64) -> bool {
        let Some(helper) = self.helpers.remove(session) else {
            return false;
        };
        if helper.source.turn() != Some(turn) {
            self.finish_helper_commands(session, helper.source);
            return false;
        }
        helper.state == SubagentState::Working
    }

    pub(super) fn record_report(&mut self, turn: u64, asked: Instant) {
        self.root = Some(turn);
        self.stop_held_report(turn, asked);
        self.replace_source(Source::Unrecorded(asked), Source::Known(turn));
        for source in self
            .helpers
            .values_mut()
            .map(|helper| &mut helper.source)
            .chain(self.commands.values_mut().map(|command| &mut command.source))
            .chain(self.unresolved.values_mut().flatten())
        {
            if *source == Source::Unrecorded(asked) {
                *source = Source::Stopped { turn, asked };
            }
        }
    }

    fn replace_source(&mut self, old: Source, new: Source) {
        for source in self
            .calls
            .values_mut()
            .flatten()
            .chain(
                self.candidates
                    .values_mut()
                    .flatten()
                    .filter_map(|candidate| candidate.sender.as_mut()),
            )
            .chain(self.runs.values_mut())
        {
            if *source == old {
                *source = new;
            }
        }
    }

    pub(super) fn knows_turn(&self, turn: u64) -> bool {
        self.root == Some(turn)
            || self.stopped.contains_key(&turn)
            || self
                .calls
                .values()
                .flatten()
                .chain(self.runs.values())
                .chain(
                    self.candidates
                        .values()
                        .flatten()
                        .filter_map(|candidate| candidate.sender.as_ref()),
                )
                .any(|source| source.pending().is_none() && source.turn() == Some(turn))
    }

    pub(super) fn stop_time(&self, turn: u64) -> Option<Instant> {
        self.stopped.get(&turn).copied().map(LaunchStop::asked)
    }

    pub(super) fn stop_earlier_commands(&mut self, asked: Instant) {
        if let Some(turn) = self.root
            && self
                .stopped_commands_before
                .last()
                .is_none_or(|&(before, _)| turn > before)
        {
            self.stopped_commands_before.push((turn, asked));
        }
    }

    pub(super) fn command_stop_time(&self, turn: u64) -> Option<Instant> {
        let stops = &self.stopped_commands_before;
        let first = stops.partition_point(|&(before, _)| before <= turn);
        self.stop_time(turn)
            .into_iter()
            .chain(stops.get(first).map(|&(_, asked)| asked))
            .min()
    }

    pub(super) fn stop_held_report(&mut self, turn: u64, now: Instant) {
        self.stopped.entry(turn).or_insert(LaunchStop::HeldReport(now));
    }

    pub(super) fn is_report_stop(&self, turn: u64, asked: Instant) -> bool {
        matches!(self.stopped.get(&turn), Some(LaunchStop::HeldReport(when)) if *when == asked)
    }

    pub(super) fn stop(&mut self, turn: Option<u64>, now: Instant) {
        if let Some(turn) = turn {
            self.stopped.entry(turn).or_insert(LaunchStop::Requested(now));
            return;
        }
        let owners = self
            .calls
            .values()
            .flatten()
            .chain(
                self.candidates
                    .values()
                    .flatten()
                    .filter_map(|candidate| candidate.sender.as_ref()),
            )
            .chain(self.runs.values())
            .filter_map(|source| match source {
                Source::Known(turn) => Some(*turn),
                _ => None,
            });
        for turn in self.root.into_iter().chain(owners) {
            self.stopped.entry(turn).or_insert(LaunchStop::Requested(now));
        }
    }

    pub(super) fn source(&self, call: u64) -> Option<Source> {
        self.sender_source(*self.calls.get(&call)?)
    }

    fn sender_source(&self, sender: Option<Source>) -> Option<Source> {
        match sender? {
            Source::Pending { run, .. } => self.owner(run),
            source => Some(source),
        }
    }

    pub(super) fn owner(&self, mut run: u64) -> Option<Source> {
        loop {
            let source = self.runs.get(&run).copied()?;
            match source {
                Source::Pending { run: parent, .. } if parent < run => run = parent,
                _ => return Some(source),
            }
        }
    }

    pub(super) fn all_senders(&self, run: u64, mut allowed: impl FnMut(u64) -> bool) -> bool {
        let mut todo = vec![run];
        let mut seen = HashSet::new();
        while let Some(run) = todo.pop() {
            if !seen.insert(run) {
                continue;
            }
            let Some(calls) = self
                .candidates
                .get(&run)
                .filter(|calls| calls.iter().any(|candidate| candidate.call.is_some()))
            else {
                return false;
            };
            for candidate in calls {
                match self.sender_source(candidate.sender) {
                    Some(Source::Known(turn)) if !self.stopped.contains_key(&turn) && allowed(turn) => {}
                    Some(Source::Pending { run, .. }) => todo.push(run),
                    _ => return false,
                }
            }
        }
        true
    }

    fn start(&mut self, run: u64, calls: Vec<u64>) {
        if self.runs.contains_key(&run) {
            return;
        }
        let latest = calls.iter().max().and_then(|call| self.source(*call));
        let source = if let Some(source) = latest
            && calls.iter().all(|call| *call < run && self.source(*call) == latest)
        {
            source
        } else if let Some(display) = latest.and_then(Source::turn).or(self.root) {
            self.candidates.insert(
                run,
                calls
                    .into_iter()
                    .filter(|call| *call < run)
                    .filter_map(|id| {
                        Some(Candidate {
                            call: Some(id),
                            sender: *self.calls.get(&id)?,
                        })
                    })
                    .collect(),
            );
            Source::Pending { display, run }
        } else {
            return;
        };
        self.runs.insert(run, source);
    }

    fn close_matches(&mut self, run: u64) {
        if let Some(candidates) = self.candidates.get_mut(&run) {
            for candidate in candidates {
                candidate.call = None;
            }
        }
    }

    pub(super) fn observe(&mut self, event: LaunchEvent) -> Vec<(u64, Source)> {
        let finished = matches!(event, LaunchEvent::Finished { .. });
        let mut owners: Vec<_> = self.apply(event).into_iter().collect();
        if owners.is_empty() && !finished {
            return owners;
        }
        let mut pending: Vec<_> = self.candidates.keys().copied().collect();
        pending.sort_unstable();
        for run in pending {
            let candidates = &self.candidates[&run];
            if candidates.len() < 2 {
                continue;
            }
            let Some(source @ (Source::Known(_) | Source::Stopped { .. } | Source::Unrecorded(_))) =
                self.sender_source(candidates[0].sender)
            else {
                continue;
            };
            if candidates[1..]
                .iter()
                .all(|candidate| self.sender_source(candidate.sender) == Some(source))
            {
                self.candidates.remove(&run);
                self.runs.insert(run, source);
                owners.push((run, source));
            }
        }
        owners
    }

    fn apply(&mut self, event: LaunchEvent) -> Option<(u64, Source)> {
        match event {
            LaunchEvent::Sent { call, sender } => {
                let source = match sender {
                    LaunchSender::Session => self
                        .unrecorded()
                        .map(Source::Unrecorded)
                        .or_else(|| self.root.map(Source::Known)),
                    LaunchSender::Turn(turn) => Some(Source::Known(turn)),
                    LaunchSender::Helper(parent) if parent < call => self.owner(parent),
                    _ => None,
                };
                self.calls.entry(call).or_insert(source);
            }
            LaunchEvent::Started { run, calls } => self.start(run, calls),
            LaunchEvent::Matched { run, call } => {
                if !self
                    .candidates
                    .get(&run)?
                    .iter()
                    .any(|candidate| candidate.call == Some(call))
                {
                    return None;
                }
                let source = self.source(call)?;
                self.candidates.remove(&run);
                self.runs.insert(run, source);
                return Some((run, source));
            }
            LaunchEvent::UncertainFailure { run, call } => {
                for candidate in self.candidates.get_mut(&run)? {
                    if candidate.call == Some(call) {
                        candidate.call = None;
                    }
                }
            }
            LaunchEvent::Unresolved { run } => self.close_matches(run),
            LaunchEvent::Finished { call, unresolved } => {
                self.calls.remove(&call);
                for run in unresolved {
                    self.close_matches(run);
                }
                self.candidates.retain(|_, calls| {
                    calls.retain(|candidate| candidate.call != Some(call));
                    !calls.is_empty()
                });
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use LaunchEvent::{Finished, Matched, Sent, Started};

    #[test]
    fn an_unrecorded_report_owns_its_session_calls_across_recording_and_matching() {
        for winner in [1, 2] {
            let mut launches = SessionLaunches {
                root: Some(7),
                ..Default::default()
            };
            let asked = Instant::now();
            launches.observe(Sent {
                call: 1,
                sender: LaunchSender::Session,
            });
            launches.parent_stop = Some(ParentStop {
                session: "parent".into(),
                whole_thread: false,
                unrecorded: Some(UnrecordedReport {
                    asked,
                    activity: ReportActivity::AwaitingEnd,
                    source: OwnTurnSource::Callback,
                }),
            });
            launches.observe(Sent {
                call: 2,
                sender: LaunchSender::Session,
            });
            launches.observe(Started { run: 3, calls: vec![2] });
            launches.observe(Started {
                run: 4,
                calls: vec![1, 2],
            });
            launches.observe(Sent {
                call: 5,
                sender: LaunchSender::Helper(4),
            });
            launches.observe(Started { run: 6, calls: vec![5] });
            assert_eq!(launches.owner(3), Some(Source::Unrecorded(asked)));
            assert!(!launches.all_senders(4, |_| true));
            launches.parent_stop = None;
            launches.record_report(9, asked);
            launches.observe(Sent {
                call: 7,
                sender: LaunchSender::Session,
            });
            launches.observe(Started {
                run: 8,
                calls: vec![2, 7],
            });
            launches.observe(Matched { run: 4, call: winner });
            for run in [3, 8] {
                assert_eq!(launches.owner(run), Some(Source::Known(9)));
            }
            for run in [4, 6] {
                assert_eq!(
                    launches.owner(run),
                    Some(Source::Known(if winner == 1 { 7 } else { 9 }))
                );
            }
            assert_eq!(launches.stop_time(7), None);
            assert_eq!(launches.stop_time(9), Some(asked));
        }
    }

    #[test]
    fn a_reopened_turn_preserves_the_prior_senders_deadline_through_an_uncertain_launch() {
        for winner in [1, 2] {
            let mut launches = SessionLaunches {
                root: Some(7),
                ..Default::default()
            };
            let first = Instant::now();
            launches.observe(Sent {
                call: 1,
                sender: LaunchSender::Session,
            });
            launches.stop(None, first);
            assert!(launches.reopen(7));
            launches.observe(Sent {
                call: 2,
                sender: LaunchSender::Session,
            });
            launches.observe(Started {
                run: 3,
                calls: vec![1, 2],
            });
            launches.observe(Sent {
                call: 4,
                sender: LaunchSender::Helper(3),
            });
            launches.observe(Started { run: 5, calls: vec![4] });
            assert!(!launches.all_senders(3, |_| true));
            assert_eq!(launches.owner(5).unwrap().pending(), Some(3));
            launches.observe(Matched { run: 3, call: winner });
            let second = first + std::time::Duration::from_secs(1);
            launches.stop(None, second);
            assert!(launches.reopen(7));
            let expected = if winner == 1 { first } else { second };
            for run in [3, 5] {
                let owner = launches.owner(run).unwrap();
                assert_eq!(owner.turn(), Some(7));
                assert_eq!(owner.stopped(), Some(expected));
            }
        }
    }

    #[test]
    fn goal_shutdown_the_first_confirmed_candidate_owns_a_run_and_its_descendants() {
        for first in [1, 2] {
            for winner in [1, 2] {
                for child_first in [false, true] {
                    let mut launches = SessionLaunches::default();
                    for call in [1, 2] {
                        launches.root = Some(call);
                        launches.apply(Sent {
                            call,
                            sender: LaunchSender::Session,
                        });
                    }
                    launches.root = Some(3);
                    launches.apply(Sent {
                        call: 3,
                        sender: LaunchSender::Session,
                    });
                    launches.apply(Started {
                        run: 4,
                        calls: vec![first, 3 - first],
                    });
                    launches.apply(Sent {
                        call: 5,
                        sender: LaunchSender::Helper(4),
                    });
                    launches.apply(Started {
                        run: 6,
                        calls: vec![5, 3],
                    });
                    launches.apply(Sent {
                        call: 7,
                        sender: LaunchSender::Helper(6),
                    });
                    launches.apply(Started { run: 8, calls: vec![7] });
                    for (run, call) in [(4, 3), (4, 5), (6, 1), (6, 7), (8, 3)] {
                        assert_eq!(launches.apply(Matched { run, call }), None);
                    }
                    for run in [4, 6, 8] {
                        assert!(launches.owner(run).unwrap().pending().is_some());
                    }
                    let parent = Matched { run: 4, call: winner };
                    let child = Matched { run: 6, call: 5 };
                    let links = if child_first { [child, parent] } else { [parent, child] };
                    for event in links {
                        assert!(launches.apply(event).is_some());
                    }
                    for (run, call) in [(4, 3 - winner), (6, 3)] {
                        assert_eq!(launches.apply(Matched { run, call }), None);
                    }
                    launches.apply(Started {
                        run: 9,
                        calls: vec![3 - winner],
                    });
                    for call in [1, 2, 3, 5, 7] {
                        launches.apply(Finished {
                            call,
                            unresolved: Vec::new(),
                        });
                    }
                    for run in [4, 6, 8, 9] {
                        let wanted = if run == 9 { 3 - winner } else { winner };
                        assert_eq!(launches.owner(run), Some(Source::Known(wanted)));
                    }
                }
            }
        }
    }

    #[test]
    fn goal_shutdown_a_pending_permission_respects_stops_before_and_after_the_run_begins() {
        for scope in [None, Some(1), Some(2), Some(3)] {
            for cut in 0..=3 {
                let mut launches = SessionLaunches {
                    root: Some(1),
                    ..Default::default()
                };
                let events = [
                    Sent {
                        call: 1,
                        sender: LaunchSender::Session,
                    },
                    Sent {
                        call: 2,
                        sender: LaunchSender::Turn(2),
                    },
                    Started {
                        run: 3,
                        calls: vec![1, 2],
                    },
                ];
                let (before, after) = events.split_at(cut);
                for event in before {
                    launches.apply(event.clone());
                }
                launches.stop(scope, Instant::now());
                for event in after {
                    launches.apply(event.clone());
                }
                let caught_first = scope.is_none_or(|turn| turn == 1);
                let caught_second = scope == Some(2) || (scope.is_none() && cut >= 2);
                assert_eq!(
                    launches.all_senders(3, |_| true),
                    !caught_first && !caught_second,
                    "{scope:?} {cut}"
                );
                launches.apply(Finished {
                    call: 1,
                    unresolved: Vec::new(),
                });
                assert_eq!(launches.all_senders(3, |_| true), !caught_second, "{scope:?} {cut}");
                launches.root = Some(4);
                launches.apply(Sent {
                    call: 5,
                    sender: LaunchSender::Session,
                });
                launches.apply(Started { run: 6, calls: vec![5] });
                assert_eq!(launches.owner(6), Some(Source::Known(4)));
                assert!(!launches.stopped.contains_key(&4));
            }
        }
    }

    #[test]
    fn goal_shutdown_only_agreement_on_a_turn_can_confirm_descendants_without_their_own_reply() {
        for owner in [1, 2] {
            for failure_first in [true, false] {
                let mut launches = SessionLaunches::default();
                for turn in [1, 2] {
                    launches.observe(Sent {
                        call: turn,
                        sender: LaunchSender::Turn(turn),
                    });
                }
                launches.observe(Started {
                    run: 3,
                    calls: vec![1, 2],
                });
                for run in [6, 9] {
                    launches.observe(Sent {
                        call: run - 2,
                        sender: LaunchSender::Turn(1),
                    });
                    launches.observe(Sent {
                        call: run - 1,
                        sender: LaunchSender::Helper(run - 3),
                    });
                    launches.observe(Started {
                        run,
                        calls: vec![run - 2, run - 1],
                    });
                }
                launches.stop(Some(1), Instant::now());
                let mut updates = Vec::new();
                for first in [true, false] {
                    if first == failure_first {
                        for run in [6, 9] {
                            updates.extend(launches.observe(LaunchEvent::UncertainFailure { run, call: run - 2 }));
                            updates.extend(launches.observe(Finished {
                                call: run - 2,
                                unresolved: Vec::new(),
                            }));
                        }
                    } else {
                        updates.extend(launches.observe(Matched { run: 3, call: owner }));
                    }
                }
                let one = Source::Known(1);
                let two = Source::Known(2);
                if owner == 1 {
                    assert_eq!(updates, [(3, one), (6, one), (9, one)]);
                } else {
                    assert_eq!(updates, [(3, two)]);
                    for run in [6, 9] {
                        assert_eq!(launches.owner(run).unwrap().pending(), Some(run));
                        assert!(!launches.all_senders(run, |_| true));
                        assert_eq!(launches.observe(Matched { run, call: run - 1 }), [(run, two)]);
                    }
                }
                for run in [3, 6, 9] {
                    assert_eq!(launches.owner(run), Some(Source::Known(owner)));
                }
            }
        }
    }

    #[test]
    fn goal_shutdown_a_failed_ancestor_keeps_its_possible_senders_for_a_live_descendant() {
        for owner in [1, 2] {
            for last in [
                LaunchEvent::Unresolved { run: 6 },
                Finished {
                    call: 4,
                    unresolved: vec![6],
                },
                LaunchEvent::UncertainFailure { run: 6, call: 5 },
            ] {
                for late in [false, true] {
                    let mut launches = SessionLaunches::default();
                    for event in [
                        Sent {
                            call: 1,
                            sender: LaunchSender::Turn(1),
                        },
                        Sent {
                            call: 2,
                            sender: LaunchSender::Turn(2),
                        },
                        Started {
                            run: 3,
                            calls: vec![1, 2],
                        },
                        Sent {
                            call: 4,
                            sender: LaunchSender::Turn(1),
                        },
                        Sent {
                            call: 5,
                            sender: LaunchSender::Helper(3),
                        },
                        Started {
                            run: 6,
                            calls: vec![4, 5],
                        },
                        Sent {
                            call: 7,
                            sender: LaunchSender::Helper(6),
                        },
                        Started { run: 8, calls: vec![7] },
                        LaunchEvent::UncertainFailure { run: 6, call: 4 },
                    ] {
                        assert!(launches.observe(event).is_empty());
                    }
                    let parent = Matched { run: 3, call: owner };
                    assert!(launches.all_senders(6, |_| true));
                    if !late {
                        launches.observe(parent.clone());
                    }
                    launches.observe(last.clone());
                    assert!(!launches.all_senders(6, |_| true));
                    launches.stop(Some(1), Instant::now());
                    for call in [4, 5] {
                        assert!(launches.observe(Matched { run: 6, call }).is_empty());
                        launches.observe(Finished {
                            call,
                            unresolved: Vec::new(),
                        });
                    }
                    if late {
                        launches.observe(parent);
                    }
                    let expected = if owner == 1 {
                        Source::Known(1)
                    } else {
                        Source::Pending { display: 2, run: 6 }
                    };
                    for run in [6, 8] {
                        assert_eq!(launches.owner(run), Some(expected), "{owner} {last:?} {late}");
                    }
                }
            }
        }
    }

    #[test]
    fn goal_shutdown_a_possible_sender_can_restrict_permission_but_cannot_claim_a_run() {
        for stop in [None, Some(1), Some(2), Some(5)] {
            for before in [true, false] {
                let mut launches = SessionLaunches::default();
                for call in [1, 2] {
                    launches.apply(Sent {
                        call,
                        sender: LaunchSender::Turn(call),
                    });
                }
                launches.apply(Started {
                    run: 3,
                    calls: vec![1, 2],
                });
                assert!(launches.all_senders(3, |_| true));
                if before {
                    launches.stop(stop, Instant::now());
                }
                launches.apply(LaunchEvent::UncertainFailure { run: 3, call: 1 });
                assert_eq!(launches.apply(Matched { run: 3, call: 1 }), None);
                launches.apply(Finished {
                    call: 1,
                    unresolved: Vec::new(),
                });
                if !before {
                    launches.stop(stop, Instant::now());
                }
                assert!(!launches.all_senders(3, |turn| turn != 1));
                assert_eq!(launches.all_senders(3, |_| true), stop == Some(5));
                assert_eq!(launches.stopped.contains_key(&1), stop.is_none_or(|turn| turn == 1));
                assert_eq!(launches.apply(Matched { run: 3, call: 2 }), Some((3, Source::Known(2))));
            }
        }
    }

    #[test]
    fn goal_shutdown_a_refused_sender_cannot_block_the_remaining_senders() {
        let mut launches = SessionLaunches::default();
        for call in [1, 2, 3] {
            launches.apply(Sent {
                call,
                sender: LaunchSender::Turn(call),
            });
        }
        launches.apply(Started {
            run: 4,
            calls: vec![1, 2, 3],
        });
        assert!(!launches.all_senders(4, |turn| turn != 1));
        launches.apply(Finished {
            call: 1,
            unresolved: Vec::new(),
        });
        assert!(launches.all_senders(4, |turn| turn != 1));
        assert!(!launches.all_senders(4, |turn| turn != 2));
    }

    #[test]
    fn goal_shutdown_a_late_or_retired_call_cannot_claim_an_unresolved_run() {
        let mut launches = SessionLaunches::default();
        for call in [1, 2] {
            launches.apply(Sent {
                call,
                sender: LaunchSender::Turn(call),
            });
        }
        launches.apply(Started {
            run: 3,
            calls: vec![1, 2],
        });
        launches.apply(Finished {
            call: 1,
            unresolved: Vec::new(),
        });
        launches.apply(Finished {
            call: 2,
            unresolved: Vec::new(),
        });
        launches.apply(Sent {
            call: 4,
            sender: LaunchSender::Turn(4),
        });
        launches.apply(Started { run: 3, calls: vec![4] });
        for call in [1, 2, 4] {
            assert_eq!(launches.apply(Matched { run: 3, call }), None);
        }
        assert_eq!(launches.owner(3).unwrap().pending(), Some(3));
    }
}
