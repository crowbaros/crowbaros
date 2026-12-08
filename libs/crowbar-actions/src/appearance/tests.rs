// SPDX-License-Identifier: MIT

use super::*;
use crate::error::ErrorKind;
use std::cell::Cell;
use std::fs::{self, OpenOptions};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static SEQ: AtomicU64 = AtomicU64::new(0);

struct Fixture {
    root: PathBuf,
    paths: AppearancePaths,
}

impl Fixture {
    fn new(label: &str) -> Self {
        let stamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "cb-actions-appearance-{label}-{}-{stamp}-{id}",
            std::process::id()
        ));
        let config_dir = root.join("xdg/crowbaros");
        let system_dir = root.join("system-themes");
        fs::create_dir_all(&system_dir).unwrap();
        let paths = AppearancePaths::in_dir(config_dir, system_dir);
        Self { root, paths }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

struct FakeMotion {
    reduced: Cell<bool>,
    fail: bool,
}

impl Motion for FakeMotion {
    fn reduced(&self) -> Result<bool, String> {
        Ok(self.reduced.get())
    }
    fn set_reduced(&self, reduced: bool) -> Result<(), String> {
        if self.fail {
            Err("compositor unavailable".into())
        } else {
            self.reduced.set(reduced);
            Ok(())
        }
    }
}

#[test]
fn get_returns_defaults_when_uninitialized_without_creating_files() {
    let fx = Fixture::new("defaults");
    let got = get(&fx.paths).unwrap();
    assert_eq!(
        got,
        Appearance {
            theme: Theme::Dark,
            wallpaper: Wallpaper::SignalFeather,
            studio: false,
            reduced_motion: true,
            custom_wallpaper: false,
        }
    );
    assert!(!fx.paths.appearance_path().exists());
    assert!(!fx.paths.theme_store().current_theme_path().exists());
}

#[test]
fn set_writes_appearance_current_theme_foot_and_gtk_and_roundtrips() {
    let fx = Fixture::new("set-roundtrip");
    let updated = set(
        &fx.paths,
        &AppearanceSetArgs {
            theme: Some(Theme::Light),
            wallpaper: Some(Wallpaper::Nightwatch),
            studio: Some(false),
            reduced_motion: Some(false),
        },
    )
    .unwrap();
    assert_eq!(
        updated,
        Appearance {
            theme: Theme::Light,
            wallpaper: Wallpaper::Nightwatch,
            studio: false,
            reduced_motion: false,
            custom_wallpaper: false,
        }
    );
    assert_eq!(get(&fx.paths).unwrap(), updated);

    let prefs = load_preferences(&fx.paths).unwrap().unwrap();
    assert_eq!(prefs.schema_version, 1);
    assert_eq!(prefs.theme, Theme::Light);
    assert_eq!(prefs.wallpaper, Wallpaper::Nightwatch);
    assert!(!prefs.studio);
    assert!(!prefs.reduced_motion);

    let ts = fx.paths.theme_store();
    let active = ts.load_active();
    assert_eq!(active.theme_id, "nullkeel-light");
    assert_eq!(active.background.as_deref(), Some("nightwatch.png"));
    assert!(!active.studio);
    assert!(ts.current_theme_path().is_file());
    assert!(ts.xdg_config_dir().join("foot/theme.ini").is_file());
    assert!(ts.xdg_config_dir().join("gtk-3.0/colors.css").is_file());
    assert!(ts.xdg_config_dir().join("gtk-4.0/colors.css").is_file());

    let partial = set(
        &fx.paths,
        &AppearanceSetArgs {
            studio: Some(true),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(partial.theme, Theme::Light);
    assert_eq!(partial.wallpaper, Wallpaper::Nightwatch);
    assert!(partial.studio);
    assert!(!partial.reduced_motion);
}

#[test]
fn empty_set_changes_nothing_and_returns_invalid_input() {
    let fx = Fixture::new("empty-set");
    let err = set(&fx.paths, &AppearanceSetArgs::default()).unwrap_err();
    assert_eq!(err.kind, ErrorKind::InvalidInput);
    assert!(!fx.paths.appearance_path().exists());
    assert!(!fx.paths.theme_store().current_theme_path().exists());
}

#[test]
fn bad_existing_state_is_refused_without_modifying_files() {
    let fx = Fixture::new("corrupt");
    fs::create_dir_all(fx.paths.config_dir()).unwrap();
    fs::write(fx.paths.appearance_path(), b"not valid json").unwrap();

    let err = get(&fx.paths).unwrap_err();
    assert_eq!(err.kind, ErrorKind::CorruptState);

    let err = set(
        &fx.paths,
        &AppearanceSetArgs {
            theme: Some(Theme::Light),
            ..Default::default()
        },
    )
    .unwrap_err();
    assert_eq!(err.kind, ErrorKind::CorruptState);
    assert_eq!(fs::read(fx.paths.appearance_path()).unwrap(), b"not valid json");
    assert!(!fx.paths.theme_store().current_theme_path().exists());
}

#[test]
fn unknown_schema_version_is_refused_without_modifying_files() {
    let fx = Fixture::new("schema99");
    fs::create_dir_all(fx.paths.config_dir()).unwrap();
    let bad =
        r#"{"schema_version":99,"theme":"light","wallpaper":"signal-feather","studio":false,"reduced_motion":true}"#;
    fs::write(fx.paths.appearance_path(), bad).unwrap();

    let err = get(&fx.paths).unwrap_err();
    assert_eq!(err.kind, ErrorKind::CorruptState);
    assert!(err.message.contains("schema 99"));

    let err = set(
        &fx.paths,
        &AppearanceSetArgs {
            studio: Some(true),
            ..Default::default()
        },
    )
    .unwrap_err();
    assert_eq!(err.kind, ErrorKind::CorruptState);
    assert_eq!(fs::read_to_string(fx.paths.appearance_path()).unwrap(), bad);
}

#[test]
fn wallpaper_update_clears_custom_wallpaper_while_other_updates_preserve_it() {
    let fx = Fixture::new("custom-wallpaper");
    fs::create_dir_all(fx.paths.config_dir()).unwrap();
    let custom = fx.paths.custom_wallpaper_path();
    fs::write(&custom, b"custom pixels").unwrap();

    assert!(get(&fx.paths).unwrap().custom_wallpaper);

    let after_theme = set(
        &fx.paths,
        &AppearanceSetArgs {
            theme: Some(Theme::WarmPaper),
            ..Default::default()
        },
    )
    .unwrap();
    assert!(after_theme.custom_wallpaper);
    assert_eq!(fs::read(&custom).unwrap(), b"custom pixels");

    let after_wp = set(
        &fx.paths,
        &AppearanceSetArgs {
            wallpaper: Some(Wallpaper::SignalFeather),
            ..Default::default()
        },
    )
    .unwrap();
    assert!(!after_wp.custom_wallpaper);
    assert!(!custom.exists());
}

#[test]
fn reduced_motion_only_update_preserves_custom_theme_in_theme_store() {
    let fx = Fixture::new("preserve-custom-theme");
    let ts = fx.paths.theme_store();
    ts.apply_theme("tokyo-night", None, Some(false)).unwrap();

    let updated = set(
        &fx.paths,
        &AppearanceSetArgs {
            reduced_motion: Some(false),
            ..Default::default()
        },
    )
    .unwrap();
    assert!(!updated.reduced_motion);
    assert_eq!(ts.load_active().theme_id, "tokyo-night");
}

#[test]
fn failed_motion_leaves_disk_unchanged_and_optimistic_conflict_is_reported() {
    let fx = Fixture::new("motion-and-conflict");
    let failing = FakeMotion {
        reduced: Cell::new(true),
        fail: true,
    };
    let err = save_checked(&fx.paths, &AppearancePreferences::default(), &None, false, &failing).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Unavailable);
    assert!(!fx.paths.appearance_path().exists());

    let ok_motion = FakeMotion {
        reduced: Cell::new(false),
        fail: false,
    };
    let first = AppearancePreferences::default();
    save_checked(&fx.paths, &first, &None, false, &ok_motion).unwrap();
    assert!(ok_motion.reduced.get());

    let second = AppearancePreferences {
        theme: Theme::Light,
        ..first.clone()
    };
    let err = save_checked(&fx.paths, &second, &None, false, &ok_motion).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Conflict);
    assert_eq!(load_preferences(&fx.paths).unwrap(), Some(first));
}

#[test]
fn failed_rename_restores_previous_motion() {
    let fx = Fixture::new("rename-rollback");
    struct Sabotage {
        path: PathBuf,
        reduced: Cell<bool>,
        calls: Cell<u32>,
    }
    impl Motion for Sabotage {
        fn reduced(&self) -> Result<bool, String> {
            Ok(self.reduced.get())
        }
        fn set_reduced(&self, v: bool) -> Result<(), String> {
            self.reduced.set(v);
            self.calls.set(self.calls.get() + 1);
            if self.calls.get() == 1 {
                fs::create_dir(&self.path).unwrap();
            }
            Ok(())
        }
    }
    let motion = Sabotage {
        path: fx.paths.appearance_path(),
        reduced: Cell::new(false),
        calls: Cell::new(0),
    };
    let err = save_checked(&fx.paths, &AppearancePreferences::default(), &None, false, &motion).unwrap_err();
    assert!(err.message.contains("motion was restored"));
    assert!(!motion.reduced.get());
    assert_eq!(motion.calls.get(), 2);
}

#[test]
fn a_save_with_expected_preferences_waits_out_a_brief_hold_on_the_lock() {
    let fx = Fixture::new("brief-lock");
    let first = AppearancePreferences {
        theme: Theme::Light,
        ..AppearancePreferences::default()
    };
    save_checked(&fx.paths, &first, &None, false, &NoAnimations).unwrap();

    let held = OpenOptions::new()
        .read(true)
        .write(true)
        .open(fx.paths.config_dir().join("appearance.lock"))
        .unwrap();
    held.lock().unwrap();
    let release = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(100));
        drop(held);
    });

    let second = AppearancePreferences {
        theme: Theme::WarmPaper,
        ..first.clone()
    };
    let saved = save_checked(&fx.paths, &second, &Some(first), false, &NoAnimations).unwrap();
    release.join().unwrap();
    assert_eq!(saved.appearance.theme, Theme::WarmPaper);
}

#[test]
fn theme_sync_failure_after_commit_returns_ok_with_warning_and_allows_subsequent_save() {
    let fx = Fixture::new("theme-sync-warning");
    let blocking_dir = fx.paths.xdg_config_dir().join("gtk-4.0/colors.css");
    fs::create_dir_all(&blocking_dir).unwrap();

    let first = AppearancePreferences {
        theme: Theme::Light,
        ..AppearancePreferences::default()
    };
    let saved = save_checked(&fx.paths, &first, &None, false, &NoAnimations).unwrap();
    assert_eq!(saved.appearance.theme, Theme::Light);
    assert!(saved.theme_sync_warning.is_some());
    assert_eq!(load_preferences(&fx.paths).unwrap(), Some(first.clone()));

    let second = AppearancePreferences {
        theme: Theme::WarmPaper,
        ..first.clone()
    };
    let saved2 = save_checked(&fx.paths, &second, &Some(first), false, &NoAnimations).unwrap();
    assert_eq!(saved2.appearance.theme, Theme::WarmPaper);
    assert!(saved2.theme_sync_warning.is_some());
    assert_eq!(load_preferences(&fx.paths).unwrap(), Some(second));
}

#[test]
fn reduced_motion_only_skips_theme_store_even_if_custom_theme_dir_was_removed() {
    let fx = Fixture::new("reduced-motion-skip-theme-store");
    let ts = fx.paths.theme_store();
    let custom_dir = ts.user_themes_dir().join("my-custom");
    fs::create_dir_all(&custom_dir).unwrap();
    let custom_theme = crowbar_theme::Theme {
        id: "my-custom".to_string(),
        name: "My Custom".to_string(),
        ..crowbar_theme::builtin::nullkeel_dark()
    };
    fs::write(
        custom_dir.join("theme.json"),
        serde_json::to_vec_pretty(&custom_theme).unwrap(),
    )
    .unwrap();
    let applied = ts.apply_theme("my-custom", None, Some(false)).unwrap();
    let gen_before = applied.generation;

    fs::remove_dir_all(&custom_dir).unwrap();
    assert!(ts.get_theme("my-custom").is_none());

    let result = set_with_motion(
        &fx.paths,
        &AppearanceSetArgs {
            reduced_motion: Some(false),
            ..Default::default()
        },
        &NoAnimations,
    )
    .unwrap();
    assert!(!result.appearance.reduced_motion);
    assert!(result.theme_sync_warning.is_none());
    let active = ts.load_active();
    assert_eq!(active.theme_id, "my-custom");
    assert_eq!(active.generation, gen_before);
}

#[test]
fn studio_only_update_preserves_custom_theme_in_theme_store() {
    let fx = Fixture::new("studio-only-custom-theme");
    let ts = fx.paths.theme_store();
    ts.apply_theme("tokyo-night", None, Some(false)).unwrap();

    let result = set_with_motion(
        &fx.paths,
        &AppearanceSetArgs {
            studio: Some(true),
            ..Default::default()
        },
        &NoAnimations,
    )
    .unwrap();
    assert!(result.appearance.studio);
    assert!(result.theme_sync_warning.is_none());
    let active = ts.load_active();
    assert_eq!(active.theme_id, "tokyo-night");
    assert!(active.studio);
}

#[test]
fn reduced_motion_only_after_failed_theme_sync_does_not_resurrect_stale_theme() {
    let fx = Fixture::new("stale-theme-after-failed-sync");
    set(
        &fx.paths,
        &AppearanceSetArgs {
            theme: Some(Theme::Dark),
            ..Default::default()
        },
    )
    .unwrap();
    let ts = fx.paths.theme_store();
    assert_eq!(ts.load_active().theme_id, "nullkeel-dark");

    let stale_cur = fs::read(ts.current_theme_path()).unwrap();
    let blocking_dir = fx.paths.xdg_config_dir().join("gtk-4.0/colors.css");
    fs::remove_file(&blocking_dir).unwrap();
    fs::create_dir_all(&blocking_dir).unwrap();

    let light_res = set_with_motion(
        &fx.paths,
        &AppearanceSetArgs {
            theme: Some(Theme::Light),
            ..Default::default()
        },
        &NoAnimations,
    )
    .unwrap();
    assert!(light_res.theme_sync_warning.is_some());

    fs::write(ts.current_theme_path(), &stale_cur).unwrap();
    let older = std::time::SystemTime::now() - std::time::Duration::from_secs(60);
    OpenOptions::new()
        .write(true)
        .open(ts.current_theme_path())
        .unwrap()
        .set_modified(older)
        .unwrap();
    assert_eq!(ts.load_active().theme_id, "nullkeel-light");

    let rm_res = set_with_motion(
        &fx.paths,
        &AppearanceSetArgs {
            reduced_motion: Some(false),
            ..Default::default()
        },
        &NoAnimations,
    )
    .unwrap();
    assert!(!rm_res.appearance.reduced_motion);
    assert_eq!(rm_res.appearance.theme, Theme::Light);
    assert_eq!(rm_res.active_theme.theme_id, "nullkeel-light");
    assert_eq!(ts.load_active().theme_id, "nullkeel-light");

    fs::remove_dir_all(&blocking_dir).unwrap();
    let healed = set_with_motion(
        &fx.paths,
        &AppearanceSetArgs {
            reduced_motion: Some(true),
            ..Default::default()
        },
        &NoAnimations,
    )
    .unwrap();
    assert!(healed.theme_sync_warning.is_none());
    assert_eq!(healed.active_theme.theme_id, "nullkeel-light");
}
