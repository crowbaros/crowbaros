// SPDX-License-Identifier: MIT

use std::io;
use std::path::PathBuf;
use std::time::Duration;

use crowbar_fs::dir_watcher::{ChangeSource, SnapshotWatcher, WatchHandle};

use super::ReadyUpdates;
use super::ready::FILE;
use crate::error::ActionError;
use crate::job::Jobs;
use crate::software::PACKAGE_DATABASE;
use crate::vendor_apps::catalog::Machine;
use crate::watch::DirFileWatcher;

/// Follows how many updates are ready.
pub struct UpdatesWatcher {
    jobs: Jobs,
    watcher: DirFileWatcher,
    last: usize,
}

impl SnapshotWatcher for UpdatesWatcher {
    type Snapshot = usize;

    fn watcher_mut(&mut self) -> &mut impl ChangeSource {
        &mut self.watcher
    }

    fn capture_if_changed(&mut self) -> Option<usize> {
        let next = ReadyUpdates::read(&self.jobs).count();
        if next == self.last {
            return None;
        }
        self.last = next;
        Some(next)
    }
}

impl UpdatesWatcher {
    /// Delivers the count before returning and each later one on the watcher's thread, until
    /// `on_change` answers false. With nothing readable kept, it is 0.
    pub fn spawn_with(
        jobs: Jobs,
        mut on_change: impl FnMut(usize) -> bool + Send + 'static,
    ) -> Result<WatchHandle, ActionError> {
        let cannot = |error| ActionError::io(format!("Could not watch the updates that are ready: {error}"));
        let watcher = DirFileWatcher::new(jobs.folder().to_owned(), vec![FILE.to_owned()]).map_err(cannot)?;
        let last = ReadyUpdates::read(&jobs).count();
        if !on_change(last) {
            return Err(ActionError::unavailable("Updates subscriber closed."));
        }
        Self { jobs, watcher, last }
            .watch_in_thread("crowbar-updates-watch", on_change)
            .map_err(cannot)
    }
}

/// Follows what [`leave_what_waits`](super::leave_what_waits) compares: the updates that are
/// ready, XBPS's package database, and the install record and the person's own recipe of each
/// app with an update ready or that no update takes.
pub struct InstalledWatcher {
    jobs: Jobs,
    machine: Machine,
    packages: PathBuf,
    followed: Vec<PathBuf>,
    watcher: DirFileWatcher,
}

impl SnapshotWatcher for InstalledWatcher {
    type Snapshot = ();

    fn watcher_mut(&mut self) -> &mut impl ChangeSource {
        &mut self.watcher
    }

    fn capture_if_changed(&mut self) -> Option<()> {
        Some(())
    }
}

impl InstalledWatcher {
    /// Watches the system's packages, and the apps of the person on `machine`.
    pub fn new(jobs: Jobs, machine: Machine) -> io::Result<Self> {
        Self::beside(PACKAGE_DATABASE.into(), jobs, machine)
    }

    pub(super) fn beside(packages: PathBuf, jobs: Jobs, machine: Machine) -> io::Result<Self> {
        let followed = vec![jobs.folder().join(FILE), packages.clone()];
        Ok(Self {
            watcher: DirFileWatcher::for_files(&followed)?,
            followed,
            jobs,
            machine,
            packages,
        })
    }

    /// Waits at most `patience`, and says whether something may have changed. Other apps to
    /// follow than at the last wait count as a change, since theirs may have come before this.
    pub fn wait(&mut self, patience: Duration) -> io::Result<bool> {
        let ready = ReadyUpdates::read(&self.jobs);
        let mut files = vec![self.jobs.folder().join(FILE), self.packages.clone()];
        for app in ready.apps.iter().chain(&ready.held) {
            files.extend([
                self.machine.install_record(&app.name),
                self.machine.own_recipe(&app.name),
            ]);
        }
        if files != self.followed {
            self.watcher.follow_files(&files)?;
            self.watcher.drain_changed();
            self.followed = files;
            return Ok(true);
        }
        Ok(self.wait_for_change(patience)?.is_some())
    }
}
