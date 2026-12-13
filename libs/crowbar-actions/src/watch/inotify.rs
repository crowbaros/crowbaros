use std::io;
use std::os::fd::{AsFd, BorrowedFd, RawFd};
use std::path::PathBuf;

use crowbar_fs::dir_watcher::{DirWatcher, Target, Unplaced};

const TARGET_MASK: u32 = libc::IN_MODIFY
    | libc::IN_CLOSE_WRITE
    | libc::IN_CREATE
    | libc::IN_MOVED_TO
    | libc::IN_DELETE
    | libc::IN_DELETE_SELF
    | libc::IN_MOVE_SELF;

/// Non-blocking Linux `inotify` watcher for a specific set of filenames inside
/// one target directory, with automatic ancestor promotion.
pub struct DirFileWatcher {
    watcher: DirWatcher,
}

impl AsFd for DirFileWatcher {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.watcher.as_fd()
    }
}

impl DirFileWatcher {
    pub fn new(dir: PathBuf, filenames: Vec<String>) -> io::Result<Self> {
        let (watcher, unplaced) = DirWatcher::keeping(Target { dir, filenames }, TARGET_MASK)?;
        report(&unplaced);
        Ok(Self { watcher })
    }

    pub(super) fn for_targets(targets: Vec<Target>) -> io::Result<Self> {
        let (watcher, unplaced) = DirWatcher::replacing(targets, TARGET_MASK)?;
        report(&unplaced);
        Ok(Self { watcher })
    }

    pub fn fd(&self) -> RawFd {
        self.watcher.raw_fd()
    }

    /// Drains all pending `inotify` events and returns `true` when a watched
    /// file changed or the target directory was newly created.
    pub fn drain_changed(&mut self) -> bool {
        let drained = self.watcher.drain();
        report(&drained.unplaced);
        drained.changed
    }
}

fn report(unplaced: &[Unplaced]) {
    for refused in unplaced {
        eprintln!(
            "crowbar-actions: failed to add inotify watch for {}: {}",
            refused.path.display(),
            refused.error
        );
    }
}
