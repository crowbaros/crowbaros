// SPDX-License-Identifier: MIT

use std::path::{Path, PathBuf};

use crowbar_fs::dir_watcher::{ChangeSource, SnapshotWatcher, WatchHandle};

use super::inotify::DirFileWatcher;
use super::settings::spawn_watcher;
use crate::apps::{IconFolders, entry_folders, personal_application_dir_in};
use crate::error::ActionError;

const SETTLE_ATTEMPTS: usize = 8;

/// Reports changes to the launcher entries of a person and of the system, and to the folders of
/// the icons they name. A package or an installer may write an entry before its icon.
pub struct LauncherEntriesWatcher {
    system: Vec<PathBuf>,
    fixed: Vec<PathBuf>,
    followed: Vec<PathBuf>,
    watcher: DirFileWatcher,
}

impl SnapshotWatcher for LauncherEntriesWatcher {
    type Snapshot = ();

    fn watcher_mut(&mut self) -> &mut impl ChangeSource {
        &mut self.watcher
    }

    fn capture_if_changed(&mut self) -> Option<()> {
        self.settle();
        Some(())
    }
}

impl LauncherEntriesWatcher {
    /// Calls `on_change` once the watch is in place and after each change, until it returns false.
    pub fn spawn_with(
        home: &Path,
        system: Vec<PathBuf>,
        icons: &IconFolders,
        mut on_change: impl FnMut() -> bool + Send + 'static,
    ) -> Result<WatchHandle, ActionError> {
        let mut fixed = vec![personal_application_dir_in(home)];
        fixed.extend(icons.searched());
        let watcher = DirFileWatcher::for_folders(&fixed)
            .map_err(|error| ActionError::io(format!("Could not watch launcher entries: {error}")))?;
        let mut watch = Self {
            system,
            followed: fixed.clone(),
            fixed,
            watcher,
        };
        watch.settle();
        if !on_change() {
            return Err(ActionError::unavailable("Launcher entries subscriber closed."));
        }
        spawn_watcher("crowbar-entries-watch", watch, move |()| on_change())
    }

    fn settle(&mut self) {
        for _ in 0..SETTLE_ATTEMPTS {
            let mut folders = self.fixed.clone();
            for root in &self.system {
                entry_folders(root.clone(), &mut folders);
            }
            if folders == self.followed {
                return;
            }
            self.watcher.follow_folders(&folders);
            self.followed = folders;
        }
    }
}
