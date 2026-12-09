use std::ffi::OsStr;
use std::fs::{self, DirBuilder, File, OpenOptions, Permissions};
use std::io::Write;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::Path;
use std::process::{Command, Output};
use std::time::{Duration, Instant};

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::io::Errno;

use super::DirFileWatcher;

const WANTED: &str = "wanted.json";
const CHILD_ROOT: &str = "CROWBAR_WATCH_SEQUENCE_ROOT";

fn watching(dir: &Path) -> DirFileWatcher {
    DirFileWatcher::new(dir.to_path_buf(), vec![WANTED.to_string()]).unwrap()
}

fn drain_once_readable(watcher: &mut DirFileWatcher) -> bool {
    let limit = Timespec { tv_sec: 5, tv_nsec: 0 };
    loop {
        let mut fds = [PollFd::new(&*watcher, PollFlags::IN)];
        match poll(&mut fds, Some(&limit)) {
            Err(Errno::INTR) => continue,
            Ok(ready) if ready > 0 => break,
            other => panic!("no event reached the watcher within five seconds: {other:?}"),
        }
    }
    watcher.drain_changed()
}

fn create_held(path: &Path) -> File {
    let file = File::create(path).unwrap();
    file.lock().unwrap();
    file
}

fn close_fully(file: File, path: &Path) {
    drop(file);
    let probe = File::open(path).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while probe.try_lock().is_err() {
        assert!(Instant::now() < deadline, "the file stayed open for five seconds");
        std::thread::sleep(Duration::from_millis(1));
    }
    probe.unlock().unwrap();
}

fn save(path: &Path) {
    let mut file = create_held(path);
    file.write_all(b"{}").unwrap();
    close_fully(file, path);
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
fn a_watched_file_is_reported_as_it_is_created_written_closed_renamed_deleted_and_recreated() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    let wanted = dir.join(WANTED);
    let mut watcher = watching(dir);
    assert!(!watcher.drain_changed());

    let mut file = create_held(&wanted);
    assert!(watcher.drain_changed(), "the file was created");
    assert!(!watcher.drain_changed(), "a drain takes what it reports");
    file.write_all(b"{}").unwrap();
    assert!(watcher.drain_changed(), "the file was written to");
    close_fully(file, &wanted);
    assert!(watcher.drain_changed(), "a file written to was closed");

    drop(File::open(&wanted).unwrap());
    assert!(!watcher.drain_changed(), "opening the file to read it is no change");
    let unwritten = OpenOptions::new().write(true).open(&wanted).unwrap();
    unwritten.lock().unwrap();
    close_fully(unwritten, &wanted);
    assert!(
        watcher.drain_changed(),
        "a file opened for writing was closed, written to or not"
    );

    fs::rename(&wanted, dir.join("moved.json")).unwrap();
    assert!(!watcher.drain_changed(), "the file renamed away is not reported");
    fs::rename(dir.join("moved.json"), &wanted).unwrap();
    assert!(watcher.drain_changed(), "a file was renamed to the watched name");

    save(&dir.join("wanted.json.tmp"));
    assert!(!watcher.drain_changed(), "the temporary file beside it is no change");
    fs::rename(dir.join("wanted.json.tmp"), &wanted).unwrap();
    assert!(watcher.drain_changed(), "the temporary file replaced the watched one");

    fs::remove_file(&wanted).unwrap();
    assert!(watcher.drain_changed(), "the file was deleted");
    save(&wanted);
    assert!(watcher.drain_changed(), "the file was created again");
    assert!(!watcher.drain_changed());
}

#[test]
fn an_entry_of_another_name_is_no_change_unless_its_name_is_not_text() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    let mut watcher = watching(dir);

    fs::write(dir.join("other.json"), "{}").unwrap();
    assert!(!watcher.drain_changed());
    fs::create_dir(dir.join("folder")).unwrap();
    assert!(!watcher.drain_changed());
    fs::remove_file(dir.join("other.json")).unwrap();
    assert!(!watcher.drain_changed());

    save(&dir.join(OsStr::from_bytes(b"\xff\xfe")));
    assert!(
        watcher.drain_changed(),
        "a name that is not text is taken for a watched file"
    );
}

#[test]
fn a_watcher_given_no_names_reports_every_entry() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    let mut watcher = DirFileWatcher::new(dir.to_path_buf(), Vec::new()).unwrap();
    assert!(!watcher.drain_changed());

    save(&dir.join("anything"));
    assert!(watcher.drain_changed());
    fs::create_dir(dir.join("folder")).unwrap();
    assert!(watcher.drain_changed());
    fs::remove_file(dir.join("anything")).unwrap();
    assert!(watcher.drain_changed());
    assert!(!watcher.drain_changed());
}

#[test]
fn a_directory_that_appears_one_level_at_a_time_is_a_change_only_once_it_is_there() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("a/b/target");
    let mut watcher = watching(&dir);
    assert!(!watcher.drain_changed());

    save(&root.path().join(WANTED));
    assert!(
        !watcher.drain_changed(),
        "a file of the watched name in an ancestor is no change"
    );
    fs::create_dir(root.path().join("a")).unwrap();
    assert!(!watcher.drain_changed(), "the grandparent appearing is no change");
    fs::create_dir(root.path().join("a/b")).unwrap();
    assert!(!watcher.drain_changed(), "the parent appearing is no change");
    save(&root.path().join("a/b").join(WANTED));
    assert!(!watcher.drain_changed());

    fs::create_dir(&dir).unwrap();
    assert!(watcher.drain_changed(), "the directory appearing is a change");
    assert!(!watcher.drain_changed());
    save(&dir.join(WANTED));
    assert!(watcher.drain_changed());
}

#[test]
fn a_directory_that_appears_with_its_file_already_inside_is_one_change() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("a/b/target");
    let mut watcher = watching(&dir);

    fs::create_dir_all(&dir).unwrap();
    save(&dir.join(WANTED));
    assert!(watcher.drain_changed());
    assert!(
        !watcher.drain_changed(),
        "the file written before the watch moved is not told again"
    );
    save(&dir.join(WANTED));
    assert!(watcher.drain_changed());
}

#[test]
fn a_path_that_is_a_file_is_followed_once_a_directory_takes_its_place() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("target");
    fs::write(&dir, "").unwrap();
    let mut watcher = watching(&dir);
    assert!(!watcher.drain_changed());

    fs::remove_file(&dir).unwrap();
    assert!(!watcher.drain_changed());
    fs::create_dir(&dir).unwrap();
    assert!(watcher.drain_changed());
    save(&dir.join(WANTED));
    assert!(watcher.drain_changed());
}

#[test]
fn a_directory_renamed_away_is_a_change_and_the_one_that_takes_its_place_is_followed() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("target");
    fs::create_dir(&dir).unwrap();
    let mut watcher = watching(&dir);

    let first = root.path().join("first");
    fs::rename(&dir, &first).unwrap();
    assert!(watcher.drain_changed(), "the directory was renamed away");
    save(&first.join(WANTED));
    assert!(!watcher.drain_changed(), "the renamed directory is no longer watched");

    fs::create_dir(&dir).unwrap();
    assert!(watcher.drain_changed(), "a directory appeared in its place");
    save(&dir.join(WANTED));
    assert!(watcher.drain_changed());

    let second = root.path().join("second");
    fs::rename(&dir, &second).unwrap();
    fs::create_dir(&dir).unwrap();
    assert!(
        watcher.drain_changed(),
        "renamed away and replaced between two drains is one change"
    );
    save(&second.join(WANTED));
    assert!(!watcher.drain_changed());
    save(&dir.join(WANTED));
    assert!(watcher.drain_changed(), "the replacement is the one watched");
}

#[test]
fn a_directory_deleted_and_made_again_between_two_drains_is_one_change() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("target");
    fs::create_dir(&dir).unwrap();
    let mut watcher = watching(&dir);

    fs::remove_dir(&dir).unwrap();
    fs::create_dir(&dir).unwrap();
    assert!(drain_once_readable(&mut watcher));
    assert!(!watcher.drain_changed());
    save(&dir.join(WANTED));
    assert!(watcher.drain_changed(), "the new directory is watched");
}

#[test]
fn a_watched_ancestor_deleted_and_made_again_is_no_change_until_the_directory_appears() {
    let root = tempfile::tempdir().unwrap();
    let parent = root.path().join("a/b");
    let dir = parent.join("target");
    fs::create_dir_all(&parent).unwrap();
    let mut watcher = watching(&dir);
    assert!(!watcher.drain_changed());

    fs::remove_dir(&parent).unwrap();
    assert!(
        !drain_once_readable(&mut watcher),
        "the watched ancestor being deleted is no change"
    );
    save(&root.path().join("a").join(WANTED));
    assert!(!watcher.drain_changed());
    fs::create_dir(&parent).unwrap();
    assert!(!watcher.drain_changed(), "the ancestor appearing again is no change");
    fs::create_dir(&dir).unwrap();
    assert!(watcher.drain_changed());
    save(&dir.join(WANTED));
    assert!(watcher.drain_changed());
}

#[test]
fn a_watched_ancestor_renamed_away_is_left_for_the_path_it_had() {
    let root = tempfile::tempdir().unwrap();
    let parent = root.path().join("a");
    let dir = parent.join("target");
    fs::create_dir(&parent).unwrap();
    let mut watcher = watching(&dir);

    let renamed = root.path().join("z");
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
}

#[test]
fn an_overflow_while_an_ancestor_is_watched_is_a_change_and_the_directory_is_still_followed() {
    let root = tempfile::tempdir().unwrap();
    let parent = root.path().join("a");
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
    save(&dir.join(WANTED));
    assert!(watcher.drain_changed());
}

#[test]
fn an_overflow_that_hides_the_directory_appearing_leaves_the_directory_watched() {
    let root = tempfile::tempdir().unwrap();
    let parent = root.path().join("a");
    let dir = parent.join("target");
    fs::create_dir(&parent).unwrap();
    let mut watcher = watching(&dir);

    add_entries(&parent, "many", queue_limit() + 1);
    fs::create_dir(&dir).unwrap();
    assert!(watcher.drain_changed());
    assert!(!watcher.drain_changed());
    save(&dir.join(WANTED));
    assert!(
        watcher.drain_changed(),
        "the directory was found though its event was lost"
    );
}

#[test]
fn a_directory_that_cannot_be_watched_is_no_change_and_is_tried_again_at_the_ancestors_next_event() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("target");
    let mut watcher = watching(&dir);

    if !unreadable_dir(&dir) {
        return;
    }
    assert!(
        !watcher.drain_changed(),
        "a directory whose watch was refused is not reported"
    );
    make_readable(&dir);
    assert!(!watcher.drain_changed(), "nothing tells the watcher it may read it now");
    save(&dir.join(WANTED));
    assert!(!watcher.drain_changed(), "the directory is still not watched");

    fs::write(root.path().join("beside"), "").unwrap();
    assert!(
        watcher.drain_changed(),
        "the ancestor was kept, and its next event places the watch"
    );
    save(&dir.join(WANTED));
    assert!(watcher.drain_changed());
}

#[test]
fn a_replacement_that_cannot_be_watched_leaves_the_watch_on_the_directory_renamed_away() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("target");
    fs::create_dir(&dir).unwrap();
    let mut watcher = watching(&dir);

    let renamed = root.path().join("renamed");
    fs::rename(&dir, &renamed).unwrap();
    if !unreadable_dir(&dir) {
        return;
    }
    assert!(watcher.drain_changed(), "the directory was renamed away");
    save(&renamed.join(WANTED));
    assert!(
        watcher.drain_changed(),
        "the watch refused for the replacement left the old one in place"
    );

    make_readable(&dir);
    save(&dir.join(WANTED));
    assert!(!watcher.drain_changed(), "the replacement is not watched yet");

    fs::remove_file(renamed.join(WANTED)).unwrap();
    assert!(watcher.drain_changed());
    fs::remove_dir(&renamed).unwrap();
    assert!(
        drain_once_readable(&mut watcher),
        "losing the old watch is a change, and places the watch again"
    );
    save(&dir.join(WANTED));
    assert!(watcher.drain_changed(), "the replacement is watched now");
}

#[test]
fn each_refused_watch_is_one_line_on_standard_error() {
    if let Some(root) = std::env::var_os(CHILD_ROOT) {
        let root = Path::new(&root);
        let dir = root.join("target");
        let mut watcher = watching(&dir);
        if !unreadable_dir(&dir) {
            return;
        }
        assert!(!watcher.drain_changed());
        fs::write(root.join("beside"), "").unwrap();
        assert!(!watcher.drain_changed());
        make_readable(&dir);
        fs::write(root.join("again"), "").unwrap();
        assert!(watcher.drain_changed());
        return;
    }

    let root = tempfile::tempdir().unwrap();
    let probe = root.path().join("probe");
    let refused = unreadable_dir(&probe);
    make_readable(&probe);
    if !refused {
        return;
    }
    let output = run_this_test_in_a_child("each_refused_watch_is_one_line_on_standard_error", root.path());
    let line = format!(
        "crowbar-actions: failed to add inotify watch for {}: Permission denied (os error 13)\n",
        root.path().join("target").display()
    );
    assert_eq!(String::from_utf8(output.stderr).unwrap(), format!("{line}{line}"));
}

#[test]
fn an_ancestor_whose_parent_was_swapped_keeps_its_watch_until_its_next_event_finds_the_directory() {
    let root = tempfile::tempdir().unwrap();
    let parent = root.path().join("p/a");
    let dir = parent.join("target");
    fs::create_dir_all(&parent).unwrap();
    let mut watcher = watching(&dir);

    fs::rename(root.path().join("p"), root.path().join("q")).unwrap();
    fs::create_dir_all(&parent).unwrap();
    assert!(!watcher.drain_changed(), "no event tells of the swap");
    let swapped = root.path().join("q/a");
    fs::write(swapped.join("first"), "").unwrap();
    assert!(!watcher.drain_changed());

    fs::create_dir(&dir).unwrap();
    assert!(
        !watcher.drain_changed(),
        "the watch is still on the ancestor that was swapped away"
    );
    save(&dir.join(WANTED));
    assert!(!watcher.drain_changed());

    fs::write(swapped.join("second"), "").unwrap();
    assert!(
        watcher.drain_changed(),
        "the swapped ancestor's next event finds the directory"
    );
    save(&dir.join(WANTED));
    assert!(watcher.drain_changed());
}

#[test]
fn a_relative_directory_with_no_ancestor_left_keeps_the_watch_it_had() {
    if let Some(root) = std::env::var_os(CHILD_ROOT) {
        std::env::set_current_dir(&root).unwrap();

        fs::create_dir("a").unwrap();
        let mut following = watching(Path::new("a/target"));
        fs::rename("a", "z").unwrap();
        assert!(!following.drain_changed());
        fs::create_dir("a").unwrap();
        assert!(!following.drain_changed());
        fs::write("z/entry", "").unwrap();
        assert!(!following.drain_changed());
        fs::create_dir("a/target").unwrap();
        assert!(
            following.drain_changed(),
            "the renamed ancestor's event placed the watch on the new one"
        );

        fs::create_dir("held").unwrap();
        let mut held = watching(Path::new("held"));
        fs::rename("held", "gone").unwrap();
        assert!(held.drain_changed(), "the directory was renamed away");
        save(&Path::new("gone").join(WANTED));
        assert!(
            held.drain_changed(),
            "with nowhere to move the watch, the renamed directory is still reported"
        );
        return;
    }

    let root = tempfile::tempdir().unwrap();
    run_this_test_in_a_child(
        "a_relative_directory_with_no_ancestor_left_keeps_the_watch_it_had",
        root.path(),
    );
}
