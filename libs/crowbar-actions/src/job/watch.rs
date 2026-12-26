// SPDX-License-Identifier: MIT

use super::{Job, JobKind, JobState, Jobs, LOCK, seen};
use crate::error::ActionError;
use crate::watch::DirFileWatcher;
use crowbar_fs::dir_watcher::{ChangeSource, SnapshotWatcher, WatchHandle};
use serde::de::DeserializeOwned;
use std::time::Duration;

/// Follows the current job of one kind. The lock is watched beside the file:
/// it closes with the job's process, so one that dies is heard of too. So is
/// what the person puts away, in whichever window.
pub struct JobWatcher<R> {
    jobs: Jobs,
    kind: JobKind,
    watcher: DirFileWatcher,
    last: Option<(Job<R>, JobState)>,
}

impl<R: DeserializeOwned + PartialEq + Clone + Send + 'static> SnapshotWatcher for JobWatcher<R> {
    type Snapshot = Option<(Job<R>, JobState)>;

    fn watcher_mut(&mut self) -> &mut impl ChangeSource {
        &mut self.watcher
    }

    fn capture_if_changed(&mut self) -> Option<Self::Snapshot> {
        let next = self.jobs.read(self.kind).ok()?;
        if next == self.last {
            return None;
        }
        self.last.clone_from(&next);
        Some(next)
    }
}

impl<R: DeserializeOwned + PartialEq + Clone + Send + 'static> JobWatcher<R> {
    /// Begins to follow the job of `kind` in `jobs`.
    pub fn new(jobs: Jobs, kind: JobKind) -> Result<Self, ActionError> {
        crowbar_fs::ensure_dir(jobs.folder(), 0o700)
            .and_then(|()| {
                DirFileWatcher::new(
                    jobs.folder().to_owned(),
                    vec![kind.file().into(), LOCK.into(), seen::FILE.into()],
                )
            })
            .map_err(|e| ActionError::io(format!("Cannot follow what is being installed: {e}")))
            .and_then(|watcher| {
                let last = jobs.read(kind)?;
                Ok(Self {
                    jobs,
                    kind,
                    watcher,
                    last,
                })
            })
    }

    /// The job as it was last read.
    pub fn current(&self) -> Option<&(Job<R>, JobState)> {
        self.last.as_ref()
    }

    /// Waits for the job to change, at most `patience`.
    pub fn wait(&mut self, patience: Duration) -> Result<Option<(Job<R>, JobState)>, ActionError> {
        self.wait_for_change(patience)
            .map_err(|e| ActionError::io(format!("Cannot follow what is being installed: {e}")))?;
        Ok(self.last.clone())
    }

    /// Hands each change to `on_change` on a thread of its own until that
    /// answers false or the handle is dropped.
    pub fn spawn(
        self,
        on_change: impl FnMut(Option<(Job<R>, JobState)>) -> bool + Send + 'static,
    ) -> Result<WatchHandle, ActionError> {
        self.watch_in_thread("crowbar-job-watch", on_change)
            .map_err(|e| ActionError::io(format!("Cannot follow what is being installed: {e}")))
    }
}
