use crate::harness::{LaunchEvent, LaunchSender};
use std::collections::{HashMap, HashSet};

#[derive(Default)]
pub(super) struct SessionLaunches {
    pub(super) root: Option<u64>,
    calls: HashMap<u64, LaunchSender>,
    runs: HashMap<u64, Source>,
    candidates: HashMap<u64, Vec<u64>>,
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
    fn source(&self, call: u64) -> Option<Source> {
        match self.calls.get(&call)? {
            LaunchSender::Turn(turn) => Some(Source::Known(*turn)),
            LaunchSender::Helper(parent) => self.owner(*parent),
            LaunchSender::Unknown | LaunchSender::Session => None,
        }
    }

    fn owner(&self, mut run: u64) -> Option<Source> {
        loop {
            let source = self.runs.get(&run).copied()?;
            match source {
                Source::Pending { run: parent, .. } if parent < run => run = parent,
                _ => return Some(source),
            }
        }
    }

    fn all_senders(&self, run: u64, mut allowed: impl FnMut(u64) -> bool) -> bool {
        let mut todo = vec![run];
        let mut seen = HashSet::new();
        while let Some(run) = todo.pop() {
            if !seen.insert(run) {
                continue;
            }
            let Some(calls) = self.candidates.get(&run).filter(|calls| !calls.is_empty()) else {
                return false;
            };
            for call in calls {
                match self.source(*call) {
                    Some(Source::Known(turn)) if allowed(turn) => {}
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
                    .filter(|call| *call < run && self.calls.contains_key(call))
                    .collect(),
            );
            Source::Pending { display, run }
        } else {
            return;
        };
        self.runs.insert(run, source);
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
                if !self.candidates.get(&run)?.contains(&call) {
                    return None;
                }
                let source = self.source(call)?;
                self.candidates.remove(&run);
                self.runs.insert(run, source);
                return Some((run, source));
            }
            LaunchEvent::Finished { call } => {
                self.calls.remove(&call);
                self.candidates.retain(|_, calls| {
                    calls.retain(|candidate| *candidate != call);
                    !calls.is_empty()
                });
            }
        }
        None
    }
}

impl super::TurnTracker {
    pub(in crate::service) fn senders_allow(&self, thread: &str, id: &str, allowed: impl FnMut(u64) -> bool) -> bool {
        let Some(&pending) = self.pending_helpers.get(thread).and_then(|ids| ids.get(id)) else {
            return true;
        };
        self.launches
            .get(thread)
            .is_some_and(|launches| launches.all_senders(pending, allowed))
    }

    pub(in crate::service) fn launch_event(&mut self, thread: &str, event: LaunchEvent) -> Option<(u64, Source)> {
        self.launches.entry(thread.into()).or_default().apply(event)
    }

    pub(in crate::service) fn run_owner(&self, thread: &str, run: u64) -> Option<Source> {
        self.launches.get(thread)?.owner(run)
    }

    pub(in crate::service) fn call_owner(&self, thread: &str, call: u64) -> Option<Source> {
        self.launches.get(thread)?.source(call)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use LaunchEvent::{Finished, Matched, Sent, Started};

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
                        launches.apply(Finished { call });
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
        launches.apply(Finished { call: 1 });
        launches.apply(Finished { call: 2 });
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
