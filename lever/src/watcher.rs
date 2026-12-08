//! Generic, harness-agnostic Linux `inotify` watcher for harness session stores.
//!
//! Each harness's discovery adapter declares one or more [`WatchSpec`]s: a
//! directory on disk where its store lives and an optional list of filenames to
//! react to. Because a harness may never have run yet when Lever starts at boot,
//! [`StoreWatcher`] watches the deepest existing ancestor of any missing
//! directory and automatically promotes the watch as directories are created (or
//! re-arms on an ancestor if a watched directory is removed).

use crowbar_fs::inotify::{ANCESTOR_MASK, Inotify, deepest_existing_dir};
use std::collections::HashMap;
use std::io;
use std::os::fd::RawFd;
use std::path::PathBuf;

/// One directory a harness stores sessions in, and optionally which filenames
/// inside it signal a change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WatchSpec {
    /// Target directory (may not exist yet when Lever starts).
    pub dir: PathBuf,
    /// If non-empty, only events for entries whose filename equals one of these
    /// strings trigger a change. If empty, any file event in `dir` triggers a
    /// change.
    pub filenames: Vec<String>,
}

impl WatchSpec {
    pub fn directory(dir: PathBuf) -> Self {
        Self {
            dir,
            filenames: Vec::new(),
        }
    }

    pub fn files(dir: PathBuf, filenames: Vec<String>) -> Self {
        Self { dir, filenames }
    }
}

struct TargetState {
    spec: WatchSpec,
    /// Currently watched path (either `spec.dir` or its deepest existing ancestor).
    watched_path: Option<PathBuf>,
    /// True when `watched_path == Some(spec.dir)`.
    at_target: bool,
    wd: Option<libc::c_int>,
}

/// Non-blocking Linux `inotify` watcher usable directly in `poll(2)`.
pub struct StoreWatcher {
    inotify: Inotify,
    targets: Vec<TargetState>,
    /// Maps an active `inotify` watch descriptor to the target indices using it.
    by_wd: HashMap<i32, Vec<usize>>,
}

/// What changes a store. Closing a file written to is not watched: every
/// write was told as it was made, and a process that only opened its store
/// to read it, as a one-shot listing does, closes it as it ends.
const TARGET_MASK: u32 =
    libc::IN_MODIFY | libc::IN_CREATE | libc::IN_MOVED_TO | libc::IN_DELETE | libc::IN_DELETE_SELF | libc::IN_MOVE_SELF;

impl StoreWatcher {
    /// Creates an `inotify` watcher for `specs`. Returns `Ok(None)` when `specs`
    /// is empty so Lever allocates no descriptor when nothing is watched.
    pub fn new(specs: Vec<WatchSpec>) -> io::Result<Option<Self>> {
        if specs.is_empty() {
            return Ok(None);
        }
        let inotify = Inotify::new()?;
        let targets = specs
            .into_iter()
            .map(|spec| TargetState {
                spec,
                watched_path: None,
                at_target: false,
                wd: None,
            })
            .collect();
        let mut watcher = Self {
            inotify,
            targets,
            by_wd: HashMap::new(),
        };
        let _ = watcher.rearm_all();
        Ok(Some(watcher))
    }

    pub fn fd(&self) -> RawFd {
        self.inotify.raw_fd()
    }

    /// Drains all pending `inotify` events and returns `true` if any watched
    /// store changed (or a watched directory was newly created).
    pub fn drain_changed(&mut self) -> bool {
        let mut changed = false;
        let mut needs_rearm = false;

        loop {
            let batch = self.inotify.read(64 * 1024);
            if batch.overflowed {
                changed = true;
                needs_rearm = true;
            }
            for event in &batch.events {
                let Some(indices) = self.by_wd.get(&event.wd) else {
                    continue;
                };
                for &idx in indices {
                    let target = &self.targets[idx];
                    let reaction = event.reaction(target.at_target, &target.spec.filenames);
                    changed |= reaction.changed;
                    needs_rearm |= reaction.rearm;
                }
            }
            if !batch.more {
                break;
            }
        }

        if needs_rearm && self.rearm_all() {
            changed = true;
        }
        changed
    }

    /// Ensures every target watches either its exact directory or the deepest
    /// existing ancestor. Returns `true` if any target promoted to its exact
    /// directory (which may already contain newly-created store files).
    ///
    /// Loops until the deepest existing directory after the watch is added
    /// matches what was watched, closing the TOCTOU window where a nested
    /// child directory is created between `deepest_existing_dir` and the
    /// watch being added on its parent.
    fn rearm_all(&mut self) -> bool {
        let mut promoted = false;
        for _ in 0..16 {
            let mut desired: Vec<(usize, PathBuf, bool)> = Vec::with_capacity(self.targets.len());
            for (idx, target) in self.targets.iter().enumerate() {
                if let Some((path, at_target)) = deepest_existing_dir(&target.spec.dir) {
                    desired.push((idx, path, at_target));
                }
            }

            let mut new_wds: HashMap<PathBuf, (libc::c_int, u32)> = HashMap::new();
            for &(idx, ref path, at_target) in &desired {
                let mask = if at_target { TARGET_MASK } else { ANCESTOR_MASK };
                let entry = new_wds.entry(path.clone()).or_insert((-1, 0));
                entry.1 |= mask;
                if at_target && !self.targets[idx].at_target {
                    promoted = true;
                }
            }

            let old_wds: Vec<libc::c_int> = self.by_wd.keys().copied().collect();
            let mut active_wds: HashMap<libc::c_int, Vec<usize>> = HashMap::new();

            for (path, (wd_slot, mask)) in &mut new_wds {
                if let Ok(wd) = self.inotify.add_watch(path, *mask) {
                    *wd_slot = wd;
                }
            }

            for target in &mut self.targets {
                target.watched_path = None;
                target.at_target = false;
                target.wd = None;
            }

            for (idx, path, at_target) in desired {
                if let Some(&(wd, _)) = new_wds.get(&path)
                    && wd >= 0
                {
                    let target = &mut self.targets[idx];
                    target.watched_path = Some(path);
                    target.at_target = at_target;
                    target.wd = Some(wd);
                    active_wds.entry(wd).or_default().push(idx);
                }
            }

            for old_wd in old_wds {
                if !active_wds.contains_key(&old_wd) {
                    self.inotify.rm_watch(old_wd);
                }
            }

            self.by_wd = active_wds;

            // Re-check deepest existing dir after adding watches to close the creation TOCTOU window.
            let settled = self.targets.iter().all(|t| {
                let current = deepest_existing_dir(&t.spec.dir).map(|(p, _)| p);
                current == t.watched_path
            });
            if settled {
                break;
            }
        }
        promoted
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sys;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "crowbar-lever-watcher-{tag}-{}-{}",
            std::process::id(),
            sys::random_hex(4)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn watches_existing_directory_and_filters_by_filename() {
        let dir = temp_dir("filter");
        let spec = WatchSpec::files(dir.clone(), vec!["store.db".to_string(), "store.db-wal".to_string()]);
        let mut watcher = StoreWatcher::new(vec![spec]).unwrap().unwrap();
        assert!(!watcher.drain_changed());

        std::fs::write(dir.join("unrelated.log"), "noise").unwrap();
        assert!(!watcher.drain_changed(), "unrelated files must not trigger a change");

        std::fs::write(dir.join("store.db-wal"), "frame").unwrap();
        assert!(watcher.drain_changed(), "matching filename must trigger a change");
        assert!(!watcher.drain_changed(), "drain clears pending events");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn promotes_watch_when_missing_nested_directory_appears_and_rearms_after_removal() {
        let root = temp_dir("promote");
        let nested = root.join("share/harness");
        let spec = WatchSpec::files(nested.clone(), vec!["sessions.db".to_string()]);
        let mut watcher = StoreWatcher::new(vec![spec]).unwrap().unwrap();
        assert!(!watcher.drain_changed());

        std::fs::create_dir_all(&nested).unwrap();
        assert!(
            watcher.drain_changed(),
            "creating the watched target directory must promote the watch and signal change"
        );

        std::fs::write(nested.join("sessions.db"), "v1").unwrap();
        assert!(watcher.drain_changed());

        // Wait up to 5s for IN_DELETE_SELF because inherited fds in parallel test forks delay kernel notification.
        let held = std::fs::File::open(&nested).unwrap();
        std::fs::remove_dir_all(&nested).unwrap();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(50));
            drop(held);
        });
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while watcher.targets[0].at_target && std::time::Instant::now() < deadline {
            let _ = watcher.drain_changed();
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        assert!(
            !watcher.targets[0].at_target,
            "the removed directory's watch must move to its parent"
        );

        std::fs::create_dir_all(&nested).unwrap();
        assert!(watcher.drain_changed());
        std::fs::write(nested.join("sessions.db"), "v2").unwrap();
        assert!(watcher.drain_changed());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_kernel_queue_overflow_is_a_change_and_leaves_the_watch_in_place() {
        let queue_limit: usize = std::fs::read_to_string("/proc/sys/fs/inotify/max_queued_events")
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        let dir = temp_dir("overflow");
        let spec = WatchSpec::files(dir.clone(), vec!["store.db".to_string()]);
        let mut watcher = StoreWatcher::new(vec![spec]).unwrap().unwrap();

        let noise = dir.join("noise");
        for _ in 0..8 {
            std::fs::File::create(&noise).unwrap();
            std::fs::remove_file(&noise).unwrap();
        }
        assert!(!watcher.drain_changed(), "noise that fits the queue is no change");

        for _ in 0..queue_limit {
            std::fs::File::create(&noise).unwrap();
            std::fs::remove_file(&noise).unwrap();
        }
        assert!(
            watcher.drain_changed(),
            "events were lost, and a store file may have been among them"
        );
        assert!(!watcher.drain_changed());

        std::fs::write(dir.join("store.db"), "v1").unwrap();
        assert!(watcher.drain_changed(), "the watch is still in place after an overflow");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn concurrent_nested_directory_creation_never_misses_promotion() {
        for round in 0..25 {
            let root = temp_dir(&format!("race-{round}"));
            let nested = root.join("a/b/c/store");
            let spec = WatchSpec::directory(nested.clone());
            let mut watcher = StoreWatcher::new(vec![spec]).unwrap().unwrap();
            let target = nested.clone();
            let creator = std::thread::spawn(move || {
                std::fs::create_dir_all(&target).unwrap();
                std::fs::write(target.join("sessions.json"), "[]").unwrap();
            });
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
            let mut saw_change = false;
            while std::time::Instant::now() < deadline {
                if watcher.drain_changed() {
                    saw_change = true;
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            creator.join().unwrap();
            assert!(saw_change, "round {round} missed promotion during concurrent creation");
            let _ = std::fs::remove_dir_all(&root);
        }
    }
}
