use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::*;
use crate::appearance::{AppearancePaths, AppearanceSetArgs, TextSize, apply};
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
fn catalog_watcher_reports_personal_designs_without_an_appearance_save() {
    let (root, paths) = temp_paths("catalog-only");
    let store = paths.theme_store();
    let (tx, rx) = std::sync::mpsc::channel();
    let handle = AppearanceWatcher::spawn_with_catalog(paths, move |snapshot| tx.send(snapshot).is_ok()).unwrap();
    store
        .save_custom_theme(
            "Harbor",
            crowbar_theme::builtin::nord().colors,
            crowbar_theme::Appearance::Dark,
            &[],
        )
        .unwrap();
    let snapshot = rx.recv_timeout(Duration::from_secs(20)).unwrap();
    assert_eq!(snapshot.revision.unwrap().choice().revision(), 0);
    assert!(!store.appearance_directory().exists());
    drop(handle);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn catalog_watcher_reports_a_replacement_folder_without_an_intermediate_empty_store() {
    let (root, paths) = temp_paths("replacement");
    let publish = |px: u8| {
        apply(
            &paths,
            &AppearanceSetArgs {
                text_size: TextSize::new(px),
                ..Default::default()
            }
            .into(),
        )
        .unwrap()
        .appearance
    };
    assert_eq!(publish(15).revision, 1);
    let (send, receive) = std::sync::mpsc::channel();
    let (resume, paused) = std::sync::mpsc::channel();
    let timeout = Duration::from_secs(5);
    let mut first = true;
    let handle = AppearanceWatcher::spawn_with_catalog(paths.clone(), move |snapshot| {
        send.send(snapshot.appearance).is_ok() && (!std::mem::take(&mut first) || paused.recv_timeout(timeout).is_ok())
    })
    .unwrap();
    let before = publish(16);
    assert_eq!(receive.recv_timeout(timeout).unwrap().unwrap(), before);
    fs::rename(paths.theme_store().appearance_directory(), root.join("prior")).unwrap();
    let after = publish(18);
    assert!(after.revision < before.revision);
    resume.send(()).unwrap();
    let observed = receive.recv_timeout(timeout);
    drop(handle);
    fs::remove_dir_all(root).unwrap();
    assert_eq!(observed.unwrap().unwrap(), after);
}

#[test]
fn watcher_detects_first_save_and_subsequent_reduced_motion_only_change() {
    let (root, paths) = temp_paths("first-and-motion");
    let (handle, rx) = AppearanceWatcher::spawn(paths.clone()).unwrap();

    apply(
        &paths,
        &AppearanceSetArgs {
            theme: Some("nullkeel-light".into()),
            wallpaper: Some("nightwatch.png".into()),
            ..Default::default()
        }
        .into(),
    )
    .unwrap();

    let snap1 = rx
        .recv_timeout(Duration::from_secs(20))
        .expect("watcher should report initial save");
    let app1 = snap1.appearance.unwrap();
    assert_eq!(app1.theme_id, "nullkeel-light");
    assert_eq!(app1.selected_background.as_deref(), Some("nightwatch.png"));
    assert_eq!(snap1.active_theme.theme_id, "nullkeel-light");

    apply(
        &paths,
        &AppearanceSetArgs {
            reduced_motion: Some(false),
            ..Default::default()
        }
        .into(),
    )
    .unwrap();

    let snap2 = rx
        .recv_timeout(Duration::from_secs(20))
        .expect("watcher should report reduced_motion change");
    let app2 = snap2.appearance.unwrap();
    assert_eq!(app2.theme_id, "nullkeel-light");
    assert!(!app2.reduced_motion);

    drop(handle);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn both_watchers_observe_the_first_commit_while_the_writer_still_holds_the_lock() {
    use crowbar_theme::store::DesktopChange;
    let (root, paths) = temp_paths("first-commit");
    let store = paths.theme_store();
    let mut writer = store.lock_appearance().unwrap();
    let mut watcher = AppearanceWatcher::new(paths.clone()).unwrap();
    let (handle, rx) = AppearanceWatcher::spawn(paths.clone()).unwrap();
    assert!(!store.appearance_directory().exists());
    writer
        .publish(DesktopChange {
            theme: Some(&crowbar_theme::builtin::nullkeel_dark()),
            ..Default::default()
        })
        .unwrap();
    for snapshot in [
        watcher.wait_change(Duration::from_secs(20)).unwrap(),
        rx.recv_timeout(Duration::from_secs(20)).unwrap(),
    ] {
        assert_eq!(snapshot.revision.unwrap().choice(), writer.current());
    }
    drop(writer);
    assert!(watcher.wait_change(Duration::from_millis(120)).is_none());
    assert!(rx.try_recv().is_err());
    drop(handle);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn watching_a_published_choice_skips_unlock_and_observes_the_next_revision() {
    use crowbar_theme::store::DesktopChange;
    let (root, paths) = temp_paths("published-during-startup");
    let store = paths.theme_store();
    store.apply_theme("nord", None).unwrap();
    let mut writer = store.lock_appearance().unwrap();
    let (handle, rx) = AppearanceWatcher::spawn(paths.clone()).unwrap();
    let mut watcher = AppearanceWatcher::new(paths.clone()).unwrap();
    assert!(watcher.wait_change(Duration::from_millis(120)).is_none());
    assert!(rx.try_recv().is_err());
    writer
        .publish(DesktopChange {
            theme: Some(&crowbar_theme::builtin::tokyo_night()),
            ..Default::default()
        })
        .unwrap();
    for snapshot in [
        watcher.wait_change(Duration::from_secs(20)).unwrap(),
        rx.recv_timeout(Duration::from_secs(20)).unwrap(),
    ] {
        assert_eq!(snapshot.revision.unwrap().choice(), writer.current());
        assert_eq!(snapshot.active_theme.theme_id, "tokyo-night");
    }
    drop(writer);
    assert!(watcher.wait_change(Duration::from_millis(120)).is_none());
    assert!(rx.try_recv().is_err());
    drop(handle);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn replacing_an_existing_personal_photo_delivers_a_new_revision() {
    use crate::appearance::{load_for_edit, set_personal_wallpaper};
    let (root, paths) = temp_paths("changed-photo");
    let (start, _) = load_for_edit(&paths).unwrap();
    set_personal_wallpaper(&paths, &start, (1, 1), 1, 1, &[1; 4]).unwrap();
    let (first, _) = load_for_edit(&paths).unwrap();
    assert!(start.choice().wallpaper_info().is_none());
    assert!(first.choice().wallpaper_info().is_some());
    let mut watcher = AppearanceWatcher::new(paths.clone()).unwrap();
    set_personal_wallpaper(&paths, &first, (1, 1), 1, 1, &[2; 4]).unwrap();
    let snapshot = watcher.wait_change(Duration::from_secs(20)).unwrap();
    assert!(snapshot.appearance.unwrap().custom_wallpaper);
    let second = snapshot.revision.unwrap();
    assert_ne!(second, first);
    assert_eq!(second, load_for_edit(&paths).unwrap().0);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn watcher_rearms_when_config_dir_is_replaced_in_place() {
    let (root, paths) = temp_paths("dir-replaced");
    apply(
        &paths,
        &AppearanceSetArgs {
            theme: Some("nullkeel-light".into()),
            ..Default::default()
        }
        .into(),
    )
    .unwrap();

    let mut watcher = AppearanceWatcher::new(paths.clone()).unwrap();

    let moved = root.join("xdg/crowbaros-old");
    fs::rename(paths.config_dir(), &moved).unwrap();
    fs::create_dir_all(paths.config_dir()).unwrap();

    // Drain any timing-dependent IN_MOVE_SELF snapshot before testing writes to the new directory.
    let _ = watcher.wait_change(Duration::from_millis(200));

    apply(
        &paths,
        &AppearanceSetArgs {
            theme: Some("warm-paper".into()),
            ..Default::default()
        }
        .into(),
    )
    .unwrap();

    let snap = watcher
        .wait_change(Duration::from_secs(20))
        .expect("watcher must observe writes inside replacement directory");
    assert_eq!(snap.appearance.unwrap().theme_id, "warm-paper");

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
        .recv_timeout(Duration::from_secs(20))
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
        .recv_timeout(Duration::from_secs(20))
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

#[test]
fn appearance_watcher_reports_a_damaged_reference_and_its_recovery() {
    let (root, paths) = temp_paths("active-reference");
    apply(
        &paths,
        &AppearanceSetArgs {
            theme: Some("nullkeel-light".into()),
            ..Default::default()
        }
        .into(),
    )
    .unwrap();
    let mut watcher = AppearanceWatcher::new(paths.clone()).unwrap();
    let store = paths.theme_store();
    let reference = store.active_path();
    let committed = fs::read(&reference).unwrap();
    fs::write(&reference, b"partial").unwrap();
    let damaged = watcher.wait_change(Duration::from_secs(20)).unwrap();
    let error = damaged.revision.unwrap_err();
    assert_eq!(error.kind, crate::ErrorKind::CorruptState);
    assert_eq!(damaged.appearance.unwrap_err(), error);
    assert_eq!(damaged.active_theme, crowbar_theme::ActiveTheme::fallback());
    fs::write(&reference, committed).unwrap();
    let restored = watcher.wait_change(Duration::from_secs(20)).unwrap();
    assert_eq!(restored.appearance.unwrap().theme_id, "nullkeel-light");
    assert_eq!(restored.active_theme.theme_id, "nullkeel-light");
    assert_eq!(restored.revision.unwrap().choice().revision(), 1);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_late_revision_never_moves_an_open_draft_backwards() {
    let (root, paths) = temp_paths("old-event");
    let store = paths.theme_store();
    store.apply_theme("nord", None).unwrap();
    let head = store.active_path();
    let stale = fs::read(&head).unwrap();
    store.apply_theme("tokyo-night", None).unwrap();
    let mut watcher = AppearanceWatcher::new(paths).unwrap();
    let current = fs::read(&head).unwrap();
    fs::write(&head, &stale).unwrap();
    assert!(watcher.wait_change(Duration::from_millis(200)).is_none());
    fs::write(&head, "broken").unwrap();
    assert!(watcher.wait_change(Duration::from_secs(20)).unwrap().revision.is_err());
    fs::write(&head, stale).unwrap();
    assert!(watcher.wait_change(Duration::from_millis(200)).is_none());
    fs::write(&head, current).unwrap();
    store.apply_theme("warm-paper", None).unwrap();
    let change = watcher.wait_change(Duration::from_secs(20)).unwrap();
    assert_eq!(change.revision.unwrap().choice().revision(), 3);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn idle_art_watcher_follows_first_save_external_changes_corruption_and_disable() {
    use crate::idle_art::{self, IdleArtPaths, IdleArtSettings};

    let root = tempfile::tempdir().unwrap();
    let paths = IdleArtPaths::in_home(root.path());
    let (tx, rx) = std::sync::mpsc::channel();
    let _watch = IdleArtWatcher::spawn_with(paths.clone(), move |snapshot| tx.send(snapshot).is_ok()).unwrap();
    let read = || rx.recv_timeout(Duration::from_secs(20)).unwrap().settings;
    for fixed in [false, true] {
        let settings = IdleArtSettings {
            fixed,
            ..Default::default()
        };
        idle_art::set(&paths, &settings).unwrap();
        assert_eq!(read().unwrap(), Some(settings));
    }
    crowbar_fs::write_private_atomic(&paths.idle_path(), b"{").unwrap();
    assert!(read().is_err());
    idle_art::disable(&paths).unwrap();
    assert_eq!(read().unwrap(), None);
}

#[test]
fn the_zone_suggestions_watcher_delivers_the_setting_at_once_and_each_change() {
    use crate::zone_suggestions::{ZoneSuggestionsPaths, ZoneSuggestionsSetArgs, set};
    let dir = tempfile::tempdir().unwrap();
    let paths = ZoneSuggestionsPaths::in_dir(dir.path().join("crowbaros"));
    let (tx, rx) = std::sync::mpsc::channel();
    let _watch =
        super::ZoneSuggestionsWatcher::spawn_with(paths.clone(), move |setting| tx.send(setting).is_ok()).unwrap();
    let heard = || {
        rx.recv_timeout(std::time::Duration::from_secs(30))
            .unwrap()
            .unwrap()
            .enabled
    };
    assert!(heard());
    for enabled in [false, true] {
        set(&paths, &ZoneSuggestionsSetArgs { enabled }).unwrap();
        assert_eq!(heard(), enabled);
    }
}

#[test]
fn the_launcher_entries_watcher_hears_entries_in_every_folder_read_and_icons_and_packs_that_come_later() {
    use crate::apps::IconFolders;

    let root = temp_root("entries");
    let home = root.join("home");
    let system = root.join("system/applications");
    let icons = IconFolders::in_places(
        home.clone(),
        vec![root.join("system/icons")],
        root.join("system/pixmaps"),
    );
    fs::create_dir_all(&system).unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    let handle =
        LauncherEntriesWatcher::spawn_with(&home, vec![system.clone()], &icons, move || tx.send(()).is_ok()).unwrap();
    let heard = |what: &str| {
        rx.recv_timeout(Duration::from_secs(20)).expect(what);
        while rx.recv_timeout(Duration::from_millis(300)).is_ok() {}
    };
    heard("the watch in place");
    let personal = home.join(".local/share/applications");
    let nested = system.join("office/tools");
    for path in [
        system.join("signal.desktop"),
        personal.join("mine.desktop"),
        nested.join("writer.desktop"),
        nested.join("sheets.desktop"),
        home.join(".local/share/icons/hicolor/scalable/apps/mine.svg"),
        root.join("system/icons/hicolor/48x48/apps/signal.png"),
        home.join(".local/share/icons/harbor/index.theme"),
        root.join("system/icons/kettle/index.theme"),
    ] {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "[Desktop Entry]").unwrap();
        heard(&format!("{} written", path.display()));
    }
    for path in [
        nested.join("sheets.desktop"),
        personal.join("mine.desktop"),
        system.join("signal.desktop"),
    ] {
        fs::remove_file(&path).unwrap();
        heard(&format!("{} removed", path.display()));
    }
    fs::write(home.join("letter.txt"), "").unwrap();
    assert!(rx.recv_timeout(Duration::from_millis(300)).is_err());
    drop(handle);
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn a_file_is_heard_of_once_it_is_there_and_each_time_another_takes_its_place() {
    let root = tempfile::tempdir().unwrap();
    let file = root.path().join("db/packages.plist");
    let (tell, told) = std::sync::mpsc::channel();
    let handle = FileWatcher::spawn(file.clone(), move || tell.send(()).is_ok()).unwrap();
    let hears = |wait| told.recv_timeout(wait).is_ok();
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    for text in ["one", "two"] {
        let next = file.with_extension("next");
        fs::write(&next, text).unwrap();
        fs::rename(&next, &file).unwrap();
        assert!(hears(Duration::from_secs(20)), "{text}");
    }
    fs::write(file.with_file_name("lock"), "").unwrap();
    assert!(!hears(Duration::from_millis(200)));
    drop(handle);
}
