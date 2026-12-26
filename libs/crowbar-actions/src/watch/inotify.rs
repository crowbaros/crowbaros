use std::io;
use std::os::fd::{AsFd, BorrowedFd, RawFd};
use std::path::PathBuf;

use crowbar_fs::dir_watcher::{ChangeSource, DirWatcher, Target, Unplaced};

const TARGET_MASK: u32 = libc::IN_MODIFY
    | libc::IN_CLOSE_WRITE
    | libc::IN_CREATE
    | libc::IN_MOVED_FROM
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
    pub(crate) fn for_files(files: &[PathBuf]) -> io::Result<Self> {
        let (watcher, unplaced) = DirWatcher::replacing(each(files)?, TARGET_MASK)?;
        report(&unplaced);
        Ok(Self { watcher })
    }

    pub(crate) fn follow_files(&mut self, files: &[PathBuf]) -> io::Result<()> {
        report(&self.watcher.replace_targets(each(files)?));
        Ok(())
    }

    pub(super) fn for_folders(folders: &[PathBuf]) -> io::Result<Self> {
        let (watcher, unplaced) = DirWatcher::replacing(whole(folders), TARGET_MASK)?;
        report(&unplaced);
        Ok(Self { watcher })
    }

    pub(super) fn follow_folders(&mut self, folders: &[PathBuf]) {
        report(&self.watcher.replace_targets(whole(folders)));
    }

    pub fn new(dir: PathBuf, filenames: Vec<String>) -> io::Result<Self> {
        let (watcher, unplaced) = DirWatcher::keeping(Target { dir, filenames }, TARGET_MASK)?;
        report(&unplaced);
        Ok(Self { watcher })
    }

    pub(crate) fn of(targets: Vec<Target>) -> io::Result<Self> {
        let (watcher, unplaced) = DirWatcher::replacing(targets, TARGET_MASK)?;
        report(&unplaced);
        Ok(Self { watcher })
    }

    pub(crate) fn follow(&mut self, targets: Vec<Target>) {
        report(&self.watcher.replace_targets(targets));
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

impl ChangeSource for DirFileWatcher {
    fn drain_changed(&mut self) -> io::Result<bool> {
        Ok(self.drain_changed())
    }
}

fn each(files: &[PathBuf]) -> io::Result<Vec<Target>> {
    files
        .iter()
        .map(|file| {
            let (dir, name) = file
                .parent()
                .zip(file.file_name().and_then(|name| name.to_str()))
                .ok_or_else(|| io::Error::other("No file to watch."))?;
            Ok(Target {
                dir: dir.to_owned(),
                filenames: vec![name.to_owned()],
            })
        })
        .collect()
}

fn whole(folders: &[PathBuf]) -> Vec<Target> {
    folders
        .iter()
        .map(|dir| Target {
            dir: dir.clone(),
            filenames: Vec::new(),
        })
        .collect()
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
