// SPDX-License-Identifier: MIT

use super::{Event, Reply, Snapshot, Thread};
use crate::remote::{Feature, Features};

impl Thread {
    fn keep(&mut self, features: Features) {
        if !features.contains(Feature::Details) {
            self.details = None;
        }
    }
}

impl Reply {
    /// Leave out what a session with these features cannot read.
    pub fn keep(&mut self, features: Features) {
        if let Self::Threads { threads, .. } = self {
            threads.iter_mut().for_each(|thread| thread.keep(features));
        }
    }
}

impl Event {
    pub(in crate::remote) fn keep(&mut self, features: Features) {
        if let Self::Threads { threads, .. } = self {
            threads.iter_mut().for_each(|thread| thread.keep(features));
        }
    }
}

impl Snapshot {
    pub(in crate::remote) fn keep(&mut self, features: Features) {
        self.threads.iter_mut().for_each(|thread| thread.keep(features));
    }
}

#[cfg(test)]
mod tests;
