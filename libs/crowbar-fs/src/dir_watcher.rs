// SPDX-License-Identifier: MIT
//! A watcher of directories that may not exist yet.
//!
//! [`DirWatcher`] holds one `inotify` instance for a list of [`Target`]s. While
//! a target's directory is missing, its watch is on the deepest ancestor that
//! exists. The watch moves down as directories appear and back up when the
//! one it is on is deleted or moved. [`DirWatcher::drain`] reads what waits
//! and says whether any target changed: an entry it wants in its directory,
//! the directory appearing, or the directory being lost. What happens in an
//! ancestor is never a change.

mod snapshot;

pub use snapshot::{ChangeSource, SnapshotWatcher, WatchHandle};

use std::{
    collections::HashMap,
    io,
    os::fd::{AsFd, BorrowedFd, RawFd},
    path::{Path, PathBuf},
};

use crate::inotify::{ANCESTOR_MASK, Inotify, deepest_existing_dir};

const READ_BOUND: usize = 64 * 1024;
const PLACE_ATTEMPTS: usize = 16;

/// One directory to follow, and the entries in it that count as a change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    /// The directory, which may not exist yet.
    pub dir: PathBuf,
    /// The names of the entries whose events are a change. When empty, every
    /// entry's are.
    pub filenames: Vec<String>,
}

/// A watch the kernel refused.
#[derive(Debug)]
pub struct Unplaced {
    /// The directory the watch was for: a target's, or an ancestor's.
    pub path: PathBuf,
    /// Why the kernel refused it.
    pub error: io::Error,
}

/// What one [`DirWatcher::drain`] found.
#[derive(Debug, Default)]
pub struct Drained {
    /// A target changed, or the kernel's queue overflowed and one may have.
    pub changed: bool,
    /// The watches the kernel refused while the watcher placed them again.
    pub unplaced: Vec<Unplaced>,
}

#[derive(Debug)]
struct Followed {
    target: Target,
    watched_path: Option<PathBuf>,
    at_target: bool,
}

impl From<Target> for Followed {
    fn from(target: Target) -> Self {
        Self {
            target,
            watched_path: None,
            at_target: false,
        }
    }
}

/// A non-blocking watcher of [`Target`]s, usable in `poll(2)`.
///
/// Its two constructors differ in what it does when a watch must move:
///
/// - [`DirWatcher::keeping`] leaves a watch that still holds where it is.
///   When the watch cannot be placed where it now belongs, because the
///   kernel refuses it or no ancestor of the directory exists, the watcher
///   keeps the watch it has and tries again at that watch's next event. A
///   directory whose watch was refused is no change.
/// - [`DirWatcher::replacing`] places every watch again, on the directory
///   each path names now. A target whose watch the kernel refuses is left
///   without one, as is a target with no ancestor, and the watcher tries a
///   bounded number of times before it returns. A target's directory that is
///   there is a change, whether or not its watch could be placed.
#[derive(Debug)]
pub struct DirWatcher {
    inotify: Inotify,
    target_mask: u32,
    keeping: bool,
    followed: Vec<Followed>,
    by_wd: HashMap<i32, Vec<usize>>,
}

impl AsFd for DirWatcher {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.inotify.as_fd()
    }
}

impl DirWatcher {
    /// Follows one directory, keeping the watch it has until a better one is
    /// placed. `target_mask` is the `libc::IN_*` events to ask of the
    /// directory itself. Returns the watcher with the watch the kernel
    /// refused at the start, if it refused one.
    pub fn keeping(target: Target, target_mask: u32) -> io::Result<(Self, Vec<Unplaced>)> {
        Self::new(vec![target], target_mask, true)
    }

    /// Follows every directory in `targets`, placing every watch again each
    /// time one must move. `target_mask` is the `libc::IN_*` events to ask of
    /// each directory itself. Targets that resolve to one directory share its
    /// watch. Returns the watcher with the watches the kernel refused at the
    /// start.
    pub fn replacing(targets: Vec<Target>, target_mask: u32) -> io::Result<(Self, Vec<Unplaced>)> {
        Self::new(targets, target_mask, false)
    }

    fn new(targets: Vec<Target>, target_mask: u32, keeping: bool) -> io::Result<(Self, Vec<Unplaced>)> {
        let mut watcher = Self {
            inotify: Inotify::new()?,
            target_mask,
            keeping,
            followed: targets.into_iter().map(Followed::from).collect(),
            by_wd: HashMap::new(),
        };
        let mut unplaced = Vec::new();
        watcher.place(&mut unplaced);
        Ok((watcher, unplaced))
    }

    /// Change the set of targets while retaining the inotify instance and pending
    /// events for directories that remain. Use the placement policy of [`Self::replacing`].
    pub fn replace_targets(&mut self, targets: Vec<Target>) -> Vec<Unplaced> {
        self.keeping = false;
        self.followed = targets.into_iter().map(Followed::from).collect();
        let mut unplaced = Vec::new();
        self.place(&mut unplaced);
        unplaced
    }

    /// The descriptor to wait on in `poll(2)`: readable when events wait.
    pub fn raw_fd(&self) -> RawFd {
        self.inotify.raw_fd()
    }

    /// Whether the last placement left the target or one of its ancestors watched.
    pub fn is_placed(&self, index: usize) -> bool {
        self.followed
            .get(index)
            .is_some_and(|followed| followed.watched_path.is_some())
    }

    /// Whether the watch of the target at `index`, in the order the targets
    /// were given, is on its own directory and not on an ancestor.
    pub fn at_target(&self, index: usize) -> bool {
        self.followed.get(index).is_some_and(|followed| followed.at_target)
    }

    /// Reads every event that waits, without blocking, and moves the watches
    /// to where they now belong.
    pub fn drain(&mut self) -> Drained {
        self.drain_counting(u32::MAX, 0).0
    }

    /// Drains as in [`Self::drain`], reporting entry changes for events
    /// matching `changes`. Counts each such event matching `counted` once,
    /// even when several targets match. Watch loss and promotion remain
    /// visible regardless of either mask and never add to the count. Queue
    /// overflow signals a change and leaves the count unknown. The kernel
    /// can combine identical events.
    pub fn drain_counting(&mut self, changes: u32, counted: u32) -> (Drained, Option<usize>) {
        let mut changed = false;
        let mut place = false;
        let mut count = Some(0usize);

        loop {
            let batch = self.inotify.read(READ_BOUND);
            if batch.overflowed {
                changed = true;
                count = None;
                place = true;
                for followed in &mut self.followed {
                    followed.watched_path = None;
                }
            }
            for event in &batch.events {
                let Some(indices) = self.by_wd.get(&event.wd) else {
                    continue;
                };
                let mut matched = false;
                for &index in indices {
                    let followed = &mut self.followed[index];
                    let reaction = event.reaction(followed.at_target, &followed.target.filenames);
                    let affected = reaction.changed && (reaction.rearm || event.mask & changes != 0);
                    changed |= affected;
                    matched |= affected && !reaction.rearm;
                    place |= reaction.rearm;
                    if event.watch_lost() {
                        followed.watched_path = None;
                    }
                }
                if matched && event.mask & counted != 0 {
                    count = count.map(|n| n.saturating_add(1));
                }
                if event.mask & libc::IN_IGNORED != 0 {
                    self.by_wd.remove(&event.wd);
                }
            }
            if !batch.more {
                break;
            }
        }

        let mut unplaced = Vec::new();
        if place && self.place(&mut unplaced) {
            changed = true;
        }
        (Drained { changed, unplaced }, count)
    }

    fn place(&mut self, unplaced: &mut Vec<Unplaced>) -> bool {
        let mut promoted = false;
        for _ in 0..PLACE_ATTEMPTS {
            let wanted: Vec<Option<(PathBuf, bool)>> = self
                .followed
                .iter()
                .map(|followed| deepest_existing_dir(&followed.target.dir))
                .collect();
            if self.keeping && (wanted.iter().any(Option::is_none) || self.all_in_place(&wanted)) {
                break;
            }

            let mut masks: HashMap<&Path, u32> = HashMap::new();
            for (path, at_target) in wanted.iter().flatten() {
                *masks.entry(path).or_default() |= if *at_target { self.target_mask } else { ANCESTOR_MASK };
            }
            let refused_before = unplaced.len();
            let mut wds: HashMap<&Path, i32> = HashMap::new();
            for (path, mask) in masks {
                match self.inotify.add_watch(path, mask) {
                    Ok(wd) => {
                        wds.insert(path, wd);
                    }
                    Err(error) => unplaced.push(Unplaced {
                        path: path.to_path_buf(),
                        error,
                    }),
                }
            }
            if self.keeping && unplaced.len() > refused_before {
                break;
            }

            let mut by_wd: HashMap<i32, Vec<usize>> = HashMap::new();
            for (index, (followed, wanted)) in self.followed.iter_mut().zip(&wanted).enumerate() {
                let placed = wanted
                    .as_ref()
                    .and_then(|(path, at_target)| Some((path, *at_target, *wds.get(path.as_path())?)));
                promoted |= wanted.as_ref().is_some_and(|(_, at_target)| *at_target) && !followed.at_target;
                followed.watched_path = placed.map(|(path, ..)| path.clone());
                followed.at_target = placed.is_some_and(|(_, at_target, _)| at_target);
                if let Some((.., wd)) = placed {
                    by_wd.entry(wd).or_default().push(index);
                }
            }
            for wd in self.by_wd.keys() {
                if !by_wd.contains_key(wd) {
                    self.inotify.rm_watch(*wd);
                }
            }
            self.by_wd = by_wd;

            let settled = self.followed.iter().all(|followed| {
                deepest_existing_dir(&followed.target.dir).map(|(path, _)| path) == followed.watched_path
            });
            if settled {
                break;
            }
        }
        promoted
    }

    fn all_in_place(&self, wanted: &[Option<(PathBuf, bool)>]) -> bool {
        self.followed
            .iter()
            .zip(wanted)
            .enumerate()
            .all(|(index, (followed, wanted))| {
                wanted.as_ref().is_some_and(|(path, at_target)| {
                    followed.watched_path.as_ref() == Some(path) && followed.at_target == *at_target
                }) && self.by_wd.values().any(|indices| indices.contains(&index))
            })
    }
}

#[cfg(test)]
mod tests;
