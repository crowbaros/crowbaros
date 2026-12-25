// SPDX-License-Identifier: MIT
use std::{
    env,
    fs::{self, DirBuilder, File, Permissions},
    io::Write,
    os::unix::fs::{DirBuilderExt, PermissionsExt},
    process::Command,
    sync::atomic::{AtomicU64, Ordering},
    thread,
    time::{Duration, Instant},
};

use super::*;

const ENTRY_EVENTS: u32 =
    libc::IN_MODIFY | libc::IN_CREATE | libc::IN_MOVED_TO | libc::IN_DELETE | libc::IN_DELETE_SELF | libc::IN_MOVE_SELF;
const WANTED: &str = "wanted";
const CHILD_ROOT: &str = "CROWBAR_FS_DIR_WATCHER_ROOT";

struct Scratch(PathBuf);

impl Scratch {
    fn new(label: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let dir = env::temp_dir().join(format!(
            "crowbar-fs-dir-watcher-{label}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&dir).unwrap();
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Way {
    Keeping,
    Replacing,
}

const BOTH_WAYS: [Way; 2] = [Way::Keeping, Way::Replacing];

fn wanted_in(dir: &Path) -> Target {
    Target {
        dir: dir.to_path_buf(),
        filenames: vec![WANTED.to_string()],
    }
}

fn start(way: Way, dir: &Path, target_mask: u32) -> (DirWatcher, Vec<Unplaced>) {
    match way {
        Way::Keeping => DirWatcher::keeping(wanted_in(dir), target_mask),
        Way::Replacing => DirWatcher::replacing(vec![wanted_in(dir)], target_mask),
    }
    .unwrap()
}

fn watching(way: Way, dir: &Path) -> DirWatcher {
    let (watcher, unplaced) = start(way, dir, ENTRY_EVENTS);
    assert!(unplaced.is_empty());
    watcher
}

fn changed_within_five_seconds(watcher: &mut DirWatcher) -> bool {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if watcher.drain().changed {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        thread::sleep(Duration::from_millis(1));
    }
}

fn close_fully(file: File, path: &Path) {
    drop(file);
    let probe = File::open(path).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while probe.try_lock().is_err() {
        assert!(Instant::now() < deadline, "the file stayed open for five seconds");
        thread::sleep(Duration::from_millis(1));
    }
    probe.unlock().unwrap();
}

fn unreadable_dir(path: &Path) -> bool {
    DirBuilder::new().mode(0o000).create(path).unwrap();
    fs::read_dir(path).is_err()
}

fn make_readable(path: &Path) {
    fs::set_permissions(path, Permissions::from_mode(0o755)).unwrap();
}

fn refusals(unplaced: &[Unplaced]) -> Vec<(&Path, io::ErrorKind)> {
    unplaced
        .iter()
        .map(|refused| (refused.path.as_path(), refused.error.kind()))
        .collect()
}

#[test]
fn either_way_the_watch_moves_down_as_the_directory_appears_and_up_when_it_is_removed() {
    for way in BOTH_WAYS {
        let root = Scratch::new("follow");
        let dir = root.path().join("a/target");
        let mut watcher = watching(way, &dir);
        assert!(!watcher.drain().changed, "{way:?}");
        assert!(!watcher.at_target(0), "{way:?}");

        fs::create_dir(root.path().join("a")).unwrap();
        assert!(!watcher.drain().changed, "{way:?}: an ancestor appearing is no change");
        fs::write(root.path().join("a").join(WANTED), "").unwrap();
        assert!(
            !watcher.drain().changed,
            "{way:?}: a wanted name in an ancestor is no change"
        );
        assert!(!watcher.at_target(0), "{way:?}");

        fs::create_dir(&dir).unwrap();
        assert!(watcher.drain().changed, "{way:?}: the directory appeared");
        assert!(watcher.at_target(0), "{way:?}");
        fs::write(dir.join(WANTED), "").unwrap();
        assert!(watcher.drain().changed, "{way:?}");
        fs::write(dir.join("other"), "").unwrap();
        assert!(
            !watcher.drain().changed,
            "{way:?}: an entry it does not want is no change"
        );

        fs::remove_file(dir.join(WANTED)).unwrap();
        assert!(watcher.drain().changed, "{way:?}");
        fs::remove_file(dir.join("other")).unwrap();
        assert!(!watcher.drain().changed, "{way:?}");
        fs::remove_dir(&dir).unwrap();
        assert!(
            changed_within_five_seconds(&mut watcher),
            "{way:?}: the directory was removed"
        );
        assert!(!watcher.at_target(0), "{way:?}");

        fs::create_dir(&dir).unwrap();
        assert!(watcher.drain().changed, "{way:?}: the directory appeared again");
        assert!(watcher.at_target(0), "{way:?}");
    }
}

#[test]
fn the_target_mask_decides_which_events_of_a_wanted_entry_are_a_change() {
    for (target_mask, closing_is_a_change) in [(ENTRY_EVENTS, false), (ENTRY_EVENTS | libc::IN_CLOSE_WRITE, true)] {
        for way in BOTH_WAYS {
            let root = Scratch::new("mask");
            let wanted = root.path().join(WANTED);
            let (mut watcher, _) = start(way, root.path(), target_mask);

            let mut file = File::create(&wanted).unwrap();
            file.lock().unwrap();
            file.write_all(b"written").unwrap();
            assert!(watcher.drain().changed, "{way:?}");
            close_fully(file, &wanted);
            assert_eq!(watcher.drain().changed, closing_is_a_change, "{way:?}");
        }
    }
}

#[test]
fn a_target_with_no_names_reports_every_entry_of_its_directory() {
    let root = Scratch::new("every");
    let (mut watcher, _) = DirWatcher::replacing(
        vec![Target {
            dir: root.path().to_path_buf(),
            filenames: Vec::new(),
        }],
        ENTRY_EVENTS,
    )
    .unwrap();

    fs::write(root.path().join("anything"), "").unwrap();
    assert!(watcher.drain().changed);
    fs::create_dir(root.path().join("folder")).unwrap();
    assert!(watcher.drain().changed);
    assert!(!watcher.drain().changed, "a drain takes what it reports");
}

#[test]
fn a_drain_counts_each_matching_event_once_across_shared_targets_and_read_batches() {
    let root = Scratch::new("count");
    let dir = root.path();
    let mut first = File::create(dir.join("a".repeat(240))).unwrap();
    let mut second = File::create(dir.join("b".repeat(240))).unwrap();
    let mut overlap = wanted_in(dir);
    overlap.filenames.push("second.db".to_string());
    let (mut watcher, unplaced) = DirWatcher::replacing(
        vec![wanted_in(dir), overlap, wanted_in(dir), wanted_in(&dir.join("missing"))],
        ENTRY_EVENTS,
    )
    .unwrap();
    assert!(unplaced.is_empty());
    let writes = libc::IN_MODIFY | libc::IN_MOVED_TO;
    let mut file = File::create(dir.join(WANTED)).unwrap();
    file.write_all(b"one").unwrap();
    let (drained, count) = watcher.drain_counting(ENTRY_EVENTS, writes);
    assert!(drained.changed);
    assert_eq!(count, Some(1));

    file.write_all(b"two").unwrap();
    for _ in 0..=READ_BOUND / 256 {
        first.write_all(b"x").unwrap();
        second.write_all(b"x").unwrap();
    }
    fs::write(dir.join("temp"), b"other").unwrap();
    fs::rename(dir.join("temp"), dir.join("second.db")).unwrap();
    let (drained, count) = watcher.drain_counting(ENTRY_EVENTS, writes);
    assert!(drained.changed);
    assert_eq!(count, Some(2));

    first.write_all(b"x").unwrap();
    let (drained, count) = watcher.drain_counting(ENTRY_EVENTS, writes);
    assert!(!drained.changed);
    assert_eq!(count, Some(0));
    fs::create_dir(dir.join("missing")).unwrap();
    let (drained, count) = watcher.drain_counting(0, u32::MAX);
    assert!(drained.changed);
    assert_eq!(count, Some(0));
    assert!(watcher.at_target(3));
}

#[test]
fn filtering_entry_events_preserves_watch_loss_and_promotion() {
    for way in BOTH_WAYS {
        let root = Scratch::new("filtered");
        let dir = root.path().join("target");
        let mut watcher = watching(way, &dir);
        fs::create_dir(&dir).unwrap();
        let (drained, count) = watcher.drain_counting(0, u32::MAX);
        assert!(drained.changed && watcher.at_target(0));
        assert_eq!(count, Some(0));
        fs::write(dir.join(WANTED), b"data").unwrap();
        let (drained, count) = watcher.drain_counting(libc::IN_DELETE, u32::MAX);
        assert!(!drained.changed);
        assert_eq!(count, Some(0));
        fs::rename(&dir, root.path().join("moved")).unwrap();
        let (drained, count) = watcher.drain_counting(0, u32::MAX);
        assert!(drained.changed && !watcher.at_target(0));
        assert_eq!(count, Some(0));
    }
}

#[test]
fn either_way_an_overflow_is_a_change_and_the_directory_is_still_followed() {
    let limit: usize = fs::read_to_string("/proc/sys/fs/inotify/max_queued_events")
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    for way in BOTH_WAYS {
        let root = Scratch::new("overflow");
        let dir = root.path().join("target");
        let mut watcher = watching(way, &dir);

        for i in 0..=limit {
            File::create(root.path().join(format!("entry-{i}"))).unwrap();
        }
        let (drained, count) = watcher.drain_counting(0, u32::MAX);
        assert_eq!(count, None);
        assert!(drained.changed, "{way:?}: events were lost");
        assert!(drained.unplaced.is_empty(), "{way:?}");
        assert!(!watcher.drain().changed, "{way:?}");

        fs::create_dir(&dir).unwrap();
        assert!(watcher.drain().changed, "{way:?}: the ancestor is still watched");
        fs::write(dir.join(WANTED), "").unwrap();
        assert!(watcher.drain().changed, "{way:?}");
    }
}

#[test]
fn keeping_hands_back_a_refused_watch_once_and_tries_again_at_the_ancestors_next_event() {
    let root = Scratch::new("refused-keeping");
    let dir = root.path().join("target");
    let mut watcher = watching(Way::Keeping, &dir);
    if !unreadable_dir(&dir) {
        return;
    }

    let drained = watcher.drain();
    assert!(!drained.changed, "a directory whose watch was refused is no change");
    assert_eq!(
        refusals(&drained.unplaced),
        vec![(dir.as_path(), io::ErrorKind::PermissionDenied)]
    );
    assert!(!watcher.at_target(0));

    fs::write(root.path().join("first"), "").unwrap();
    let drained = watcher.drain();
    assert!(!drained.changed);
    assert_eq!(
        refusals(&drained.unplaced),
        vec![(dir.as_path(), io::ErrorKind::PermissionDenied)],
        "the ancestor's watch was kept, and its event tried the directory again"
    );

    make_readable(&dir);
    fs::write(root.path().join("second"), "").unwrap();
    let drained = watcher.drain();
    assert!(drained.changed, "the directory is watched now");
    assert!(drained.unplaced.is_empty());
    assert!(watcher.at_target(0));
}

#[test]
fn replacing_hands_back_every_refusal_and_leaves_the_target_without_a_watch() {
    let root = Scratch::new("refused-replacing");
    let dir = root.path().join("target");
    let mut watcher = watching(Way::Replacing, &dir);
    if !unreadable_dir(&dir) {
        return;
    }

    let drained = watcher.drain();
    assert!(
        drained.changed,
        "the directory is there, whether or not its watch could be placed"
    );
    assert_eq!(
        refusals(&drained.unplaced),
        vec![(dir.as_path(), io::ErrorKind::PermissionDenied); PLACE_ATTEMPTS]
    );
    assert!(!watcher.at_target(0));

    make_readable(&dir);
    fs::write(root.path().join("beside"), "").unwrap();
    fs::write(dir.join(WANTED), "").unwrap();
    let drained = watcher.drain();
    assert!(!drained.changed, "the ancestor's watch was not kept");
    assert!(drained.unplaced.is_empty());
}

#[test]
fn a_watch_refused_at_the_start_is_handed_back_with_the_watcher() {
    let root = Scratch::new("refused-start");
    let dir = root.path().join("target");
    if !unreadable_dir(&dir) {
        return;
    }

    let (_, kept) = start(Way::Keeping, &dir, ENTRY_EVENTS);
    assert_eq!(refusals(&kept), vec![(dir.as_path(), io::ErrorKind::PermissionDenied)]);
    let (_, replaced) = start(Way::Replacing, &dir, ENTRY_EVENTS);
    assert_eq!(
        refusals(&replaced),
        vec![(dir.as_path(), io::ErrorKind::PermissionDenied); PLACE_ATTEMPTS]
    );

    make_readable(&dir);
}

#[test]
fn keeping_stays_on_an_ancestor_whose_parent_was_swapped_and_replacing_moves_to_the_one_at_its_path() {
    for way in BOTH_WAYS {
        let root = Scratch::new("swapped");
        let parent = root.path().join("p/a");
        let dir = parent.join("target");
        fs::create_dir_all(&parent).unwrap();
        let mut watcher = watching(way, &dir);

        fs::rename(root.path().join("p"), root.path().join("q")).unwrap();
        fs::create_dir_all(&parent).unwrap();
        fs::write(root.path().join("q/a/first"), "").unwrap();
        assert!(!watcher.drain().changed, "{way:?}");

        fs::create_dir(&dir).unwrap();
        assert_eq!(watcher.drain().changed, way == Way::Replacing, "{way:?}");
        fs::write(root.path().join("q/a/second"), "").unwrap();
        assert_eq!(
            watcher.drain().changed,
            way == Way::Keeping,
            "{way:?}: the swapped ancestor's next event is where keeping finds the directory"
        );
        assert!(watcher.at_target(0), "{way:?}");
    }
}

#[test]
fn keeping_holds_its_watch_when_no_ancestor_is_left_and_replacing_drops_it() {
    if let Some(root) = env::var_os(CHILD_ROOT) {
        env::set_current_dir(&root).unwrap();
        for way in BOTH_WAYS {
            let kept = way == Way::Keeping;
            let (ancestor, renamed) = (format!("{way:?}-a"), format!("{way:?}-z"));
            fs::create_dir(&ancestor).unwrap();
            let mut following = watching(way, &Path::new(&ancestor).join("target"));
            fs::rename(&ancestor, &renamed).unwrap();
            assert!(!following.drain().changed, "{way:?}");
            fs::create_dir(&ancestor).unwrap();
            fs::write(Path::new(&renamed).join("entry"), "").unwrap();
            assert!(!following.drain().changed, "{way:?}");
            fs::create_dir(Path::new(&ancestor).join("target")).unwrap();
            assert_eq!(following.drain().changed, kept, "{way:?}");

            let (held, gone) = (format!("{way:?}-held"), format!("{way:?}-gone"));
            fs::create_dir(&held).unwrap();
            let mut holding = watching(way, Path::new(&held));
            fs::rename(&held, &gone).unwrap();
            assert!(holding.drain().changed, "{way:?}: the directory was renamed away");
            fs::write(Path::new(&gone).join(WANTED), "").unwrap();
            assert_eq!(holding.drain().changed, kept, "{way:?}");
        }
        return;
    }

    let root = Scratch::new("relative");
    let test = "dir_watcher::tests::keeping_holds_its_watch_when_no_ancestor_is_left_and_replacing_drops_it";
    let output = Command::new(env::current_exe().unwrap())
        .args(["--exact", test, "--nocapture", "--test-threads=1"])
        .env(CHILD_ROOT, root.path())
        .output()
        .unwrap();
    assert!(
        output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn targets_that_resolve_to_one_directory_share_its_watch_and_each_reports_its_own_names() {
    let root = Scratch::new("shared");
    let outer = root.path().join("s");
    let inner = outer.join("inner");
    fs::create_dir(&outer).unwrap();
    let (mut watcher, unplaced) = DirWatcher::replacing(
        vec![
            Target {
                dir: outer.clone(),
                filenames: vec!["outer.db".to_string()],
            },
            wanted_in(&inner),
            Target {
                dir: inner.clone(),
                filenames: vec!["second.db".to_string()],
            },
        ],
        ENTRY_EVENTS,
    )
    .unwrap();
    assert!(unplaced.is_empty());
    assert_eq!(
        [watcher.at_target(0), watcher.at_target(1), watcher.at_target(2)],
        [true, false, false]
    );
    assert!(
        !watcher.at_target(3),
        "a target that was never given is on no directory"
    );

    fs::write(outer.join(WANTED), "").unwrap();
    assert!(
        !watcher.drain().changed,
        "the inner targets' name in the directory they share as an ancestor is no change"
    );
    fs::write(outer.join("outer.db"), "").unwrap();
    assert!(watcher.drain().changed);

    fs::create_dir(&inner).unwrap();
    assert!(watcher.drain().changed, "the directory two targets name appeared");
    assert_eq!(
        [watcher.at_target(0), watcher.at_target(1), watcher.at_target(2)],
        [true, true, true]
    );
    fs::write(inner.join(WANTED), "").unwrap();
    assert!(watcher.drain().changed);
    fs::write(inner.join("second.db"), "").unwrap();
    assert!(watcher.drain().changed);
    fs::write(inner.join("outer.db"), "").unwrap();
    assert!(!watcher.drain().changed);
    fs::write(outer.join("outer.db"), "").unwrap();
    assert!(watcher.drain().changed, "the outer target kept its watch");
}

#[test]
fn replacing_the_targets_keeps_pending_events_at_the_root_and_follows_new_children() {
    let root = Scratch::new("targets");
    let nested = root.path().join("child");
    fs::create_dir(&nested).unwrap();
    let mut watcher = watching(Way::Replacing, root.path());
    let fd = watcher.raw_fd();
    fs::write(root.path().join(WANTED), "").unwrap();
    let unplaced = watcher.replace_targets(vec![wanted_in(root.path()), wanted_in(&nested)]);
    assert!(unplaced.is_empty());
    assert_eq!(watcher.raw_fd(), fd);
    assert!(watcher.drain().changed);
    assert!(!watcher.drain().changed);

    fs::write(nested.join(WANTED), "").unwrap();
    assert!(watcher.drain().changed);
    assert!(watcher.replace_targets(vec![wanted_in(root.path())]).is_empty());
    fs::remove_file(nested.join(WANTED)).unwrap();
    assert!(!watcher.drain().changed);
}

#[test]
fn an_idle_snapshot_reader_waits_once_until_shutdown() {
    use std::sync::mpsc::{self, RecvTimeoutError};

    struct IdleReader {
        source: DirWatcher,
        waiting: mpsc::Sender<()>,
    }

    impl AsFd for IdleReader {
        fn as_fd(&self) -> BorrowedFd<'_> {
            self.source.as_fd()
        }
    }

    impl ChangeSource for IdleReader {
        fn drain_changed(&mut self) -> io::Result<bool> {
            Ok(self.source.drain().changed)
        }
    }

    impl SnapshotWatcher for IdleReader {
        type Snapshot = ();

        fn watcher_mut(&mut self) -> &mut impl ChangeSource {
            self.waiting.send(()).unwrap();
            self
        }

        fn capture_if_changed(&mut self) -> Option<Self::Snapshot> {
            Some(())
        }
    }

    let root = Scratch::new("idle");
    let (waiting, calls) = mpsc::channel();
    let reader = IdleReader {
        source: watching(Way::Replacing, root.path()),
        waiting,
    };
    let handle = reader.watch_in_thread("idle-reader", |()| false).unwrap();
    calls.recv_timeout(Duration::from_secs(30)).unwrap();
    assert_eq!(
        calls.recv_timeout(Duration::from_millis(700)),
        Err(RecvTimeoutError::Timeout)
    );
    drop(handle);
    assert_eq!(
        calls.recv_timeout(Duration::from_secs(30)),
        Err(RecvTimeoutError::Disconnected)
    );
}
