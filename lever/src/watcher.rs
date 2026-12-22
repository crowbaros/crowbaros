//! Generic, harness-agnostic Linux `inotify` watcher for harness session stores.
//!
//! Each harness's discovery adapter declares one or more [`Target`]s: a
//! directory on disk where its store lives and an optional list of filenames to
//! react to. Because a harness may never have run yet when Lever starts at boot,
//! [`StoreWatcher`] watches the deepest existing ancestor of any missing
//! directory and automatically promotes the watch as directories are created (or
//! re-arms on an ancestor if a watched directory is removed).

use crowbar_fs::dir_watcher::{DirWatcher, Target};
use std::io;
use std::os::fd::RawFd;

/// Non-blocking Linux `inotify` watcher usable directly in `poll(2)`.
pub struct StoreWatcher {
    watcher: DirWatcher,
    targets: Vec<Target>,
}

const WRITE_EVENTS: u32 = libc::IN_MODIFY | libc::IN_MOVED_TO;
const TARGET_MASK: u32 = WRITE_EVENTS | libc::IN_CREATE | libc::IN_DELETE | libc::IN_DELETE_SELF | libc::IN_MOVE_SELF;

impl StoreWatcher {
    /// Creates an `inotify` watcher for `targets`. Returns `Ok(None)` when
    /// `targets` is empty so Lever allocates no descriptor when nothing is
    /// watched.
    pub fn new(targets: Vec<Target>) -> io::Result<Option<Self>> {
        Self::watch(targets, false)
    }

    pub(crate) fn watch(targets: Vec<Target>, separate_writes: bool) -> io::Result<Option<Self>> {
        if targets.is_empty() {
            return Ok(None);
        }
        let mask = if separate_writes {
            TARGET_MASK | libc::IN_OPEN | libc::IN_CLOSE_WRITE
        } else {
            TARGET_MASK
        };
        let (watcher, _) = DirWatcher::replacing(targets.clone(), mask)?;
        Ok(Some(Self { watcher, targets }))
    }

    /// What the watcher was made to watch.
    pub fn targets(&self) -> &[Target] {
        &self.targets
    }

    pub(crate) fn covers(&self, targets: &[Target]) -> bool {
        self.targets == targets && (0..targets.len()).all(|index| self.watcher.at_target(index))
    }

    pub fn fd(&self) -> RawFd {
        self.watcher.raw_fd()
    }

    /// Drains all pending `inotify` events and returns `true` if any watched
    /// store changed (or a watched directory was newly created). An open
    /// or close alone never counts as a change.
    pub fn drain_changed(&mut self) -> bool {
        self.drain_write_count().is_some()
    }

    pub(crate) fn drain_write_count(&mut self) -> Option<usize> {
        let (drained, writes) = self.watcher.drain_counting(TARGET_MASK, WRITE_EVENTS);
        drained.changed.then_some(writes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sys;
    use std::ffi::OsStr;
    use std::fs::{self, DirBuilder, File, OpenOptions, Permissions};
    use std::io::Write;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    use std::path::{Path, PathBuf};
    use std::process::{Command, Output};
    use std::time::{Duration, Instant};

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
        let spec = Target {
            dir: dir.clone(),
            filenames: vec!["store.db".to_string(), "store.db-wal".to_string()],
        };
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
        let spec = Target {
            dir: nested.clone(),
            filenames: vec!["sessions.db".to_string()],
        };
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
        while watcher.watcher.at_target(0) && std::time::Instant::now() < deadline {
            let _ = watcher.drain_changed();
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        assert!(
            !watcher.watcher.at_target(0),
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
        let spec = Target {
            dir: dir.clone(),
            filenames: vec!["store.db".to_string()],
        };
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
            let spec = Target {
                dir: nested.clone(),
                filenames: Vec::new(),
            };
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

    const STORE: &str = "store.db";
    const CHILD_ROOT: &str = "CROWBAR_LEVER_WATCH_SEQUENCE_ROOT";

    fn watching(dir: &Path) -> StoreWatcher {
        watching_all(vec![Target {
            dir: dir.to_path_buf(),
            filenames: vec![STORE.to_string()],
        }])
    }

    fn watching_all(targets: Vec<Target>) -> StoreWatcher {
        StoreWatcher::new(targets).unwrap().unwrap()
    }

    fn drain_once_readable(watcher: &mut StoreWatcher) -> bool {
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut fds = [libc::pollfd {
            fd: watcher.fd(),
            events: libc::POLLIN,
            revents: 0,
        }];
        while sys::poll(&mut fds, 100).unwrap() == 0 {
            assert!(
                Instant::now() < deadline,
                "no event reached the watcher within five seconds"
            );
        }
        watcher.drain_changed()
    }

    fn changed_within_five_seconds(watcher: &mut StoreWatcher) -> bool {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if watcher.drain_changed() {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn save(path: &Path) {
        let mut file = File::create(path).unwrap();
        file.lock().unwrap();
        file.write_all(b"{}").unwrap();
        drop(file);
        let probe = File::open(path).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while probe.try_lock().is_err() {
            assert!(Instant::now() < deadline, "the file stayed open for five seconds");
            std::thread::sleep(Duration::from_millis(1));
        }
        probe.unlock().unwrap();
    }

    fn queue_limit() -> usize {
        fs::read_to_string("/proc/sys/fs/inotify/max_queued_events")
            .unwrap()
            .trim()
            .parse()
            .unwrap()
    }

    fn add_entries(dir: &Path, label: &str, count: usize) {
        for i in 0..count {
            File::create(dir.join(format!("{label}-{i}"))).unwrap();
        }
    }

    fn unreadable_dir(path: &Path) -> bool {
        DirBuilder::new().mode(0o000).create(path).unwrap();
        fs::read_dir(path).is_err()
    }

    fn make_readable(path: &Path) {
        fs::set_permissions(path, Permissions::from_mode(0o755)).unwrap();
    }

    fn run_this_test_in_a_child(test: &str, root: &Path) -> Output {
        let module = module_path!().split_once("::").unwrap().1;
        let output = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                &format!("{module}::{test}"),
                "--nocapture",
                "--test-threads=1",
            ])
            .env(CHILD_ROOT, root)
            .output()
            .unwrap();
        assert!(
            output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        output
    }

    #[test]
    fn separate_opens_keep_writes_distinct_without_reporting_a_read_or_close() {
        let dir = temp_dir("open-write");
        let store = dir.join(STORE);
        let mut persistent = File::create(&store).unwrap();
        let spec = Target {
            dir: dir.clone(),
            filenames: vec![STORE.to_string()],
        };
        let mut watcher = StoreWatcher::watch(vec![spec.clone(), spec], true).unwrap().unwrap();
        let mut ordinary = watching(&dir);

        persistent.write_all(b"new").unwrap();
        let mut other = OpenOptions::new().append(true).open(&store).unwrap();
        other.write_all(b"startup").unwrap();
        assert_eq!(watcher.drain_write_count(), Some(2));
        assert!(ordinary.drain_changed());
        drop(other);
        drop(File::open(&store).unwrap());
        drop(OpenOptions::new().write(true).open(&store).unwrap());
        assert_eq!(watcher.drain_write_count(), None);
        let mut poll = [libc::pollfd {
            fd: ordinary.fd(),
            events: libc::POLLIN,
            revents: 0,
        }];
        assert_eq!(sys::poll(&mut poll, 0).unwrap(), 0);

        let mut first = OpenOptions::new().append(true).open(&store).unwrap();
        first.lock().unwrap();
        first.write_all(b"x").unwrap();
        drop(first);
        persistent.lock().unwrap();
        persistent.write_all(b"message").unwrap();
        assert_eq!(watcher.drain_write_count(), Some(2));
        drop(persistent);
        assert!(!watcher.drain_changed());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_creation_and_its_initial_write_count_once_even_on_overlapping_targets() {
        let dir = temp_dir("write-count");
        let store = dir.join(STORE);
        let spec = Target {
            dir: dir.clone(),
            filenames: vec![STORE.to_string()],
        };
        let mut watcher = watching_all(vec![spec.clone(), spec]);
        save(&store);
        assert_eq!(watcher.drain_write_count(), Some(1));
        save(&dir.join("other"));
        assert_eq!(watcher.drain_write_count(), None);
        OpenOptions::new()
            .append(true)
            .open(&store)
            .unwrap()
            .write_all(b"two")
            .unwrap();
        fs::rename(dir.join("other"), &store).unwrap();
        assert_eq!(watcher.drain_write_count(), Some(2));
        fs::remove_file(&store).unwrap();
        assert_eq!(watcher.drain_write_count(), Some(0));
        let mut file = File::create(&store).unwrap();
        assert_eq!(watcher.drain_write_count(), Some(0));
        file.write_all(b"three").unwrap();
        assert_eq!(watcher.drain_write_count(), Some(1));
        assert_eq!(watcher.drain_write_count(), None);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_store_file_is_reported_as_it_is_created_written_renamed_deleted_and_recreated_and_never_as_it_is_closed() {
        let dir = temp_dir("life");
        let store = dir.join(STORE);
        let mut watcher = watching(&dir);
        assert!(!watcher.drain_changed());

        let mut file = File::create(&store).unwrap();
        assert!(watcher.drain_changed(), "the file was created");
        assert!(!watcher.drain_changed(), "a drain takes what it reports");
        file.write_all(b"{}").unwrap();
        assert!(watcher.drain_changed(), "the file was written to");
        drop(file);
        assert!(!watcher.drain_changed(), "closing a file written to is no change");

        drop(File::open(&store).unwrap());
        assert!(!watcher.drain_changed(), "opening the file to read it is no change");
        drop(OpenOptions::new().write(true).open(&store).unwrap());
        assert!(
            !watcher.drain_changed(),
            "opening the file for writing and closing it is no change"
        );

        fs::rename(&store, dir.join("moved.db")).unwrap();
        assert!(!watcher.drain_changed(), "the file renamed away is not reported");
        fs::rename(dir.join("moved.db"), &store).unwrap();
        assert!(watcher.drain_changed(), "a file was renamed to the watched name");

        save(&dir.join("store.db.tmp"));
        assert!(!watcher.drain_changed(), "the temporary file beside it is no change");
        fs::rename(dir.join("store.db.tmp"), &store).unwrap();
        assert!(watcher.drain_changed(), "the temporary file replaced the watched one");

        fs::remove_file(&store).unwrap();
        assert!(watcher.drain_changed(), "the file was deleted");
        save(&store);
        assert!(watcher.drain_changed(), "the file was created again");
        assert!(!watcher.drain_changed());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_entry_of_another_name_is_no_change_unless_its_name_is_not_text() {
        let dir = temp_dir("names");
        let mut watcher = watching(&dir);

        save(&dir.join("other.db"));
        assert!(!watcher.drain_changed());
        fs::create_dir(dir.join("folder")).unwrap();
        assert!(!watcher.drain_changed());
        fs::remove_file(dir.join("other.db")).unwrap();
        assert!(!watcher.drain_changed());

        save(&dir.join(OsStr::from_bytes(b"\xff\xfe")));
        assert!(
            watcher.drain_changed(),
            "a name that is not text is taken for a watched file"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_spec_of_a_whole_directory_reports_every_entry() {
        let dir = temp_dir("whole");
        let mut watcher = watching_all(vec![Target {
            dir: dir.clone(),
            filenames: Vec::new(),
        }]);
        assert!(!watcher.drain_changed());

        save(&dir.join("anything"));
        assert!(watcher.drain_changed());
        fs::create_dir(dir.join("folder")).unwrap();
        assert!(watcher.drain_changed());
        fs::remove_file(dir.join("anything")).unwrap();
        assert!(watcher.drain_changed());
        assert!(!watcher.drain_changed());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_directory_that_appears_one_level_at_a_time_is_a_change_only_once_it_is_there() {
        let root = temp_dir("levels");
        let dir = root.join("a/b/target");
        let mut watcher = watching(&dir);
        assert!(!watcher.drain_changed());

        save(&root.join(STORE));
        assert!(
            !watcher.drain_changed(),
            "a file of the watched name in an ancestor is no change"
        );
        fs::create_dir(root.join("a")).unwrap();
        assert!(!watcher.drain_changed(), "the grandparent appearing is no change");
        fs::create_dir(root.join("a/b")).unwrap();
        assert!(!watcher.drain_changed(), "the parent appearing is no change");
        save(&root.join("a/b").join(STORE));
        assert!(!watcher.drain_changed());

        fs::create_dir(&dir).unwrap();
        assert!(watcher.drain_changed(), "the directory appearing is a change");
        assert!(!watcher.drain_changed());
        save(&dir.join(STORE));
        assert!(watcher.drain_changed());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_directory_that_appears_with_its_file_already_inside_is_one_change() {
        let root = temp_dir("inside");
        let dir = root.join("a/b/target");
        let mut watcher = watching(&dir);

        fs::create_dir_all(&dir).unwrap();
        save(&dir.join(STORE));
        assert!(watcher.drain_changed());
        assert!(
            !watcher.drain_changed(),
            "the file written before the watch moved is not told again"
        );
        save(&dir.join(STORE));
        assert!(watcher.drain_changed());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_path_that_is_a_file_is_followed_once_a_directory_takes_its_place() {
        let root = temp_dir("file");
        let dir = root.join("target");
        fs::write(&dir, "").unwrap();
        let mut watcher = watching(&dir);
        assert!(!watcher.drain_changed());

        fs::remove_file(&dir).unwrap();
        assert!(!watcher.drain_changed());
        fs::create_dir(&dir).unwrap();
        assert!(watcher.drain_changed());
        save(&dir.join(STORE));
        assert!(watcher.drain_changed());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_directory_renamed_away_is_a_change_and_the_one_that_takes_its_place_is_followed() {
        let root = temp_dir("renamed");
        let dir = root.join("target");
        fs::create_dir(&dir).unwrap();
        let mut watcher = watching(&dir);

        let first = root.join("first");
        fs::rename(&dir, &first).unwrap();
        assert!(watcher.drain_changed(), "the directory was renamed away");
        save(&first.join(STORE));
        assert!(!watcher.drain_changed(), "the renamed directory is no longer watched");

        fs::create_dir(&dir).unwrap();
        assert!(watcher.drain_changed(), "a directory appeared in its place");
        save(&dir.join(STORE));
        assert!(watcher.drain_changed());

        let second = root.join("second");
        fs::rename(&dir, &second).unwrap();
        fs::create_dir(&dir).unwrap();
        assert!(
            watcher.drain_changed(),
            "renamed away and replaced between two drains is one change"
        );
        save(&second.join(STORE));
        assert!(!watcher.drain_changed());
        save(&dir.join(STORE));
        assert!(watcher.drain_changed(), "the replacement is the one watched");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_directory_deleted_and_made_again_between_two_drains_is_one_change() {
        let root = temp_dir("remade");
        let dir = root.join("target");
        fs::create_dir(&dir).unwrap();
        let mut watcher = watching(&dir);

        fs::remove_dir(&dir).unwrap();
        fs::create_dir(&dir).unwrap();
        assert!(drain_once_readable(&mut watcher));
        assert!(!watcher.drain_changed());
        save(&dir.join(STORE));
        assert!(watcher.drain_changed(), "the new directory is watched");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_watched_ancestor_deleted_and_made_again_is_no_change_until_the_directory_appears() {
        let root = temp_dir("ancestor");
        let parent = root.join("a/b");
        let dir = parent.join("target");
        fs::create_dir_all(&parent).unwrap();
        let mut watcher = watching(&dir);
        assert!(!watcher.drain_changed());

        fs::remove_dir(&parent).unwrap();
        assert!(
            !drain_once_readable(&mut watcher),
            "the watched ancestor being deleted is no change"
        );
        save(&root.join("a").join(STORE));
        assert!(!watcher.drain_changed());
        fs::create_dir(&parent).unwrap();
        assert!(!watcher.drain_changed(), "the ancestor appearing again is no change");
        fs::create_dir(&dir).unwrap();
        assert!(watcher.drain_changed());
        save(&dir.join(STORE));
        assert!(watcher.drain_changed());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_watched_ancestor_renamed_away_is_left_for_the_path_it_had() {
        let root = temp_dir("ancestor-renamed");
        let parent = root.join("a");
        let dir = parent.join("target");
        fs::create_dir(&parent).unwrap();
        let mut watcher = watching(&dir);

        let renamed = root.join("z");
        fs::rename(&parent, &renamed).unwrap();
        assert!(!watcher.drain_changed());
        fs::create_dir(renamed.join("target")).unwrap();
        assert!(
            !watcher.drain_changed(),
            "a directory of the same name under the renamed ancestor is not the one watched for"
        );
        fs::create_dir(&parent).unwrap();
        assert!(!watcher.drain_changed());
        fs::create_dir(&dir).unwrap();
        assert!(watcher.drain_changed());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn an_overflow_while_an_ancestor_is_watched_is_a_change_and_the_directory_is_still_followed() {
        let root = temp_dir("ancestor-overflow");
        let parent = root.join("a");
        let dir = parent.join("target");
        fs::create_dir(&parent).unwrap();
        let mut watcher = watching(&dir);

        add_entries(&parent, "few", 8);
        assert!(!watcher.drain_changed(), "entries that fit the queue are no change");

        add_entries(&parent, "many", queue_limit() + 1);
        assert!(watcher.drain_changed(), "events were lost");
        assert!(!watcher.drain_changed());

        fs::create_dir(&dir).unwrap();
        assert!(
            watcher.drain_changed(),
            "the ancestor is still watched after an overflow"
        );
        save(&dir.join(STORE));
        assert!(watcher.drain_changed());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn an_overflow_that_hides_the_directory_appearing_leaves_the_directory_watched() {
        let root = temp_dir("hidden-overflow");
        let parent = root.join("a");
        let dir = parent.join("target");
        fs::create_dir(&parent).unwrap();
        let mut watcher = watching(&dir);

        add_entries(&parent, "many", queue_limit() + 1);
        fs::create_dir(&dir).unwrap();
        assert!(watcher.drain_changed());
        assert!(!watcher.drain_changed());
        save(&dir.join(STORE));
        assert!(
            watcher.drain_changed(),
            "the directory was found though its event was lost"
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_directory_that_cannot_be_watched_is_a_change_once_and_leaves_the_watcher_with_no_watch() {
        let root = temp_dir("refused");
        let dir = root.join("target");
        let mut watcher = watching(&dir);

        if !unreadable_dir(&dir) {
            let _ = fs::remove_dir_all(&root);
            return;
        }
        assert!(
            watcher.drain_changed(),
            "the directory appearing is a change though its watch was refused"
        );
        make_readable(&dir);
        assert!(!watcher.drain_changed(), "nothing tells the watcher it may read it now");
        save(&dir.join(STORE));
        assert!(!watcher.drain_changed(), "the directory is not watched");

        save(&root.join("beside"));
        assert!(!watcher.drain_changed(), "the ancestor is no longer watched either");
        save(&dir.join(STORE));
        assert!(!watcher.drain_changed());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_replacement_that_cannot_be_watched_leaves_the_watcher_with_no_watch() {
        let root = temp_dir("refused-replacement");
        let dir = root.join("target");
        fs::create_dir(&dir).unwrap();
        let mut watcher = watching(&dir);

        let renamed = root.join("renamed");
        fs::rename(&dir, &renamed).unwrap();
        if !unreadable_dir(&dir) {
            let _ = fs::remove_dir_all(&root);
            return;
        }
        assert!(watcher.drain_changed(), "the directory was renamed away");
        save(&renamed.join(STORE));
        assert!(!watcher.drain_changed(), "the renamed directory is no longer watched");

        make_readable(&dir);
        save(&dir.join(STORE));
        assert!(!watcher.drain_changed(), "the replacement is not watched");
        fs::remove_file(renamed.join(STORE)).unwrap();
        fs::remove_dir(&renamed).unwrap();
        save(&root.join("beside"));
        save(&dir.join(STORE));
        assert!(!watcher.drain_changed(), "nothing places the watch again");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_refused_watch_writes_nothing_to_standard_error() {
        if let Some(root) = std::env::var_os(CHILD_ROOT) {
            let root = Path::new(&root);
            let dir = root.join("target");
            let mut watcher = watching(&dir);
            if !unreadable_dir(&dir) {
                return;
            }
            assert!(watcher.drain_changed());
            make_readable(&dir);
            return;
        }

        let root = temp_dir("refused-quiet");
        let output = run_this_test_in_a_child("a_refused_watch_writes_nothing_to_standard_error", &root);
        assert_eq!(String::from_utf8(output.stderr).unwrap(), "");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn an_ancestor_whose_parent_was_swapped_is_left_for_the_one_at_its_path_at_its_next_event() {
        let root = temp_dir("swapped");
        let parent = root.join("p/a");
        let dir = parent.join("target");
        fs::create_dir_all(&parent).unwrap();
        let mut watcher = watching(&dir);

        fs::rename(root.join("p"), root.join("q")).unwrap();
        fs::create_dir_all(&parent).unwrap();
        assert!(!watcher.drain_changed(), "no event tells of the swap");
        let swapped = root.join("q/a");
        save(&swapped.join("first"));
        assert!(!watcher.drain_changed());

        fs::create_dir(&dir).unwrap();
        assert!(
            watcher.drain_changed(),
            "the swapped ancestor's event moved the watch to the one at its path"
        );
        save(&dir.join(STORE));
        assert!(watcher.drain_changed());
        save(&swapped.join("second"));
        assert!(!watcher.drain_changed());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_relative_directory_with_no_ancestor_left_is_left_with_no_watch() {
        if let Some(root) = std::env::var_os(CHILD_ROOT) {
            std::env::set_current_dir(&root).unwrap();

            fs::create_dir("a").unwrap();
            let mut following = watching(Path::new("a/target"));
            fs::rename("a", "z").unwrap();
            assert!(!following.drain_changed());
            fs::create_dir("a").unwrap();
            assert!(!following.drain_changed());
            save(Path::new("z/entry"));
            assert!(!following.drain_changed());
            fs::create_dir("a/target").unwrap();
            assert!(
                !following.drain_changed(),
                "the watch on the renamed ancestor was dropped"
            );

            fs::create_dir("held").unwrap();
            let mut held = watching(Path::new("held"));
            fs::rename("held", "gone").unwrap();
            assert!(held.drain_changed(), "the directory was renamed away");
            save(&Path::new("gone").join(STORE));
            assert!(!held.drain_changed(), "the renamed directory is no longer watched");
            return;
        }

        let root = temp_dir("relative");
        run_this_test_in_a_child(
            "a_relative_directory_with_no_ancestor_left_is_left_with_no_watch",
            &root,
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn stores_under_one_directory_are_each_followed_from_the_ancestor_they_share() {
        let root = temp_dir("siblings");
        let shared = root.join("s");
        let (one, two) = (shared.join("one"), shared.join("two"));
        fs::create_dir(&shared).unwrap();
        let mut watcher = watching_all(vec![
            Target {
                dir: one.clone(),
                filenames: vec![STORE.to_string()],
            },
            Target {
                dir: two.clone(),
                filenames: vec![STORE.to_string()],
            },
        ]);
        assert!(!watcher.drain_changed());

        fs::create_dir(&one).unwrap();
        assert!(watcher.drain_changed(), "the first store's directory appeared");
        save(&one.join(STORE));
        assert!(watcher.drain_changed());
        save(&one.join("other.db"));
        assert!(!watcher.drain_changed());
        save(&shared.join(STORE));
        assert!(
            !watcher.drain_changed(),
            "a file of the watched name in the shared ancestor is no change"
        );

        fs::create_dir(&two).unwrap();
        assert!(watcher.drain_changed(), "the second store's directory appeared");
        save(&two.join(STORE));
        assert!(watcher.drain_changed());
        assert!(!watcher.drain_changed());

        fs::remove_file(one.join(STORE)).unwrap();
        assert!(watcher.drain_changed());
        fs::remove_file(one.join("other.db")).unwrap();
        assert!(!watcher.drain_changed());
        fs::remove_dir(&one).unwrap();
        assert!(
            changed_within_five_seconds(&mut watcher),
            "the first store's directory was removed"
        );
        save(&two.join(STORE));
        assert!(watcher.drain_changed(), "the second store is still watched");
        fs::create_dir(&one).unwrap();
        assert!(watcher.drain_changed(), "the first store's directory appeared again");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn two_specs_of_one_directory_each_report_their_own_names() {
        let root = temp_dir("same-dir");
        let dir = root.join("store");
        let mut watcher = watching_all(vec![
            Target {
                dir: dir.clone(),
                filenames: vec!["a.db".to_string()],
            },
            Target {
                dir: dir.clone(),
                filenames: vec!["b.db".to_string()],
            },
        ]);

        fs::create_dir(&dir).unwrap();
        assert!(watcher.drain_changed(), "the directory both specs name appeared");
        assert!(!watcher.drain_changed());
        save(&dir.join("a.db"));
        assert!(watcher.drain_changed());
        save(&dir.join("b.db"));
        assert!(watcher.drain_changed());
        save(&dir.join("c.db"));
        assert!(!watcher.drain_changed());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_store_inside_another_watched_directory_shares_its_watch_until_its_own_directory_appears() {
        let root = temp_dir("nested");
        let outer = root.join("s");
        let inner = outer.join("inner/store");
        fs::create_dir(&outer).unwrap();
        let mut watcher = watching_all(vec![
            Target {
                dir: outer.clone(),
                filenames: Vec::new(),
            },
            Target {
                dir: inner.clone(),
                filenames: vec![STORE.to_string()],
            },
        ]);
        assert!(!watcher.drain_changed());

        fs::create_dir(outer.join("inner")).unwrap();
        assert!(
            watcher.drain_changed(),
            "an entry appeared in the directory watched whole"
        );
        fs::create_dir(&inner).unwrap();
        assert!(watcher.drain_changed(), "the inner store's directory appeared");
        save(&inner.join(STORE));
        assert!(watcher.drain_changed());
        save(&inner.join("other.db"));
        assert!(!watcher.drain_changed());
        save(&outer.join("anything"));
        assert!(watcher.drain_changed());

        fs::remove_file(inner.join(STORE)).unwrap();
        assert!(watcher.drain_changed());
        fs::remove_file(inner.join("other.db")).unwrap();
        assert!(!watcher.drain_changed());
        fs::remove_dir(&inner).unwrap();
        assert!(
            changed_within_five_seconds(&mut watcher),
            "the inner store's directory was removed"
        );
        fs::remove_dir(outer.join("inner")).unwrap();
        assert!(
            watcher.drain_changed(),
            "an entry was removed from the directory watched whole"
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn stores_under_different_directories_are_followed_apart() {
        let root = temp_dir("apart");
        let near = root.join("x/store");
        let far = root.join("y/deep/store");
        fs::create_dir_all(&near).unwrap();
        let mut watcher = watching_all(vec![
            Target {
                dir: near.clone(),
                filenames: vec!["near.db".to_string()],
            },
            Target {
                dir: far.clone(),
                filenames: vec!["far.db".to_string()],
            },
        ]);
        assert!(!watcher.drain_changed());

        save(&near.join("near.db"));
        assert!(watcher.drain_changed());
        fs::create_dir(root.join("y")).unwrap();
        assert!(!watcher.drain_changed());
        fs::create_dir(root.join("y/deep")).unwrap();
        assert!(!watcher.drain_changed());
        save(&near.join("near.db"));
        assert!(
            watcher.drain_changed(),
            "the first store is watched while the second is followed"
        );
        fs::create_dir(&far).unwrap();
        assert!(watcher.drain_changed(), "the second store's directory appeared");
        save(&far.join("far.db"));
        assert!(watcher.drain_changed());
        save(&far.join("near.db"));
        assert!(!watcher.drain_changed(), "each directory reports its own names");
        save(&near.join("far.db"));
        assert!(!watcher.drain_changed());

        fs::remove_file(near.join("near.db")).unwrap();
        assert!(watcher.drain_changed());
        fs::remove_file(near.join("far.db")).unwrap();
        assert!(!watcher.drain_changed());
        fs::remove_dir(&near).unwrap();
        assert!(
            changed_within_five_seconds(&mut watcher),
            "the first store's directory was removed"
        );
        save(&far.join("far.db"));
        assert!(watcher.drain_changed(), "the second store is still watched");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn an_overflow_is_a_change_for_every_store_and_each_is_still_followed() {
        let root = temp_dir("overflow-many");
        let shared = root.join("s");
        let (one, two) = (shared.join("one"), shared.join("two"));
        fs::create_dir_all(&one).unwrap();
        let mut watcher = watching_all(vec![
            Target {
                dir: one.clone(),
                filenames: vec![STORE.to_string()],
            },
            Target {
                dir: two.clone(),
                filenames: vec![STORE.to_string()],
            },
        ]);

        add_entries(&shared, "many", queue_limit() + 1);
        assert!(watcher.drain_changed(), "events were lost");
        assert!(!watcher.drain_changed());
        save(&one.join(STORE));
        assert!(watcher.drain_changed(), "the store that was there is still watched");
        fs::create_dir(&two).unwrap();
        assert!(watcher.drain_changed(), "the store that was not is still followed");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_store_whose_watch_was_refused_is_watched_once_another_store_places_the_watches_again() {
        let root = temp_dir("refused-among-many");
        let (open, closed) = (root.join("open"), root.join("closed"));
        fs::create_dir(&open).unwrap();
        let mut watcher = watching_all(vec![
            Target {
                dir: open.clone(),
                filenames: vec![STORE.to_string()],
            },
            Target {
                dir: closed.clone(),
                filenames: vec![STORE.to_string()],
            },
        ]);

        if !unreadable_dir(&closed) {
            let _ = fs::remove_dir_all(&root);
            return;
        }
        assert!(
            watcher.drain_changed(),
            "the directory appearing is a change though its watch was refused"
        );
        save(&open.join(STORE));
        assert!(watcher.drain_changed(), "the other store is still watched");

        make_readable(&closed);
        save(&root.join("beside"));
        save(&closed.join(STORE));
        assert!(!watcher.drain_changed(), "the refused store has no watch");

        fs::remove_file(open.join(STORE)).unwrap();
        assert!(watcher.drain_changed());
        fs::remove_dir(&open).unwrap();
        assert!(
            changed_within_five_seconds(&mut watcher),
            "the other store's directory was removed"
        );
        save(&closed.join(STORE));
        assert!(
            watcher.drain_changed(),
            "placing the watches again took in the store refused before"
        );

        let _ = fs::remove_dir_all(&root);
    }
}
