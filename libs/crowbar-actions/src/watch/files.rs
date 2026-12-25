// SPDX-License-Identifier: MIT

use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::slice;
use std::time::SystemTime;

use crowbar_fs::dir_watcher::{ChangeSource, SnapshotWatcher, WatchHandle};

use super::inotify::DirFileWatcher;
use super::settings::spawn_watcher;
use crate::error::ActionError;

/// What tells one state of a file from another without reading it. `None` for
/// a file that is not there.
pub(crate) type Stamp = Option<(u64, u64, Option<SystemTime>)>;

pub(crate) fn stamp(file: &Path) -> Stamp {
    let about = fs::metadata(file).ok()?;
    Some((about.ino(), about.len(), about.modified().ok()))
}

/// Reports each change of one file, which may not be there yet.
pub struct FileWatcher {
    file: PathBuf,
    watcher: DirFileWatcher,
    last: Stamp,
}

impl SnapshotWatcher for FileWatcher {
    type Snapshot = ();

    fn watcher_mut(&mut self) -> &mut impl ChangeSource {
        &mut self.watcher
    }

    fn capture_if_changed(&mut self) -> Option<()> {
        let next = stamp(&self.file);
        (next != std::mem::replace(&mut self.last, next)).then_some(())
    }
}

impl FileWatcher {
    /// Calls `on_change` after each change on a thread of its own, until it
    /// answers false or the handle is dropped.
    pub fn spawn(
        file: PathBuf,
        mut on_change: impl FnMut() -> bool + Send + 'static,
    ) -> Result<WatchHandle, ActionError> {
        let watcher = DirFileWatcher::for_files(slice::from_ref(&file))
            .map_err(|error| ActionError::io(format!("Could not watch {}: {error}", file.display())))?;
        let last = stamp(&file);
        spawn_watcher("crowbar-file-watch", Self { file, watcher, last }, move |()| {
            on_change()
        })
    }
}
