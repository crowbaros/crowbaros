use crate::harness::{LaunchEvent, LaunchSender};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum ParentStop {
    Turn,
    Session,
}

#[derive(Default)]
pub(super) struct SessionLaunches {
    cancelled: Option<ParentStop>,
    parent_stops: HashMap<u64, Option<ParentStop>>,
    pub(super) root: Option<u64>,
    calls: HashMap<u64, LaunchSender>,
    runs: HashMap<u64, Source>,
    candidates: HashMap<u64, Vec<Candidate>>,
    pub(super) stopped: HashSet<u64>,
}

#[derive(Clone, Copy)]
struct Candidate {
    call: Option<u64>,
    sender: LaunchSender,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::service) enum Source {
    Known(u64),
    Pending { display: u64, run: u64 },
}

impl Source {
    pub(in crate::service) fn turn(self) -> u64 {
        match self {
            Self::Known(turn) | Self::Pending { display: turn, .. } => turn,
        }
    }

    pub(in crate::service) fn pending(self) -> Option<u64> {
        match self {
            Self::Known(_) => None,
            Self::Pending { run, .. } => Some(run),
        }
    }
}

impl SessionLaunches {
    pub(super) fn reset_parent(&mut self, turn: Option<u64>) {
        if let Some(turn) = turn {
            self.parent_stops.remove(&turn);
        } else {
            self.parent_stops.clear();
        }
        self.root = turn;
        self.cancelled = None;
    }

    pub(super) fn parent_finished(&mut self, restored: Option<u64>, held: bool) {
        if let Some(prompt) = restored {
            self.root = Some(prompt);
        }
        if self.session_stopped(restored) {
            self.share_interrupt(ParentStop::Session);
        } else if !held {
            self.cancelled = None;
        }
    }

    fn session_stopped(&self, prompt: Option<u64>) -> bool {
        prompt.and_then(|turn| self.parent_stops.get(&turn).copied().flatten()) == Some(ParentStop::Session)
    }

    pub(super) fn select_turn(&mut self, turn: u64, waiting: Option<u64>) {
        if self.session_stopped(waiting) {
            self.parent_stops.insert(turn, Some(ParentStop::Session));
        } else {
            self.remember_coverage(turn);
        }
    }

    pub(super) fn prompt_cancelled(&mut self, turn: u64) {
        self.parent_stops
            .entry(turn)
            .or_default()
            .get_or_insert(ParentStop::Turn);
    }

    pub(super) fn remember_coverage(&mut self, turn: u64) -> Option<ParentStop> {
        let scope = self.parent_stops.entry(turn).or_default();
        *scope = self.cancelled.max(*scope);
        *scope
    }

    fn share_interrupt(&mut self, scope: ParentStop) {
        self.cancelled = Some(scope);
        for requested in self.parent_stops.values_mut() {
            requested.get_or_insert(scope);
        }
    }

    pub(super) fn cancel_parent(
        &mut self,
        whole_thread: bool,
        turn: Option<u64>,
        waiting: Option<u64>,
    ) -> Option<ParentStop> {
        let requested = if whole_thread {
            ParentStop::Session
        } else {
            ParentStop::Turn
        };
        let covered = turn.map_or(self.cancelled, |turn| self.remember_coverage(turn));
        if covered >= Some(requested) {
            return None;
        }
        if let Some(turn) = turn {
            self.parent_stops.insert(turn, Some(requested));
        }
        if requested == ParentStop::Session {
            for recipient in self.root.into_iter().chain(waiting) {
                self.parent_stops.insert(recipient, Some(requested));
            }
        }
        self.share_interrupt(requested);
        Some(requested)
    }

    pub(super) fn stop(&mut self, turn: Option<u64>) {
        if let Some(turn) = turn {
            self.stopped.insert(turn);
            return;
        }
        self.stopped.extend(self.root);
        self.stopped.extend(
            self.calls
                .values()
                .chain(self.candidates.values().flatten().map(|candidate| &candidate.sender))
                .filter_map(|sender| match sender {
                    LaunchSender::Turn(turn) => Some(*turn),
                    _ => None,
                }),
        );
        self.stopped
            .extend(self.runs.values().filter_map(|source| match source {
                Source::Known(turn) => Some(*turn),
                Source::Pending { .. } => None,
            }));
    }

    pub(super) fn source(&self, call: u64) -> Option<Source> {
        self.sender_source(self.calls.get(&call)?)
    }

    fn sender_source(&self, sender: &LaunchSender) -> Option<Source> {
        match sender {
            LaunchSender::Turn(turn) => Some(Source::Known(*turn)),
            LaunchSender::Helper(parent) => self.owner(*parent),
            LaunchSender::Unknown | LaunchSender::Session => None,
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
                match self.sender_source(&candidate.sender) {
                    Some(Source::Known(turn)) if !self.stopped.contains(&turn) && allowed(turn) => {}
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
        } else if let Some(display) = latest.map(Source::turn).or(self.root) {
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
            let Some(source @ Source::Known(_)) = self.sender_source(&candidates[0].sender) else {
                continue;
            };
            if candidates[1..]
                .iter()
                .all(|candidate| self.sender_source(&candidate.sender) == Some(source))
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
                    LaunchSender::Session => self.root.map_or(LaunchSender::Unknown, LaunchSender::Turn),
                    LaunchSender::Helper(parent) if parent >= call || !self.runs.contains_key(&parent) => {
                        LaunchSender::Unknown
                    }
                    other => other,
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
    fn only_a_shared_interrupt_covers_an_outstanding_numbered_request() {
        for selected in [false, true] {
            for shared in [false, true] {
                let mut launches = SessionLaunches::default();
                launches.reset_parent(Some(3));
                if selected {
                    assert!(launches.remember_coverage(2).is_none());
                }
                if shared {
                    assert!(launches.cancel_parent(true, Some(3), None).is_some());
                } else {
                    launches.prompt_cancelled(3);
                }
                launches.parent_finished(None, selected);
                launches.reset_parent(Some(4));
                launches.parent_finished(None, false);
                assert_eq!(
                    launches.cancel_parent(false, Some(2), None).is_none(),
                    selected && shared
                );
                assert!(launches.cancel_parent(false, Some(2), None).is_none());
                launches.reset_parent(Some(2));
                assert!(launches.cancel_parent(true, Some(2), None).is_some());
            }
        }
    }

    #[test]
    fn a_covered_request_keeps_the_widest_stop_that_reached_it() {
        for session in [false, true] {
            for prior in [None, Some(false), Some(true)] {
                let mut launches = SessionLaunches::default();
                if let Some(whole) = prior {
                    launches.reset_parent(Some(2));
                    assert!(launches.cancel_parent(whole, Some(2), None).is_some());
                }
                launches.reset_parent(Some(3));
                assert!(launches.cancel_parent(session, Some(3), None).is_some());
                assert!(launches.cancel_parent(false, Some(2), None).is_none());
                launches.reset_parent(Some(4));
                launches.parent_finished(None, false);
                assert!(launches.cancel_parent(false, Some(2), None).is_none());
                assert_eq!(
                    launches.cancel_parent(true, Some(2), None).is_some(),
                    !session && prior != Some(true)
                );
            }
        }
    }

    #[test]
    fn a_restored_prompt_keeps_its_original_stop_scope_even_under_a_hold() {
        for session in [false, true] {
            for held in [false, true] {
                let mut launches = SessionLaunches::default();
                launches.reset_parent(Some(3));
                if session {
                    assert!(launches.cancel_parent(true, Some(3), None).is_some());
                } else {
                    launches.prompt_cancelled(3);
                }
                launches.reset_parent(Some(4));
                assert!(launches.cancel_parent(false, Some(4), Some(3)).is_some());
                launches.parent_finished(Some(3), held);
                assert!(launches.cancel_parent(false, Some(3), None).is_none());
                assert_eq!(launches.cancel_parent(true, None, None).is_some(), !session);
            }
        }
    }

    #[test]
    fn a_session_stop_follows_the_covered_turns_until_detach_or_reuse() {
        for held in [false, true] {
            for restored in [None, Some(3)] {
                let mut launches = SessionLaunches::default();
                launches.reset_parent(Some(4));
                assert!(matches!(
                    launches.cancel_parent(false, Some(4), Some(3)),
                    Some(ParentStop::Turn)
                ));
                assert!(launches.cancel_parent(false, Some(4), Some(3)).is_none());
                assert!(matches!(
                    launches.cancel_parent(true, Some(4), Some(3)),
                    Some(ParentStop::Session)
                ));
                launches.parent_finished(restored, held);
                assert_eq!(
                    launches.cancel_parent(true, None, None).is_some(),
                    !held && restored.is_none()
                );
                launches.reset_parent(Some(5));
                launches.parent_finished(None, false);
                for covered in [3, 4] {
                    assert!(launches.cancel_parent(false, Some(covered), None).is_none());
                }
                launches.reset_parent(Some(4));
                assert!(launches.cancel_parent(true, Some(4), None).is_some());
                launches.reset_parent(None);
                assert!(launches.cancel_parent(true, Some(3), None).is_some());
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
                launches.stop(scope);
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
                assert!(!launches.stopped.contains(&4));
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
                launches.stop(Some(1));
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
                    launches.stop(Some(1));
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
                    launches.stop(stop);
                }
                launches.apply(LaunchEvent::UncertainFailure { run: 3, call: 1 });
                assert_eq!(launches.apply(Matched { run: 3, call: 1 }), None);
                launches.apply(Finished {
                    call: 1,
                    unresolved: Vec::new(),
                });
                if !before {
                    launches.stop(stop);
                }
                assert!(!launches.all_senders(3, |turn| turn != 1));
                assert_eq!(launches.all_senders(3, |_| true), stop == Some(5));
                assert_eq!(launches.stopped.contains(&1), stop.is_none_or(|turn| turn == 1));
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
