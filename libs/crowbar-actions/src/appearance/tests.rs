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
    assert!(
        fs::read_to_string(ts.config_dir().join("ghostty.conf"))
            .unwrap()
            .contains("background = #f4f7f9")
    );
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
    let initial = revision(&fx);
    let err = save_checked(
        &fx.paths,
        &AppearancePreferences::default(),
        &initial,
        AppearanceEdits::default(),
        &failing,
    )
    .unwrap_err();
    assert_eq!(err.kind(), ErrorKind::Unavailable);
    assert!(!fx.paths.appearance_path().exists());

    let ok_motion = FakeMotion {
        reduced: Cell::new(false),
        fail: false,
    };
    let first = AppearancePreferences {
        theme: Theme::WarmPaper,
        ..Default::default()
    };
    save_checked(&fx.paths, &first, &initial, AppearanceEdits::default(), &ok_motion).unwrap();
    assert!(ok_motion.reduced.get());

    let second = AppearancePreferences {
        theme: Theme::Light,
        ..first.clone()
    };
    let err = save_checked(&fx.paths, &second, &initial, AppearanceEdits::default(), &ok_motion).unwrap_err();
    assert_eq!(err.kind(), ErrorKind::Conflict);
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
    let err = save_checked(
        &fx.paths,
        &AppearancePreferences::default(),
        &revision(&fx),
        AppearanceEdits::default(),
        &motion,
    )
    .unwrap_err();
    assert!(err.to_string().contains("motion was restored"));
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
    let expected = save_checked(
        &fx.paths,
        &first,
        &revision(&fx),
        AppearanceEdits::default(),
        &NoAnimations,
    )
    .unwrap()
    .revision;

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
    let saved = save_checked(&fx.paths, &second, &expected, AppearanceEdits::default(), &NoAnimations).unwrap();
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
    let saved = save_checked(
        &fx.paths,
        &first,
        &revision(&fx),
        AppearanceEdits::default(),
        &NoAnimations,
    )
    .unwrap();
    assert_eq!(saved.appearance.theme, Theme::Light);
    assert!(saved.theme_sync_warning.is_some());
    assert_eq!(load_preferences(&fx.paths).unwrap(), Some(first.clone()));

    let second = AppearancePreferences {
        theme: Theme::WarmPaper,
        ..first.clone()
    };
    let saved2 = save_checked(
        &fx.paths,
        &second,
        &saved.revision,
        AppearanceEdits::default(),
        &NoAnimations,
    )
    .unwrap();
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

pub(super) const ONE_BLUE_PIXEL_PNG: [u8; 70] = [
    137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1, 8, 6, 0, 0, 0, 31, 21, 196,
    137, 0, 0, 0, 13, 73, 68, 65, 84, 120, 156, 99, 224, 74, 57, 241, 31, 0, 3, 232, 2, 54, 156, 126, 74, 199, 0, 0, 0,
    0, 73, 69, 78, 68, 174, 66, 96, 130,
];

const ONE_ORANGE_PIXEL_PNG: [u8; 70] = [
    137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1, 8, 6, 0, 0, 0, 31, 21, 196,
    137, 0, 0, 0, 13, 73, 68, 65, 84, 120, 156, 99, 56, 145, 194, 245, 31, 0, 5, 100, 2, 54, 221, 224, 203, 169, 0, 0,
    0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
];

fn save_own_themes(fx: &Fixture) {
    let backgrounds: Vec<PathBuf> = [("first.png", ONE_BLUE_PIXEL_PNG), ("second.png", ONE_ORANGE_PIXEL_PNG)]
        .into_iter()
        .map(|(name, image)| {
            let path = fx.root.join(name);
            fs::write(&path, image).unwrap();
            path
        })
        .collect();
    let colors = crowbar_theme::builtin::nord().colors;
    let dark = crowbar_theme::Appearance::Dark;
    let store = fx.paths.theme_store();
    store
        .save_custom_theme("Fixture", colors.clone(), dark, &backgrounds)
        .unwrap();
    store.save_custom_theme("Plain", colors, dark, &[]).unwrap();
}

fn revision(fx: &Fixture) -> AppearanceRevision {
    load_for_edit(&fx.paths).unwrap().0
}

#[test]
fn overlapping_edits_report_all_affected_fields_and_the_latest_revision() {
    let fx = Fixture::new("overlap");
    let start = revision(&fx);
    let mine = AppearancePreferences {
        theme: Theme::Light,
        wallpaper: Wallpaper::QuietSignal,
        reduced_motion: false,
        studio: true,
        ..Default::default()
    };
    let theirs = AppearanceSetArgs {
        theme: Some(Theme::WarmPaper),
        reduced_motion: Some(false),
        ..Default::default()
    };
    set(&fx.paths, &theirs).unwrap();
    let latest = revision(&fx);
    let result = save_checked(&fx.paths, &mine, &start, AppearanceEdits::default(), &NoAnimations);
    assert_eq!(
        result.unwrap_err(),
        AppearanceError::Conflict {
            fields: vec![AppearanceField::Theme, AppearanceField::ReducedMotion],
            latest: Box::new(latest.clone()),
        }
    );
    assert_eq!(revision(&fx), latest);
}

#[test]
fn a_personal_picture_edit_merges_motion_but_cannot_replace_or_restore_over_new_pixels() {
    let fx = Fixture::new("viewer-revision");
    let initial = revision(&fx);
    let pixels = [34, 65, 81, 255];
    let store = |expected| set_personal_wallpaper(&fx.paths, expected, 1, 1, &pixels);
    set(
        &fx.paths,
        &AppearanceSetArgs {
            reduced_motion: Some(false),
            ..Default::default()
        },
    )
    .unwrap();
    store(&initial).unwrap();
    let first = revision(&fx);
    assert!(!first.preferences().reduced_motion);
    store(&first).unwrap();
    let second = revision(&fx);
    assert_ne!(first, second);
    for error in [store(&first), restore_wallpaper(&fx.paths, &first)] {
        assert_eq!(
            error.unwrap_err(),
            AppearanceError::Conflict {
                fields: vec![AppearanceField::Wallpaper],
                latest: Box::new(second.clone())
            }
        );
        assert_eq!(revision(&fx), second);
    }
    assert_eq!(wallpaper_pixels(&fx), Some(pixels.to_vec()));
    restore_wallpaper(&fx.paths, &second).unwrap();
    assert!(revision(&fx).uses_builtin_wallpaper());
}

fn wallpaper_pixels(fx: &Fixture) -> Option<Vec<u8>> {
    let bytes = fs::read(fx.paths.custom_wallpaper_path()).ok()?;
    Some(crowbar_theme::wallpaper::decode(&bytes).unwrap().1.to_vec())
}

#[test]
fn checked_theme_switch_keeps_pixels_until_the_wallpaper_changes() {
    let fx = Fixture::new("checked-theme");
    save_own_themes(&fx);
    apply_theme(&fx.paths, "fixture", Some("second.png")).unwrap();
    let saved = revision(&fx);
    let mut draft = saved.preferences().clone();
    let result = save_checked(
        &fx.paths,
        &draft,
        &saved,
        AppearanceEdits {
            theme: true,
            ..Default::default()
        },
        &NoAnimations,
    )
    .unwrap();
    assert_eq!(result.active_theme.theme_id, draft.theme.theme_id());
    assert_eq!(wallpaper_pixels(&fx), Some(vec![200, 100, 10, 255]));

    draft.wallpaper = Wallpaper::Nightwatch;
    let result = save_checked(
        &fx.paths,
        &draft,
        &result.revision,
        AppearanceEdits::default(),
        &NoAnimations,
    )
    .unwrap();
    assert_eq!(result.active_theme.background.as_deref(), Some("nightwatch.png"));
    assert!(!fx.paths.custom_wallpaper_path().exists());
}

#[test]
fn checked_wallpaper_selection_replaces_catalog_pixels_even_for_the_same_saved_name() {
    let fx = Fixture::new("checked-wallpaper");
    save_own_themes(&fx);
    apply_theme(&fx.paths, "fixture", Some("second.png")).unwrap();
    assert!(wallpaper_pixels(&fx).is_some());
    let saved = revision(&fx);
    let draft = saved.preferences().clone();
    let result = save_checked(
        &fx.paths,
        &draft,
        &saved,
        AppearanceEdits {
            wallpaper: true,
            ..Default::default()
        },
        &NoAnimations,
    )
    .unwrap();
    assert!(result.custom_wallpaper_warning.is_none());
    assert_eq!(result.active_theme.theme_id, draft.theme.theme_id());
    assert_eq!(
        result.active_theme.background.as_deref(),
        Some(draft.wallpaper.background_filename())
    );
    assert!(!fx.paths.custom_wallpaper_path().exists());
}

#[test]
fn checked_motion_save_keeps_the_installed_theme_and_its_second_background() {
    let fx = Fixture::new("checked-motion");
    save_own_themes(&fx);
    let active = apply_theme(&fx.paths, "fixture", Some("second.png")).unwrap();
    let saved = revision(&fx);
    let mut draft = saved.preferences().clone();
    draft.reduced_motion = false;

    let result = save_checked(&fx.paths, &draft, &saved, AppearanceEdits::default(), &NoAnimations).unwrap();

    assert_eq!(result.active_theme.theme_id, "fixture");
    assert_eq!(load_active_theme(&fx.paths), active);
    assert_eq!(wallpaper_pixels(&fx), Some(vec![200, 100, 10, 255]));
    assert_eq!(load_preferences(&fx.paths).unwrap().as_ref(), Some(&draft));

    for studio in [true, false] {
        let expected = revision(&fx);
        draft.studio = studio;
        let result = save_checked(&fx.paths, &draft, &expected, AppearanceEdits::default(), &NoAnimations).unwrap();
        assert!(result.theme_sync_warning.is_none());
        assert_eq!(result.active_theme.studio, studio);
        assert_eq!(result.active_theme.theme_id, active.theme_id);
        assert_eq!(result.active_theme.background, active.background);
        assert_eq!(wallpaper_pixels(&fx), Some(vec![200, 100, 10, 255]));
    }
    assert_eq!(load_active_theme(&fx.paths).colors, active.colors);
    assert_eq!(load_preferences(&fx.paths).unwrap(), Some(draft));
}

#[test]
fn selecting_ember_publishes_the_palette_and_the_pixels_the_switcher_marks() {
    let fx = Fixture::new("ember");
    let collection = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../crowbar-theme");
    let paths = AppearancePaths::in_dir(fx.paths.config_dir().to_owned(), collection.clone());
    let store = paths.theme_store();
    let ember = store.list_themes().into_iter().find(|t| t.name == "Ember").unwrap();
    assert_eq!(ember.id, "ember");
    assert!(ember.builtin);
    let active = apply_theme(&paths, &ember.id, None).unwrap();
    assert_eq!(active.colors.accent, 0xff632b);
    assert_eq!(active.colors.canvas, 0x08080a);
    assert_eq!(active, paths.theme_store().load_active());
    assert_eq!(active.background.as_deref(), Some("open-vein.webp"));
    let data = fs::read(paths.custom_wallpaper_path()).unwrap();
    let (info, pixels) = crowbar_theme::wallpaper::decode(&data).unwrap();
    assert_eq!(info.origin, WallpaperOrigin::Bundled);
    let source = crowbar_theme::images::load(&collection.join("collection/ember/wallpapers/open-vein.webp")).unwrap();
    assert_eq!(pixels, source.as_raw());
    assert_eq!(
        load_identity(&paths).unwrap().selected_background(),
        Some("open-vein.webp")
    );
    let next = cycle_background(&paths).unwrap();
    assert_eq!(next.background.as_deref(), Some("caldera.webp"));
    assert_ne!(next.background_revision, active.background_revision);
    assert_eq!(next.colors, active.colors);
    let daylight = apply_theme(&paths, "ember-daylight", None).unwrap();
    assert_eq!(daylight.colors.accent, 0xb73408);
    assert_eq!(daylight.background.as_deref(), Some("ash-isle.webp"));
    for studio in [true, false] {
        set(
            &paths,
            &AppearanceSetArgs {
                studio: Some(studio),
                ..Default::default()
            },
        )
        .unwrap();
        let shown = store.load_active();
        assert_eq!(shown.studio, studio);
        assert_eq!(shown.theme_id, "ember-daylight");
        assert_eq!(shown.background_revision, daylight.background_revision);
        assert_eq!(
            load_identity(&paths).unwrap().selected_background(),
            Some("ash-isle.webp")
        );
        assert_eq!(
            shown.colors,
            if studio {
                crowbar_theme::ThemeColors::studio_neutral()
            } else {
                daylight.colors.clone()
            }
        );
    }
}

#[test]
fn apply_theme_takes_a_theme_of_the_persons_own_and_a_background_they_chose() {
    let fx = Fixture::new("apply-own");
    save_own_themes(&fx);

    let active = apply_theme(&fx.paths, "fixture", None).unwrap();
    assert_eq!(active.theme_id, "fixture");
    assert_eq!(active.background.as_deref(), Some("first.png"));
    assert_eq!(wallpaper_pixels(&fx), Some(vec![10, 100, 200, 255]));
    let WallpaperSource::Pixels(info) = load_identity(&fx.paths).unwrap().wallpaper else {
        panic!("Missing the theme's pixels");
    };
    assert_eq!(info.origin, WallpaperOrigin::Bundled);
    assert_eq!(fx.paths.theme_store().load_active(), active);

    let active = apply_theme(&fx.paths, "fixture", Some("second.png")).unwrap();
    assert_eq!(active.background.as_deref(), Some("second.png"));
    assert_eq!(
        apply_theme(&fx.paths, "fixture", None).unwrap().background.as_deref(),
        Some("second.png")
    );

    assert_eq!(
        cycle_background(&fx.paths).unwrap().background.as_deref(),
        Some("first.png")
    );
    assert_eq!(
        cycle_background(&fx.paths).unwrap().background.as_deref(),
        Some("second.png")
    );

    let active = apply_theme(&fx.paths, "plain", None).unwrap();
    assert_eq!(active.background, None);
    assert_eq!(wallpaper_pixels(&fx), None);
    assert_eq!(
        cycle_background(&fx.paths).map_err(|e| e.to_string()),
        Err("This theme has no backgrounds.".to_string())
    );

    assert!(fx.paths.config_dir().join("appearance.lock").is_file());
}

#[test]
fn damaged_or_linked_wallpaper_keeps_the_presence_flag_but_cannot_prove_identity() {
    let fx = Fixture::new("identity-invalid");
    let path = fx.paths.custom_wallpaper_path();
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, b"partial").unwrap();
    let check = || {
        assert!(get(&fx.paths).unwrap().custom_wallpaper);
        assert_eq!(load_identity(&fx.paths).unwrap_err().kind, ErrorKind::CorruptState);
    };
    check();
    fs::remove_file(&path).unwrap();
    let target = fx.root.join("picture");
    fs::write(
        &target,
        crowbar_theme::wallpaper::encode(1, 1, [0; 16], &[0; 4]).unwrap(),
    )
    .unwrap();
    std::os::unix::fs::symlink(&target, &path).unwrap();
    check();
    fs::remove_file(&path).unwrap();
    fs::hard_link(target, &path).unwrap();
    check();
}

#[test]
fn studio_mode_preserves_the_revision_that_identifies_the_selected_background() {
    let fx = Fixture::new("studio-revision");
    save_own_themes(&fx);
    apply_theme(&fx.paths, "fixture", Some("second.png")).unwrap();
    let original = load_identity(&fx.paths).unwrap();
    assert_eq!(original.selected_background(), Some("second.png"));
    for studio in [true, false] {
        set(
            &fx.paths,
            &AppearanceSetArgs {
                studio: Some(studio),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(load_identity(&fx.paths).unwrap(), original);
    }
}

#[test]
fn restoring_the_builtin_wallpaper_cannot_select_custom_art_with_its_name() {
    let fx = Fixture::new("wallpaper-name-collision");
    let name = Wallpaper::SignalFeather.background_filename();
    let image = fx.root.join(name);
    fs::write(&image, ONE_BLUE_PIXEL_PNG).unwrap();
    fx.paths
        .theme_store()
        .save_custom_theme(
            "Harbor",
            crowbar_theme::builtin::nord().colors,
            crowbar_theme::Appearance::Dark,
            &[image],
        )
        .unwrap();
    apply_theme(&fx.paths, "harbor", Some(name)).unwrap();
    assert_eq!(load_identity(&fx.paths).unwrap().selected_background(), Some(name));
    fs::remove_file(fx.paths.custom_wallpaper_path()).unwrap();
    let restored = load_identity(&fx.paths).unwrap();
    assert_eq!(restored.theme_id, "harbor");
    assert_eq!(restored.background.as_deref(), Some(name));
    assert_eq!(restored.selected_background(), None);
}

#[test]
fn a_theme_only_save_cannot_claim_another_themes_wallpaper() {
    let fx = Fixture::new("retained-bundle");
    save_own_themes(&fx);
    apply_theme(&fx.paths, "fixture", Some("first.png")).unwrap();
    let before = load_identity(&fx.paths).unwrap();
    assert_eq!(before.selected_background(), Some("first.png"));
    let original = fs::read(fx.paths.custom_wallpaper_path()).unwrap();
    set(
        &fx.paths,
        &AppearanceSetArgs {
            theme: Some(Theme::WarmPaper),
            ..Default::default()
        },
    )
    .unwrap();
    let after = load_identity(&fx.paths).unwrap();
    assert_eq!(after.theme_id, "warm-paper");
    assert_eq!(after.wallpaper, before.wallpaper);
    assert_eq!(fs::read(fx.paths.custom_wallpaper_path()).unwrap(), original);
    assert_eq!(after.selected_background(), None);
}

#[test]
fn apply_theme_leaves_studio_mode_and_reduced_motion_as_they_are() {
    let fx = Fixture::new("apply-keeps");
    save_own_themes(&fx);
    set(
        &fx.paths,
        &AppearanceSetArgs {
            studio: Some(true),
            reduced_motion: Some(false),
            ..Default::default()
        },
    )
    .unwrap();

    assert!(apply_theme(&fx.paths, "fixture", None).unwrap().studio);
    assert!(cycle_background(&fx.paths).unwrap().studio);
    let identity = load_identity(&fx.paths).unwrap();
    assert_eq!(identity.theme_id, "fixture");
    assert_eq!(identity.selected_background(), Some("second.png"));
    let saved = get(&fx.paths).unwrap();
    assert!(saved.studio);
    assert!(!saved.reduced_motion);
    assert!(saved.custom_wallpaper);
}

#[test]
fn deleting_an_inactive_theme_cannot_overwrite_a_newer_choice_in_preferences() {
    let fx = Fixture::new("stale-delete");
    save_own_themes(&fx);
    let store = fx.paths.theme_store();
    store.apply_theme("fixture", None, None).unwrap();
    let saved = AppearancePreferences {
        theme: Theme::Light,
        ..Default::default()
    };
    fs::write(store.appearance_path(), serde_json::to_vec(&saved).unwrap()).unwrap();
    fs::File::open(store.current_theme_path())
        .unwrap()
        .set_modified(UNIX_EPOCH)
        .unwrap();
    assert_eq!(store.load_active().theme_id, "nullkeel-light");
    delete_custom_theme(&fx.paths, "fixture").unwrap();
    assert_eq!(store.load_active().theme_id, "nullkeel-light");
    assert_eq!(load_preferences(&fx.paths).unwrap(), Some(saved));
}

#[test]
fn a_failed_creation_leaves_no_partial_catalog_entry_or_overwritten_directory() {
    let fx = Fixture::new("staged-create");
    let store = fx.paths.theme_store();
    let folder = store.user_themes_dir().join("new");
    let first = fx.root.join("first.png");
    let second = fx.root.join("second.png");
    fs::write(&first, ONE_BLUE_PIXEL_PNG).unwrap();
    fs::write(&second, b"broken").unwrap();
    let create = |images: &[PathBuf]| {
        save_custom_theme(
            &fx.paths,
            "New",
            crowbar_theme::builtin::nord().colors,
            crowbar_theme::Appearance::Dark,
            images,
            true,
        )
    };
    assert!(create(&[first.clone(), second]).is_err());
    assert!(!folder.exists());
    fs::create_dir(fx.paths.custom_wallpaper_path()).unwrap();
    assert!(create(std::slice::from_ref(&first)).is_err());
    assert!(!folder.exists());
    assert!(!fx.paths.appearance_path().exists());
    fs::remove_dir(fx.paths.custom_wallpaper_path()).unwrap();
    fs::create_dir_all(&folder).unwrap();
    let damaged = folder.join("theme.json");
    fs::write(&damaged, b"partial").unwrap();
    assert_eq!(create(&[first]).unwrap_err().kind(), ErrorKind::Conflict);
    assert_eq!(fs::read(damaged).unwrap(), b"partial");
}

#[test]
fn unsuccessful_active_removal_restores_the_original_folder_and_selection() {
    let fx = Fixture::new("remove-publication-failure");
    save_own_themes(&fx);
    let store = fx.paths.theme_store();
    apply_theme(&fx.paths, "fixture", None).unwrap();
    let picture = fx.paths.custom_wallpaper_path();
    fs::remove_file(&picture).unwrap();
    fs::create_dir(&picture).unwrap();
    let before = revision(&fx);
    let original = store.get_theme("fixture").unwrap();
    assert!(delete_custom_theme(&fx.paths, "fixture").is_err());
    assert!(store.get_theme("fixture") == Some(original));
    assert_eq!(revision(&fx), before);
}

#[test]
fn a_removal_reports_leftover_personal_files_after_the_new_choice_commits() {
    use std::os::unix::fs::PermissionsExt;
    let fx = Fixture::new("remove-leftovers");
    save_own_themes(&fx);
    let store = fx.paths.theme_store();
    apply_theme(&fx.paths, "fixture", None).unwrap();
    let locked = store.user_themes_dir().join("fixture/private");
    fs::create_dir(&locked).unwrap();
    fs::write(locked.join("photo.png"), ONE_BLUE_PIXEL_PNG).unwrap();
    let dir = fs::File::open(&locked).unwrap();
    dir.set_permissions(fs::Permissions::from_mode(0o500)).unwrap();
    let can_remove = fs::write(locked.join("probe"), b"").is_ok();
    let css = fx.paths.xdg_config_dir().join("gtk-4.0/colors.css");
    fs::remove_file(&css).unwrap();
    fs::create_dir(css).unwrap();
    let error = delete_custom_theme(&fx.paths, "fixture").unwrap_err();
    dir.set_permissions(fs::Permissions::from_mode(0o700)).unwrap();
    if !can_remove {
        assert!(error.to_string().contains("personal files"));
    }
    assert!(error.to_string().contains("application files"));
    assert!(store.get_theme("fixture").is_none());
    assert_eq!(store.load_active().theme_id, "nullkeel-dark");
    assert_eq!(
        load_identity(&fx.paths).unwrap().selected_background(),
        Some("signal-feather.png")
    );
}

#[test]
fn removing_an_active_design_stays_committed_when_an_app_file_cannot_sync() {
    let fx = Fixture::new("remove-app-failure");
    save_own_themes(&fx);
    let store = fx.paths.theme_store();
    apply_theme(&fx.paths, "fixture", None).unwrap();
    let css = fx.paths.xdg_config_dir().join("gtk-4.0/colors.css");
    fs::remove_file(&css).unwrap();
    fs::create_dir(css).unwrap();
    let error = delete_custom_theme(&fx.paths, "fixture").unwrap_err();
    assert!(error.to_string().contains("Theme applied"));
    assert!(store.get_theme("fixture").is_none());
    assert_eq!(store.load_active().theme_id, "nullkeel-dark");
    assert_eq!(
        load_identity(&fx.paths).unwrap().selected_background(),
        Some("signal-feather.png")
    );
}

#[test]
fn studio_creation_reserves_a_name_and_deletion_moves_only_the_active_choice() {
    let fx = Fixture::new("studio-catalog");
    let image = fx.root.join("signal.png");
    fs::write(&image, ONE_BLUE_PIXEL_PNG).unwrap();
    let create = |name, apply| {
        save_custom_theme(
            &fx.paths,
            name,
            crowbar_theme::builtin::nord().colors,
            crowbar_theme::Appearance::Dark,
            std::slice::from_ref(&image),
            apply,
        )
    };
    let saved = create("New", false).unwrap();
    assert_eq!(saved.id, "new");
    assert!(!fx.paths.appearance_path().exists());
    assert_eq!(create("New", true).unwrap_err().kind(), ErrorKind::Conflict);
    assert!(!fx.paths.appearance_path().exists());
    create("Private", true).unwrap();
    let chosen = revision(&fx);
    assert_eq!(chosen.theme_id(), "private");
    delete_custom_theme(&fx.paths, "new").unwrap();
    assert_eq!(revision(&fx), chosen);
    assert!(delete_custom_theme(&fx.paths, "nullkeel-dark").is_err());
    delete_custom_theme(&fx.paths, "private").unwrap();
    assert_eq!(revision(&fx).theme_id(), "nullkeel-dark");
    assert_eq!(
        load_identity(&fx.paths).unwrap().selected_background(),
        Some("signal-feather.png")
    );
}

#[test]
fn staged_catalog_pixels_cannot_overwrite_a_new_photo_but_merge_other_settings() {
    let fx = Fixture::new("staged-merge");
    save_own_themes(&fx);
    let paths = &fx.paths;
    let staged = themes::PreparedTheme::stage(paths, Some("fixture"), Some("second.png")).unwrap();
    set(
        paths,
        &AppearanceSetArgs {
            studio: Some(true),
            reduced_motion: Some(false),
            ..Default::default()
        },
    )
    .unwrap();
    let active = staged.commit(paths).unwrap();
    assert!(active.studio);
    assert!(!revision(&fx).preferences().reduced_motion);
    assert_eq!(active.background.as_deref(), Some("second.png"));

    let cycle = themes::PreparedTheme::stage(paths, None, None).unwrap();
    let pixels = [55, 66, 77, 255];
    set_personal_wallpaper(paths, &revision(&fx), 1, 1, &pixels).unwrap();
    let latest = revision(&fx);
    assert_eq!(
        cycle.commit(paths).unwrap_err(),
        AppearanceError::Conflict {
            fields: vec![AppearanceField::Wallpaper],
            latest: Box::new(latest.clone())
        }
    );
    assert_eq!(revision(&fx), latest);
    assert_eq!(wallpaper_pixels(&fx), Some(pixels.to_vec()));
}

#[test]
fn the_catalog_rechecks_the_selected_manifest_and_image_at_publication() {
    let fx = Fixture::new("staged-identity");
    save_own_themes(&fx);
    let paths = &fx.paths;
    let dir = paths.theme_store().user_themes_dir().join("fixture");
    let start = revision(&fx);
    for field in [AppearanceField::Wallpaper, AppearanceField::Theme] {
        let staged = themes::PreparedTheme::stage(paths, Some("fixture"), Some("first.png")).unwrap();
        if field == AppearanceField::Wallpaper {
            fs::write(dir.join("backgrounds/first.png"), ONE_ORANGE_PIXEL_PNG).unwrap();
        } else {
            let file = dir.join("theme.json");
            let mut manifest: serde_json::Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
            manifest["name"] = "A different design".into();
            fs::write(file, serde_json::to_vec(&manifest).unwrap()).unwrap();
        }
        assert_eq!(
            staged.commit(paths).unwrap_err(),
            AppearanceError::Conflict {
                fields: vec![field],
                latest: Box::new(start.clone())
            }
        );
        assert_eq!(revision(&fx), start);
        assert!(!paths.appearance_path().exists());
        assert!(!paths.theme_store().current_theme_path().exists());
        assert!(!paths.custom_wallpaper_path().exists());
    }
}

#[test]
fn a_failed_wallpaper_write_cannot_activate_the_staged_theme() {
    let fx = Fixture::new("failed-wallpaper");
    save_own_themes(&fx);
    apply_theme(&fx.paths, "plain", None).unwrap();
    let saved = fs::read(fx.paths.appearance_path()).unwrap();
    let active = fs::read(fx.paths.theme_store().current_theme_path()).unwrap();
    fs::create_dir(fx.paths.custom_wallpaper_path()).unwrap();
    assert!(apply_theme(&fx.paths, "fixture", Some("second.png")).is_err());
    assert_eq!(fs::read(fx.paths.appearance_path()).unwrap(), saved);
    assert_eq!(fs::read(fx.paths.theme_store().current_theme_path()).unwrap(), active);
}

#[test]
fn the_last_failed_removal_restores_both_legacy_files_or_their_absence() {
    for prior in [false, true] {
        let fx = Fixture::new("rollback-theme");
        save_own_themes(&fx);
        let paths = &fx.paths;
        if prior {
            apply_theme(paths, "fixture", Some("first.png")).unwrap();
            fs::remove_file(paths.custom_wallpaper_path()).unwrap();
        }
        fs::create_dir(paths.custom_wallpaper_path()).unwrap();
        let files = || {
            let mut entries = fs::read_dir(paths.config_dir())
                .unwrap()
                .map(|entry| entry.unwrap().path())
                .filter(|p| p.is_file() && !p.ends_with("appearance.lock"))
                .map(|p| {
                    (
                        p.clone(),
                        p.metadata().unwrap().modified().unwrap(),
                        fs::read(p).unwrap(),
                    )
                })
                .collect::<Vec<_>>();
            entries.sort();
            entries
        };
        let before = files();
        let old = revision(&fx);
        assert!(apply_theme(paths, "plain", None).is_err());
        assert_eq!(files(), before);
        assert_eq!(revision(&fx), old);
    }
}

#[test]
fn the_same_held_lock_excludes_catalog_settings_and_personal_writes() {
    let fx = Fixture::new("held-lock");
    save_own_themes(&fx);
    let paths = &fx.paths;
    let expected = revision(&fx);
    let staged = themes::PreparedTheme::stage(paths, Some("fixture"), None).unwrap();
    let lock = revision::lock(paths).unwrap();
    std::thread::scope(|scope| {
        let theme = scope.spawn(move || staged.commit(paths).unwrap_err());
        let photo = scope.spawn(|| set_personal_wallpaper(paths, &expected, 1, 1, &[0; 4]).unwrap_err());
        let restore = scope.spawn(|| restore_wallpaper(paths, &expected).unwrap_err());
        let settings = scope.spawn(|| {
            save_checked(
                paths,
                expected.preferences(),
                &expected,
                AppearanceEdits::default(),
                &NoAnimations,
            )
            .unwrap_err()
        });
        for writer in [theme, photo, restore, settings] {
            assert_eq!(writer.join().unwrap().kind(), ErrorKind::Conflict);
        }
    });
    drop(lock);
    assert_eq!(revision(&fx), expected);
}

#[test]
fn apply_theme_refuses_a_path_or_a_stranger_and_writes_nothing() {
    let fx = Fixture::new("apply-refuses");
    save_own_themes(&fx);
    let config_dir = fx.paths.config_dir();
    for (id, background, refusal) in [
        ("../escape", None, "Theme not found."),
        ("", None, "Theme not found."),
        (
            "fixture",
            Some("../first.png"),
            "This background does not belong to the theme.",
        ),
        ("../escape", Some("../first.png"), "Theme not found."),
        ("missing", None, "Theme not found."),
        (
            "fixture",
            Some("third.png"),
            "This background does not belong to the theme.",
        ),
    ] {
        assert_eq!(
            apply_theme(&fx.paths, id, background).map_err(|e| e.to_string()),
            Err(refusal.to_string()),
            "{id} {background:?}"
        );
        for written in ["appearance.json", "current-theme.json", "appearance.lock"] {
            assert!(
                !config_dir.join(written).exists(),
                "{id} {background:?} wrote {written}"
            );
        }
        assert_eq!(wallpaper_pixels(&fx), None);
    }
}

#[test]
fn apply_and_cycle_publish_the_pixels_of_the_background_they_chose_and_a_broken_one_changes_nothing() {
    let fx = Fixture::new("apply-pixels");
    save_own_themes(&fx);

    let first = apply_theme(&fx.paths, "fixture", None).unwrap();
    assert_eq!(first.background.as_deref(), Some("first.png"));
    assert_eq!(wallpaper_pixels(&fx).unwrap()[..4], [10, 100, 200, 255]);
    let second = cycle_background(&fx.paths).unwrap();
    assert_eq!(second.background.as_deref(), Some("second.png"));
    assert!(apply_theme(&fx.paths, "fixture", Some("../first.png")).is_err());
    assert_eq!(wallpaper_pixels(&fx).unwrap()[..4], [200, 100, 10, 255]);

    let broken = fx.root.join("broken.png");
    fs::write(&broken, b"not an image").unwrap();
    fx.paths
        .theme_store()
        .save_custom_theme(
            "Broken",
            crowbar_theme::builtin::nord().colors,
            crowbar_theme::Appearance::Dark,
            &[broken],
        )
        .unwrap();
    assert!(apply_theme(&fx.paths, "broken", None).is_err());
    assert_eq!(fx.paths.theme_store().load_active().theme_id, "fixture");
}

#[test]
fn appearance_paths_name_the_files_crowbar_theme_names() {
    let fx = Fixture::new("one-path");
    let config_dir = fx.paths.config_dir().to_path_buf();
    let system_dir = fx.paths.system_themes_dir().to_path_buf();
    let store = crowbar_theme::ThemeStore::new(config_dir.clone(), system_dir);
    assert_eq!(format!("{:?}", fx.paths.theme_store()), format!("{store:?}"));
    assert_eq!(fx.paths.appearance_path(), store.appearance_path());
    assert_eq!(fx.paths.appearance_path(), config_dir.join("appearance.json"));
}

const SAVED_APPEARANCE_READERS: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../crowbar-theme/tests/fixtures/saved-appearance/readers.json"
));

#[test]
fn the_action_reads_the_catalog_id_and_wallpaper_origin_and_keeps_the_legacy_answer() {
    for case in crowbar_theme::saved_appearance_fixtures::cases() {
        let fx = Fixture::new("identity");
        case.install(&fx.paths.theme_store()).unwrap();
        assert_eq!(load_identity(&fx.paths).unwrap(), case.expected, "{}", case.name);
        assert_eq!(
            serde_json::to_value(get(&fx.paths).unwrap()).unwrap(),
            serde_json::json!({
                "theme": "dark", "wallpaper": "signal-feather", "studio": false,
                "reduced_motion": true, "custom_wallpaper": case.pixels.is_some()
            }),
            "{}",
            case.name
        );
        assert_eq!(
            fs::read(fx.paths.custom_wallpaper_path()).ok(),
            case.pixels,
            "{}",
            case.name
        );
    }
}

#[test]
fn the_write_path_reads_a_saved_appearance_as_the_readers_table_says() {
    let rows: Vec<serde_json::Value> = serde_json::from_str(SAVED_APPEARANCE_READERS).unwrap();
    let mut differences = Vec::new();
    for row in &rows {
        let fx = Fixture::new("saved-appearance-readers");
        fs::create_dir_all(fx.paths.config_dir()).unwrap();
        if let Some(text) = row["file"].as_str() {
            let mut bytes = text.as_bytes().to_vec();
            let padded_to = row["padded_to"].as_u64().unwrap_or(0) as usize;
            bytes.resize(bytes.len().max(padded_to), b' ');
            fs::write(fx.paths.appearance_path(), bytes).unwrap();
        }
        let preferences = load_preferences(&fx.paths);
        assert_eq!(
            load_identity(&fx.paths).err(),
            preferences.as_ref().err().cloned(),
            "{}",
            row["input"]
        );
        let read = match preferences {
            Ok(Some(saved)) => format!(
                "saved: theme={:?} wallpaper={:?} studio={} reduced_motion={}",
                saved.theme, saved.wallpaper, saved.studio, saved.reduced_motion
            ),
            Ok(None) => {
                let shown = get(&fx.paths).unwrap();
                format!(
                    "nothing saved; shown: theme={:?} wallpaper={:?} studio={} reduced_motion={}",
                    shown.theme, shown.wallpaper, shown.studio, shown.reduced_motion
                )
            }
            Err(error) => format!("refused, {:?}: {}", error.kind, error.message),
        };
        let table = row["write_path"].as_str().unwrap();
        if read != table {
            differences.push(format!(
                "{}\n    table:  {table}\n    reader: {read}",
                row["input"].as_str().unwrap()
            ));
        }
    }
    assert!(differences.is_empty(), "\n{}", differences.join("\n"));
}

#[test]
fn a_save_writes_the_saved_appearance_byte_for_byte() {
    let fx = Fixture::new("saved-appearance-bytes");
    set(
        &fx.paths,
        &AppearanceSetArgs {
            theme: Some(Theme::WarmPaper),
            wallpaper: Some(Wallpaper::QuietSignal),
            studio: Some(true),
            reduced_motion: Some(false),
        },
    )
    .unwrap();
    assert_eq!(
        fs::read_to_string(fx.paths.appearance_path()).unwrap(),
        "{\n  \"schema_version\": 1,\n  \"theme\": \"warm-paper\",\n  \"wallpaper\": \"quiet-signal\",\n  \"studio\": true,\n  \"reduced_motion\": false\n}\n"
    );
}

#[test]
fn paths_made_from_a_theme_store_give_that_store_back() {
    use crowbar_theme::ThemeStore;
    let root = PathBuf::from("/nonexistent/crowbaros-test");
    let system = root.join("system");
    let mut stores = vec![
        ThemeStore::new(root.join("xdg/crowbaros"), system.clone()),
        ThemeStore::new(root.join("xdg/crowbaros/"), system.clone()),
        ThemeStore::new(root.join("not-named-for-the-desktop"), system.clone()),
        ThemeStore::new(root.join("xdg/crowbaros"), system.clone()).with_xdg_config_dir(root.join("elsewhere")),
        ThemeStore::new(root.join("plain"), system.clone()).with_xdg_config_dir(root.join("xdg")),
        ThemeStore::new(PathBuf::from("/crowbaros"), system.clone()),
        ThemeStore::new(PathBuf::from("crowbaros"), system),
    ];
    stores.extend(ThemeStore::for_user().ok());
    for (at, store) in stores.iter().enumerate() {
        let paths = AppearancePaths::from(store);
        let through = paths.theme_store();
        assert!(
            through == *store
                && format!("{through:?}") == format!("{store:?}")
                && paths.config_dir() == store.config_dir()
                && paths.system_themes_dir() == store.system_dir()
                && paths.xdg_config_dir() == store.xdg_config_dir(),
            "store {at} reaches the actions with other directories"
        );
    }
}

#[test]
fn paths_in_a_folder_keep_the_per_app_theme_files_where_a_theme_store_does() {
    let root = PathBuf::from("/nonexistent/crowbaros-test");
    let system = root.join("system");
    for (config_dir, xdg_config_dir) in [
        (root.join("xdg/crowbaros"), root.join("xdg")),
        (root.join("xdg/crowbaros/"), root.join("xdg")),
        (root.join("plain"), root.join("plain")),
        (PathBuf::from("/crowbaros"), PathBuf::from("/")),
        (PathBuf::from("crowbaros"), PathBuf::from("")),
    ] {
        let paths = AppearancePaths::in_dir(config_dir.clone(), system.clone());
        assert_eq!(
            paths.xdg_config_dir().as_os_str(),
            xdg_config_dir.as_os_str(),
            "{config_dir:?}"
        );
        assert_eq!(paths.config_dir().as_os_str(), config_dir.as_os_str());
        assert_eq!(paths.system_themes_dir(), system);
        assert_eq!(paths.appearance_path(), config_dir.join("appearance.json"));
        assert_eq!(paths.custom_wallpaper_path(), config_dir.join("wallpaper.rgba"));
        let moved = paths.with_xdg_config_dir(root.join("elsewhere"));
        assert_eq!(moved.xdg_config_dir(), root.join("elsewhere"));
        assert_eq!(moved.config_dir().as_os_str(), config_dir.as_os_str());
    }
}

#[test]
fn studio_mode_restores_every_nullkeel_choice_and_its_artwork() {
    let fx = Fixture::new("studio-nullkeel");
    let paths = AppearancePaths::in_dir(
        fx.paths.config_dir().to_owned(),
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../base/desktop/themes"),
    );
    let store = paths.theme_store();
    for id in [
        "nullkeel-dark",
        "nullkeel-light",
        "nullkeel-black",
        "nullkeel-paper",
        "nullkeel-mono",
        "warm-paper",
    ] {
        let theme = store.get_theme(id).unwrap();
        assert!(theme.root_dir.is_some());
        let selected = apply_theme(&paths, id, None).unwrap();
        let original = load_identity(&paths).unwrap();
        assert_eq!(
            original.selected_background(),
            theme.backgrounds.first().map(String::as_str)
        );
        assert!(selected.background_revision.is_some());
        if id == "nullkeel-black" {
            let bytes = fs::read(paths.custom_wallpaper_path()).unwrap();
            assert_eq!(crowbar_theme::wallpaper::decode(&bytes).unwrap().1, [0, 0, 0, 255]);
        }
        assert_eq!(selected.colors, theme.colors);
        for studio in [true, false] {
            set(
                &paths,
                &AppearanceSetArgs {
                    studio: Some(studio),
                    ..Default::default()
                },
            )
            .unwrap();
            let current = store.load_active();
            assert_eq!(current.studio, studio);
            assert_eq!(current.theme_id, id);
            assert_eq!(current.appearance, theme.appearance);
            assert_eq!(load_identity(&paths).unwrap(), original);
            let expected = if studio {
                crowbar_theme::ThemeColors::studio_neutral()
            } else {
                theme.colors.clone()
            };
            assert_eq!(current.colors, expected);
            assert_eq!(
                fs::read_to_string(store.xdg_config_dir().join("foot/theme.ini")).unwrap(),
                crowbar_theme::render_foot_ini(&current)
            );
        }
    }
}

#[test]
fn deleting_an_active_override_restores_the_installed_palette_and_pixels_together() {
    for id in ["nullkeel-dark", "nullkeel-black"] {
        let fx = Fixture::new("delete-override");
        let store = fx.paths.theme_store();
        let name = "signal-feather.png";
        let mut design = crowbar_theme::builtin_theme(id).unwrap();
        design.backgrounds = vec![name.into()];
        let installed = store.system_dir().join(id);
        let personal = store.user_themes_dir().join(id);
        for (dir, image) in [(&installed, ONE_ORANGE_PIXEL_PNG), (&personal, ONE_BLUE_PIXEL_PNG)] {
            fs::create_dir_all(dir.join("backgrounds")).unwrap();
            fs::write(dir.join("backgrounds").join(name), image).unwrap();
            fs::write(dir.join("theme.json"), serde_json::to_vec(&design).unwrap()).unwrap();
            design.colors = crowbar_theme::builtin::nord().colors;
        }
        let before = apply_theme(&fx.paths, id, None).unwrap();
        assert_eq!(wallpaper_pixels(&fx), Some(vec![10, 100, 200, 255]));
        assert!(store.delete_custom_theme(id).is_err());
        let replacement = installed.join("backgrounds").join(name);
        fs::write(&replacement, b"broken").unwrap();
        assert!(delete_custom_theme(&fx.paths, id).is_err());
        assert!(store.load_active() == before);
        assert!(personal.is_dir());
        assert_eq!(wallpaper_pixels(&fx), Some(vec![10, 100, 200, 255]));
        fs::write(&replacement, ONE_ORANGE_PIXEL_PNG).unwrap();
        delete_custom_theme(&fx.paths, id).unwrap();
        let after = store.load_active();
        assert_eq!(after.theme_id, id);
        assert_eq!(after.colors, crowbar_theme::builtin_theme(id).unwrap().colors);
        assert_eq!(wallpaper_pixels(&fx), Some(vec![200, 100, 10, 255]));
        assert_ne!(after.background_revision, before.background_revision);
        assert_eq!(load_identity(&fx.paths).unwrap().selected_background(), Some(name));
        assert!(!personal.exists());
        assert!(installed.is_dir());
        assert!(delete_custom_theme(&fx.paths, id).is_err());
        assert!(store.load_active() == after);
    }
}

#[test]
fn deleting_an_inactive_override_cannot_overwrite_a_newer_choice_in_preferences() {
    let fx = Fixture::new("stale-override");
    let store = fx.paths.theme_store();
    let mut personal = crowbar_theme::builtin::nord();
    personal.id = "nullkeel-dark".into();
    let folder = store.user_themes_dir().join(&personal.id);
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join("theme.json"), serde_json::to_vec(&personal).unwrap()).unwrap();
    store.apply_theme(&personal.id, None, None).unwrap();
    let saved = AppearancePreferences {
        theme: Theme::WarmPaper,
        ..Default::default()
    };
    fs::write(store.appearance_path(), serde_json::to_vec(&saved).unwrap()).unwrap();
    fs::File::open(store.current_theme_path())
        .unwrap()
        .set_modified(UNIX_EPOCH)
        .unwrap();
    let active = store.load_active();
    assert_eq!(active.theme_id, "warm-paper");
    delete_custom_theme(&fx.paths, &personal.id).unwrap();
    assert!(store.load_active() == active);
    assert_eq!(load_preferences(&fx.paths).unwrap(), Some(saved));
    assert!(!folder.exists());
}
