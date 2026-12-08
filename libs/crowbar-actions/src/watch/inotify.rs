use std::io;
use std::os::fd::{AsFd, BorrowedFd, RawFd};
use std::path::PathBuf;

use crowbar_fs::inotify::{ANCESTOR_MASK, Inotify, deepest_existing_dir};

const TARGET_MASK: u32 = libc::IN_MODIFY
    | libc::IN_CLOSE_WRITE
    | libc::IN_CREATE
    | libc::IN_MOVED_TO
    | libc::IN_DELETE
    | libc::IN_DELETE_SELF
    | libc::IN_MOVE_SELF;

const READ_BOUND: usize = 64 * 1024;

/// Non-blocking Linux `inotify` watcher for a specific set of filenames inside
/// one target directory, with automatic ancestor promotion.
pub struct DirFileWatcher {
    inotify: Inotify,
    dir: PathBuf,
    filenames: Vec<String>,
    watched_path: Option<PathBuf>,
    at_target: bool,
    wd: Option<i32>,
}

impl AsFd for DirFileWatcher {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.inotify.as_fd()
    }
}

impl DirFileWatcher {
    pub fn new(dir: PathBuf, filenames: Vec<String>) -> io::Result<Self> {
        let mut watcher = Self {
            inotify: Inotify::new()?,
            dir,
            filenames,
            watched_path: None,
            at_target: false,
            wd: None,
        };
        watcher.rearm();
        Ok(watcher)
    }

    pub fn fd(&self) -> RawFd {
        self.inotify.raw_fd()
    }

    /// Drains all pending `inotify` events and returns `true` when a watched
    /// file changed or the target directory was newly created.
    pub fn drain_changed(&mut self) -> bool {
        let mut changed = false;
        let mut needs_rearm = false;

        loop {
            let batch = self.inotify.read(READ_BOUND);
            if batch.overflowed {
                changed = true;
                needs_rearm = true;
                self.watched_path = None;
            }
            for event in &batch.events {
                if self.wd != Some(event.wd) {
                    continue;
                }
                let reaction = event.reaction(self.at_target, &self.filenames);
                changed |= reaction.changed;
                needs_rearm |= reaction.rearm;
                if event.watch_lost() {
                    // Clear watched_path so rearm() re-attaches even if the dir was recreated at the same path.
                    self.watched_path = None;
                    if event.mask & libc::IN_IGNORED != 0 {
                        self.wd = None;
                    }
                }
            }
            if !batch.more {
                break;
            }
        }

        if needs_rearm && self.rearm() {
            changed = true;
        }
        changed
    }

    fn rearm(&mut self) -> bool {
        let mut promoted = false;
        for _ in 0..16 {
            let Some((desired_path, at_target)) = deepest_existing_dir(&self.dir) else {
                break;
            };
            if self.watched_path.as_ref() == Some(&desired_path) && self.at_target == at_target && self.wd.is_some() {
                break;
            }
            let mask = if at_target { TARGET_MASK } else { ANCESTOR_MASK };
            let new_wd = match self.inotify.add_watch(&desired_path, mask) {
                Ok(wd) => wd,
                Err(err) => {
                    eprintln!(
                        "crowbar-actions: failed to add inotify watch for {}: {err}",
                        desired_path.display()
                    );
                    break;
                }
            };
            if let Some(old_wd) = self.wd
                && new_wd != old_wd
            {
                self.inotify.rm_watch(old_wd);
            }
            if at_target && !self.at_target {
                promoted = true;
            }
            self.watched_path = Some(desired_path.clone());
            self.at_target = at_target;
            self.wd = Some(new_wd);

            if deepest_existing_dir(&self.dir).as_ref().map(|(p, _)| p) == Some(&desired_path) {
                break;
            }
        }
        promoted
    }
}
