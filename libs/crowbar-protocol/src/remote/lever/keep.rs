// SPDX-License-Identifier: MIT

use super::{Event, Reply, Row, Snapshot, SubagentItem, Thread, Turn, Work};
use crate::remote::{Feature, Features};

impl Thread {
    fn keep(&mut self, features: Features) {
        if !features.contains(Feature::Details) {
            self.details = None;
        }
        if !features.contains(Feature::History) {
            self.history = None;
        }
        if !features.contains(Feature::Delegation) {
            self.delegation = None;
        }
    }
}

impl Turn {
    fn keep(&mut self, features: Features) {
        if !features.contains(Feature::Attachments) {
            self.drop_attachments();
        }
        for row in &mut self.rows {
            match row {
                Row::Work { work, .. } => work.keep(features),
                Row::Subagent { items, .. } => items.iter_mut().for_each(|item| match item {
                    SubagentItem::Work { work } => work.keep(features),
                    SubagentItem::Message { .. } => {}
                }),
                Row::Steer { .. } | Row::Thought { .. } => {}
            }
        }
    }
}

impl Work {
    fn keep(&mut self, features: Features) {
        if !features.contains(Feature::Commands) {
            self.background = false;
        }
    }
}

impl Reply {
    /// Leave out what a session with these features cannot read.
    pub fn keep(&mut self, features: Features) {
        match self {
            Self::Threads { threads, .. } => threads.iter_mut().for_each(|thread| thread.keep(features)),
            Self::Turns { turns, .. } => turns.iter_mut().for_each(|turn| turn.keep(features)),
            _ => {}
        }
    }
}

impl Event {
    pub(in crate::remote) fn keep(&mut self, features: Features) {
        match self {
            Self::Threads { threads, .. } => threads.iter_mut().for_each(|thread| thread.keep(features)),
            Self::Turn { turn } => turn.keep(features),
            Self::CommandsChanged { .. } if !features.contains(Feature::Commands) => *self = Self::unreadable(),
            Self::Waits { .. } | Self::Task { .. } if !features.contains(Feature::Delegation) => {
                *self = Self::unreadable();
            }
            _ => {}
        }
    }

    fn unreadable() -> Self {
        Self::Threads {
            threads: Vec::new(),
            removed: Vec::new(),
        }
    }
}

impl Snapshot {
    pub(in crate::remote) fn keep(&mut self, features: Features) {
        if !features.contains(Feature::Delegation) {
            self.waits = None;
        }
        self.threads.iter_mut().for_each(|thread| thread.keep(features));
        self.turns.iter_mut().for_each(|turn| turn.keep(features));
    }
}

#[cfg(test)]
mod tests;
