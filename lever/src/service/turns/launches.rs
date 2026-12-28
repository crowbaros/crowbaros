use crate::harness::{LaunchEvent, LaunchSender};
use std::collections::HashMap;

#[derive(Default)]
pub(super) struct SessionLaunches {
    pub(super) root: Option<u64>,
    calls: HashMap<u64, LaunchSender>,
    runs: HashMap<u64, Source>,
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

    fn start(&mut self, run: u64, calls: &[u64]) {
        let latest = calls.iter().max().and_then(|call| self.source(*call));
        let source = if let Some(source) = latest
            && calls.iter().all(|call| self.source(*call) == latest)
        {
            source
        } else if let Some(display) = latest.map(Source::turn).or(self.root) {
            Source::Pending { display, run }
        } else {
            return;
        };
        self.runs.entry(run).or_insert(source);
    }

    fn apply(&mut self, event: LaunchEvent) -> Option<(u64, Source)> {
        match event {
            LaunchEvent::Sent { call, sender } => {
                let source = match sender {
                    LaunchSender::Session => self.root.map_or(LaunchSender::Unknown, LaunchSender::Turn),
                    other => other,
                };
                self.calls.entry(call).or_insert(source);
            }
            LaunchEvent::Started { run, calls } => self.start(run, &calls),
            LaunchEvent::Matched { run, call } => {
                if self.runs.get(&run)?.pending() != Some(run) {
                    return None;
                }
                let source = self.source(call)?;
                if source.pending().is_some_and(|parent| parent >= run) {
                    return None;
                }
                self.runs.insert(run, source);
                return Some((run, source));
            }
            LaunchEvent::Finished { call } => {
                self.calls.remove(&call);
            }
        }
        None
    }
}

impl super::TurnTracker {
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
