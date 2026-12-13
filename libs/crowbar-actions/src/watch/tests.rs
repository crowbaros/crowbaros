use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::*;
use crate::appearance::{AppearancePaths, AppearanceSetArgs, Theme, Wallpaper, set};
use crate::input::InputPaths;
use crate::power::PowerPaths;

static SEQ: AtomicU64 = AtomicU64::new(0);

fn temp_paths(label: &str) -> (PathBuf, AppearancePaths) {
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let id = SEQ.fetch_add(1, Ordering::Relaxed);
    let root = std::env::temp_dir().join(format!("cb-actions-watch-{label}-{}-{stamp}-{id}", std::process::id()));
    let cfg = root.join("xdg/crowbaros");
    let sys = root.join("system-themes");
    fs::create_dir_all(&sys).unwrap();
    // Deliberately do NOT create `cfg` yet to test ancestor promotion.
    let paths = AppearancePaths::in_dir(cfg, sys);
    (root, paths)
}

#[test]
fn watcher_detects_first_save_and_subsequent_reduced_motion_only_change() {
    let (root, paths) = temp_paths("first-and-motion");
    let (handle, rx) = AppearanceWatcher::spawn(paths.clone()).unwrap();

    set(
        &paths,
        &AppearanceSetArgs {
            theme: Some(Theme::Light),
            wallpaper: Some(Wallpaper::Nightwatch),
            ..Default::default()
        },
    )
    .unwrap();

    let snap1 = rx
        .recv_timeout(Duration::from_secs(2))
        .expect("watcher should report initial save");
    let app1 = snap1.appearance.unwrap();
    assert_eq!(app1.theme, Theme::Light);
    assert_eq!(app1.wallpaper, Wallpaper::Nightwatch);
    assert_eq!(snap1.active_theme.theme_id, "nullkeel-light");

    set(
        &paths,
        &AppearanceSetArgs {
            reduced_motion: Some(false),
            ..Default::default()
        },
    )
    .unwrap();

    let snap2 = rx
        .recv_timeout(Duration::from_secs(2))
        .expect("watcher should report reduced_motion change");
    let app2 = snap2.appearance.unwrap();
    assert_eq!(app2.theme, Theme::Light);
    assert!(!app2.reduced_motion);

    drop(handle);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn a_watcher_that_started_during_a_long_save_recovers_without_another_file_change() {
    let (root, paths) = temp_paths("startup-lock");
    set(
        &paths,
        &AppearanceSetArgs {
            theme: Some(Theme::Light),
            ..Default::default()
        },
    )
    .unwrap();
    let lock = fs::File::open(paths.config_dir().join("appearance.lock")).unwrap();
    lock.lock().unwrap();
    let (mut watcher, (handle, rx)) = std::thread::scope(|scope| {
        let spawned = scope.spawn(|| AppearanceWatcher::spawn(paths.clone()).unwrap());
        (AppearanceWatcher::new(paths.clone()).unwrap(), spawned.join().unwrap())
    });
    drop(lock);
    let snapshot = watcher.wait_change(Duration::from_secs(2)).unwrap();
    assert_eq!(snapshot.revision.unwrap().theme_id(), "nullkeel-light");
    let snapshot = rx.recv_timeout(Duration::from_secs(2)).unwrap();
    assert_eq!(snapshot.revision.unwrap().theme_id(), "nullkeel-light");
    assert!(rx.recv_timeout(Duration::from_millis(150)).is_err());
    drop(handle);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn replacing_an_existing_personal_photo_delivers_a_new_revision() {
    use crate::appearance::{load_for_edit, set_personal_wallpaper};
    let (root, paths) = temp_paths("changed-photo");
    let (start, _) = load_for_edit(&paths).unwrap();
    set_personal_wallpaper(&paths, &start, 1, 1, &[1; 4]).unwrap();
    let (first, _) = load_for_edit(&paths).unwrap();
    assert!(!start.legacy_appearance().custom_wallpaper);
    assert!(first.legacy_appearance().custom_wallpaper);
    let mut watcher = AppearanceWatcher::new(paths.clone()).unwrap();
    set_personal_wallpaper(&paths, &first, 1, 1, &[2; 4]).unwrap();
    let snapshot = watcher.wait_change(Duration::from_secs(2)).unwrap();
    assert!(snapshot.appearance.unwrap().custom_wallpaper);
    let second = snapshot.revision.unwrap();
    assert_ne!(second, first);
    assert_eq!(second, load_for_edit(&paths).unwrap().0);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn watcher_rearms_when_config_dir_is_replaced_in_place() {
    let (root, paths) = temp_paths("dir-replaced");
    set(
        &paths,
        &AppearanceSetArgs {
            theme: Some(Theme::Light),
            ..Default::default()
        },
    )
    .unwrap();

    let mut watcher = AppearanceWatcher::new(paths.clone()).unwrap();

    let moved = root.join("xdg/crowbaros-old");
    fs::rename(paths.config_dir(), &moved).unwrap();
    fs::create_dir_all(paths.config_dir()).unwrap();

    // Drain any timing-dependent IN_MOVE_SELF snapshot before testing writes to the new directory.
    let _ = watcher.wait_change(Duration::from_millis(200));

    set(
        &paths,
        &AppearanceSetArgs {
            theme: Some(Theme::WarmPaper),
            ..Default::default()
        },
    )
    .unwrap();

    let snap = watcher
        .wait_change(Duration::from_secs(2))
        .expect("watcher must observe writes inside replacement directory");
    assert_eq!(snap.appearance.unwrap().theme, Theme::WarmPaper);

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn input_and_power_watchers_detect_initial_creation_and_updates() {
    use crate::fulcrum::SocketFulcrumBridge;
    use crate::input::{self, InputSetArgs};
    use crate::power::{self, PowerSetArgs};

    let (root, app_paths) = temp_paths("input-power");
    let input_paths = InputPaths::in_dir(app_paths.config_dir().to_path_buf());
    let power_paths = PowerPaths::in_dir(app_paths.config_dir().to_path_buf());
    let offline = SocketFulcrumBridge::disabled();

    let (input_handle, input_rx) = InputWatcher::spawn(input_paths.clone()).unwrap();
    let (power_handle, power_rx) = PowerWatcher::spawn(power_paths.clone()).unwrap();

    input::set_with(
        &input_paths,
        &InputSetArgs {
            layout: Some("gb".into()),
            natural_scroll: Some(true),
            ..Default::default()
        },
        &offline,
    )
    .unwrap();

    let is = input_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("input watcher should report first write")
        .settings
        .unwrap()
        .unwrap();
    assert_eq!(is.layout, "gb");
    assert!(is.natural_scroll);

    power::set_with(
        &power_paths,
        &PowerSetArgs {
            lock_after_secs: Some(900),
            suspend_after_secs: Some(3600),
        },
        &offline,
    )
    .unwrap();

    let ps = power_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("power watcher should report first write")
        .settings
        .unwrap()
        .unwrap();
    assert_eq!(ps.lock_after_secs, 900);
    assert_eq!(ps.suspend_after_secs, 3600);

    drop(input_handle);
    drop(power_handle);
    let _ = fs::remove_dir_all(&root);
}

fn temp_root(label: &str) -> PathBuf {
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let id = SEQ.fetch_add(1, Ordering::Relaxed);
    let root = std::env::temp_dir().join(format!(
        "cb-actions-dirwatch-{label}-{}-{stamp}-{id}",
        std::process::id()
    ));
    fs::create_dir_all(&root).unwrap();
    root
}

fn changed_within(watcher: &mut DirFileWatcher, timeout: Duration) -> bool {
    let deadline = std::time::Instant::now() + timeout;
    loop {
        if watcher.drain_changed() {
            return true;
        }
        if std::time::Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn dir_file_watcher_reports_only_the_files_it_was_given() {
    let root = temp_root("filter");
    let mut watcher = DirFileWatcher::new(root.clone(), vec!["wanted.json".to_string()]).unwrap();
    assert!(!watcher.drain_changed());

    fs::write(root.join("other.json"), "{}").unwrap();
    assert!(!watcher.drain_changed(), "a file it was not given is no change");

    fs::write(root.join("wanted.json"), "{}").unwrap();
    assert!(watcher.drain_changed());
    assert!(!watcher.drain_changed(), "a drain takes what it reports");

    fs::remove_file(root.join("wanted.json")).unwrap();
    assert!(watcher.drain_changed(), "removing a watched file is a change");

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn dir_file_watcher_follows_a_directory_that_appears_is_removed_and_appears_again() {
    let root = temp_root("follow");
    let dir = root.join("xdg/crowbaros");
    let mut watcher = DirFileWatcher::new(dir.clone(), vec!["wanted.json".to_string()]).unwrap();
    assert!(!watcher.drain_changed());

    fs::create_dir_all(&dir).unwrap();
    assert!(watcher.drain_changed(), "the directory appearing is a change");
    fs::write(dir.join("other.json"), "{}").unwrap();
    assert!(!watcher.drain_changed());
    fs::write(dir.join("wanted.json"), "{}").unwrap();
    assert!(watcher.drain_changed());

    fs::remove_file(dir.join("wanted.json")).unwrap();
    assert!(watcher.drain_changed());
    fs::remove_dir_all(&dir).unwrap();
    assert!(
        changed_within(&mut watcher, Duration::from_secs(5)),
        "the watched directory being removed is a change"
    );

    fs::write(root.join("xdg/wanted.json"), "{}").unwrap();
    assert!(
        !watcher.drain_changed(),
        "a file beside the missing directory is no change"
    );

    fs::create_dir_all(&dir).unwrap();
    assert!(watcher.drain_changed(), "the directory appearing again is a change");
    fs::write(dir.join("wanted.json"), "{}").unwrap();
    assert!(watcher.drain_changed());

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn dir_file_watcher_reports_a_change_when_the_kernel_queue_overflows() {
    let queue_limit: usize = fs::read_to_string("/proc/sys/fs/inotify/max_queued_events")
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    let root = temp_root("overflow");
    let mut watcher = DirFileWatcher::new(root.clone(), vec!["wanted.json".to_string()]).unwrap();

    let noise = root.join("noise");
    for _ in 0..8 {
        fs::File::create(&noise).unwrap();
        fs::remove_file(&noise).unwrap();
    }
    assert!(!watcher.drain_changed(), "noise that fits the queue is no change");

    for _ in 0..queue_limit {
        fs::File::create(&noise).unwrap();
        fs::remove_file(&noise).unwrap();
    }
    assert!(
        watcher.drain_changed(),
        "events were lost, and a watched file may have been among them"
    );
    assert!(!watcher.drain_changed());

    fs::write(root.join("wanted.json"), "{}").unwrap();
    assert!(watcher.drain_changed(), "the watch is still in place after an overflow");

    let _ = fs::remove_dir_all(&root);
}
