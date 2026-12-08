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
