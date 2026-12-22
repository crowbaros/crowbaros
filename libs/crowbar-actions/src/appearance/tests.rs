// SPDX-License-Identifier: MIT

mod applications;
mod live;
mod profiles;

use super::*;
use crate::dispatch::run_json;
use crate::error::ErrorKind;
use serde_json::json;
use std::cell::Cell;
use std::fs;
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

fn default_apps(id: &str) -> std::collections::BTreeMap<crowbar_theme::applications::Application, AppAppearance> {
    use crowbar_theme::{applications::Application, store::AppSupport};
    [
        (Application::Editor, AppSupport::Live),
        (Application::Foot, AppSupport::NewWindow),
        (Application::Ghostty, AppSupport::NotConfigured),
    ]
    .map(|(app, support)| {
        (
            app,
            AppAppearance {
                choice: Default::default(),
                theme_id: Some(id.to_owned()),
                available: true,
                retained: false,
                dark_available: true,
                light_available: matches!(id, "nullkeel-dark" | "nullkeel-light"),
                support,
            },
        )
    })
    .into()
}

#[test]
fn every_reader_returns_unsaved_defaults_without_creating_files() {
    let fx = Fixture::new("defaults");
    let got = get(&fx.paths).unwrap();
    assert_eq!(
        got,
        Appearance {
            apps: default_apps("nullkeel-dark"),
            revision: 0,
            visuals: Default::default(),
            typography: Default::default(),
            icons: Default::default(),
            cursor: Default::default(),
            wallpaper_pinned: false,
            theme_id: "nullkeel-dark".into(),
            accent: crowbar_theme::personalization::Accents::default().resolve(&Theme::Dark.builtin().colors, false),
            theme_accent: None,
            personal_theme: false,
            background: Some("signal-feather.png".into()),
            background_revision: None,
            selected_background: Some("signal-feather.png".into()),
            wallpaper_origin: WallpaperKind::BuiltIn,
            wallpaper_revision: None,
            theme: Theme::Dark,
            wallpaper: Wallpaper::SignalFeather,
            studio: false,
            reduced_motion: true,
            high_contrast: false,
            text_size: Default::default(),
            contrast_adjusted: false,
            custom_wallpaper: false,
            automation_paused: false,
        }
    );
    let (draft, active) = load_for_edit(&fx.paths).unwrap();
    assert_eq!(draft.choice().revision(), 0);
    assert_eq!(draft.saved(), None);
    assert_eq!(draft.preferences(), &AppearancePreferences::default());
    assert_eq!(draft.theme_id(), Theme::Dark.theme_id());
    assert!(draft.uses_builtin_theme());
    assert!(draft.uses_builtin_wallpaper());
    assert_eq!(load_preferences(&fx.paths).unwrap(), None);
    assert_eq!(load_active_theme(&fx.paths), active);
    assert_eq!(load_identity(&fx.paths).unwrap().theme_id, draft.theme_id());
    assert!(!fx.paths.config_dir().exists());
}

#[test]
fn set_publishes_one_revision_and_writes_the_app_files() {
    let fx = Fixture::new("set-roundtrip");
    let updated = set(
        &fx.paths,
        &AppearanceSetArgs {
            theme: Some(Theme::Light),
            wallpaper: Some(Wallpaper::Nightwatch),
            studio: Some(false),
            reduced_motion: Some(false),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(
        updated,
        Appearance {
            apps: default_apps("nullkeel-light"),
            revision: 1,
            visuals: Default::default(),
            typography: Default::default(),
            icons: Default::default(),
            cursor: Default::default(),
            wallpaper_pinned: false,
            theme_id: "nullkeel-light".into(),
            personal_theme: false,
            accent: crowbar_theme::personalization::Accents::default().resolve(&Theme::Light.builtin().colors, false),
            theme_accent: None,
            background: Some("nightwatch.png".into()),
            background_revision: None,
            selected_background: Some("nightwatch.png".into()),
            wallpaper_origin: WallpaperKind::BuiltIn,
            wallpaper_revision: None,
            theme: Theme::Light,
            wallpaper: Wallpaper::Nightwatch,
            studio: false,
            reduced_motion: false,
            high_contrast: false,
            text_size: Default::default(),
            contrast_adjusted: false,
            custom_wallpaper: false,
            automation_paused: false,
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
    let saved = ts.saved_appearance().unwrap().unwrap();
    assert_eq!(saved.revision(), 1);
    assert_eq!(saved.preferences(), prefs);
    assert_eq!(saved.active(&ts), active);
    assert_eq!(load_for_edit(&fx.paths).unwrap().0.choice(), &saved);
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
    assert!(!fx.paths.config_dir().exists());
}

#[test]
fn invalid_or_unsupported_active_references_block_reads_and_writes() {
    let fx = Fixture::new("corrupt");
    let store = fx.paths.theme_store();
    let paths = &fx.paths;
    apply_theme(paths, "nord", None).unwrap();
    let head = store.active_path();
    let mut unsupported: serde_json::Value = serde_json::from_slice(&fs::read(&head).unwrap()).unwrap();
    unsupported["schema_version"] = 99.into();
    for bad in [b"not valid json".to_vec(), serde_json::to_vec(&unsupported).unwrap()] {
        fs::write(&head, &bad).unwrap();
        assert_eq!(get(paths).unwrap_err().kind, ErrorKind::CorruptState);
        assert_eq!(load_for_edit(paths).unwrap_err().kind, ErrorKind::CorruptState);
        assert_eq!(load_preferences(paths).unwrap_err().kind, ErrorKind::CorruptState);
        assert_eq!(load_identity(paths).unwrap_err().kind, ErrorKind::CorruptState);
        assert_eq!(load_active_theme(paths), crowbar_theme::ActiveTheme::fallback());
        let update = AppearanceSetArgs {
            theme: Some(Theme::Light),
            ..Default::default()
        };
        assert_eq!(set(paths, &update).unwrap_err().kind, ErrorKind::CorruptState);
        assert_eq!(fs::read(&head).unwrap(), bad);
    }
}

#[test]
fn wallpaper_update_clears_custom_wallpaper_while_other_updates_preserve_it() {
    let fx = Fixture::new("custom-wallpaper");
    set_personal_wallpaper(&fx.paths, &revision(&fx), 1, 1, &[20, 40, 50, 255]).unwrap();
    let original = wallpaper_bytes(&fx.paths).unwrap();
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
    assert_eq!(wallpaper_bytes(&fx.paths).unwrap(), original);

    let after_wp = set(
        &fx.paths,
        &AppearanceSetArgs {
            wallpaper: Some(Wallpaper::SignalFeather),
            ..Default::default()
        },
    )
    .unwrap();
    assert!(!after_wp.custom_wallpaper);
    assert!(wallpaper_bytes(&fx.paths).is_none());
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
    assert!(!fx.paths.theme_store().active_path().exists());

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
        path: fx.paths.theme_store().appearance_directory(),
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

    let held = fx.paths.theme_store().lock_appearance().unwrap();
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
fn reduced_motion_only_preserves_a_theme_that_left_the_catalog() {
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
    assert!(rm_res.theme_sync_warning.is_none());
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

pub(super) const ONE_ORANGE_PIXEL_PNG: [u8; 70] = [
    137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1, 8, 6, 0, 0, 0, 31, 21, 196,
    137, 0, 0, 0, 13, 73, 68, 65, 84, 120, 156, 99, 56, 145, 194, 245, 31, 0, 5, 100, 2, 54, 221, 224, 203, 169, 0, 0,
    0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
];

#[test]
fn wallpaper_pin_and_follow_return_to_the_theme_picture_without_exposing_the_source() {
    let fx = Fixture::new("pin-follow");
    save_own_themes(&fx);
    let picture = fx.root.join("family-portrait.png");
    fs::write(&picture, ONE_BLUE_PIXEL_PNG).unwrap();
    apply_theme_result(&fx.paths, "fixture", Some("second.png")).unwrap();
    let (_, pinned) = run_json("wallpaper", "pin", json!({"path":picture}), &fx.paths).unwrap();
    assert_eq!(pinned["wallpaper_pinned"], true);
    assert_eq!(pinned["wallpaper_origin"], "personal");
    assert_eq!(pinned["revision"], 2);
    assert!(pinned["selected_background"].is_null());
    assert!(!pinned.to_string().contains("family-portrait"));
    assert_eq!(wallpaper_pixels(&fx).unwrap(), [10, 100, 200, 255]);
    fs::remove_file(&picture).unwrap();
    for id in ["plain", "fixture"] {
        let (_, reply) = run_json("theme", "apply", json!({"id":id}), &fx.paths).unwrap();
        assert_eq!(reply["wallpaper_pinned"], true);
        assert_eq!(reply["wallpaper_revision"], pinned["wallpaper_revision"]);
    }
    let (_, followed) = run_json("wallpaper", "follow", json!({}), &fx.paths).unwrap();
    assert_eq!(followed["wallpaper_pinned"], false);
    assert_eq!(followed["wallpaper_origin"], "bundled");
    assert_eq!(followed["selected_background"], "second.png");
    assert_eq!(followed["revision"], 5);
    assert_eq!(wallpaper_pixels(&fx).unwrap(), [200, 100, 10, 255]);
    let (_, current) = run_json("appearance", "get", json!({}), &fx.paths).unwrap();
    assert_eq!(current["wallpaper_pinned"], false);
    assert_eq!(current["wallpaper_revision"], followed["wallpaper_revision"]);
    for entry in fs::read_dir(fx.paths.theme_store().appearance_directory()).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|ext| ext == "json") {
            assert!(!fs::read_to_string(path).unwrap().contains("family-portrait"));
        }
    }
}

#[test]
fn wallpaper_pin_and_follow_fail_closed_on_missing_or_invalid_pictures() {
    let fx = Fixture::new("follow-missing");
    save_own_themes(&fx);
    apply_theme_result(&fx.paths, "fixture", Some("second.png")).unwrap();
    set_personal_wallpaper(&fx.paths, &revision(&fx), 1, 1, &[44; 4]).unwrap();
    let saved = revision(&fx);
    let pixels = wallpaper_bytes(&fx.paths);
    let picture = fx
        .paths
        .theme_store()
        .user_themes_dir()
        .join("fixture/backgrounds/second.png");
    fs::remove_file(&picture).unwrap();
    for broken in [false, true] {
        if broken {
            fs::write(&picture, b"not a picture").unwrap();
        }
        for (act, args) in [("pin", json!({"path":picture})), ("follow", json!({}))] {
            let error = run_json("wallpaper", act, args, &fx.paths).unwrap_err();
            assert!(!error.message.contains(fx.root.to_str().unwrap()));
            assert_eq!(revision(&fx), saved);
            assert_eq!(wallpaper_bytes(&fx.paths), pixels);
        }
    }
    fs::write(&picture, ONE_ORANGE_PIXEL_PNG).unwrap();
    assert!(run_json("wallpaper", "follow", json!({}), &fx.paths).is_ok());
}

#[test]
fn wallpaper_pin_treats_unidentified_pixels_as_private_until_released() {
    let fx = Fixture::new("unidentified-photo");
    let bytes = WallpaperOrigin::Ambiguous.encode(1, 1, [33; 16], &[21; 4]).unwrap();
    let store = fx.paths.theme_store();
    store
        .lock_appearance()
        .unwrap()
        .commit(
            &AppearancePreferences::default(),
            None,
            crowbar_theme::store::WallpaperEdit::Replace(&bytes),
        )
        .unwrap();
    let (_, current) = run_json("appearance", "get", json!({}), &fx.paths).unwrap();
    assert_eq!(current["wallpaper_origin"], "ambiguous");
    assert_eq!(current["wallpaper_pinned"], true);
    assert!(cycle_background_result(&fx.paths).is_err());
    assert_eq!(wallpaper_bytes(&fx.paths), Some(bytes));
    let (_, released) = run_json("wallpaper", "follow", json!({}), &fx.paths).unwrap();
    assert_eq!(released["wallpaper_origin"], "built-in");
    assert_eq!(released["selected_background"], "signal-feather.png");
    assert_eq!(released["wallpaper_pinned"], false);
    assert_eq!(wallpaper_bytes(&fx.paths), None);
}

#[test]
fn follow_preserves_the_pin_until_the_shell_asset_can_be_decoded() {
    let fx = Fixture::new("builtin-unavailable");
    set_personal_wallpaper(&fx.paths, &revision(&fx), 1, 1, &[83; 4]).unwrap();
    let pinned = revision(&fx);
    let asset = fx.root.join(pinned.preferences().wallpaper.asset_name());
    for damaged in [false, true] {
        if damaged {
            fs::write(&asset, b"corrupt").unwrap();
        }
        assert!(pictures::follow_builtin(&fx.paths, &pinned, &asset).is_err());
        assert_eq!(revision(&fx), pinned);
        assert_eq!(wallpaper_pixels(&fx).unwrap(), [83; 4]);
    }
    fs::write(&asset, ONE_BLUE_PIXEL_PNG).unwrap();
    let restored = pictures::follow_builtin(&fx.paths, &pinned, &asset).unwrap();
    assert_eq!(restored.appearance.revision, pinned.choice().revision() + 1);
    assert!(!restored.appearance.wallpaper_pinned);
    assert!(wallpaper_bytes(&fx.paths).is_none());
}

#[test]
fn direct_v1_choices_can_use_shipped_art_but_follow_requires_a_verified_personal_file() {
    let fx = Fixture::new("v1-shipped-art");
    let mut design = Theme::Dark.builtin();
    design.id = "harbor".into();
    design.name = "Harbor".into();
    design.backgrounds = vec!["nightwatch.png".into()];
    let folder = fx.paths.theme_store().user_themes_dir().join(&design.id);
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join("theme.json"), serde_json::to_vec(&design).unwrap()).unwrap();
    let saved = apply_theme_result(&fx.paths, &design.id, None).unwrap();
    assert!(saved.appearance.personal_theme);
    assert_eq!(saved.appearance.selected_background.as_deref(), Some("nightwatch.png"));
    let pixels = wallpaper_pixels(&fx).unwrap();
    set_personal_wallpaper(&fx.paths, &saved.revision, 1, 1, &[45; 4]).unwrap();
    let pinned = revision(&fx);
    assert!(follow_theme_wallpaper(&fx.paths, &pinned).is_err());
    assert_eq!(revision(&fx), pinned);
    assert_eq!(wallpaper_pixels(&fx).unwrap(), [45; 4]);
    set_background(&fx.paths, "nightwatch.png").unwrap();
    assert_eq!(wallpaper_pixels(&fx).unwrap(), pixels);
}

#[test]
fn follow_never_substitutes_a_shipped_file_for_missing_personal_artwork() {
    let fx = Fixture::new("personal-filename-collision");
    let source = fx.root.join("nightwatch.png");
    fs::write(&source, ONE_BLUE_PIXEL_PNG).unwrap();
    let design = Theme::Dark.builtin();
    let created = save_custom_theme(&fx.paths, "Moonrise", design.colors, design.appearance, &[source], true).unwrap();
    let file = created.root_dir.unwrap().join("backgrounds/nightwatch.png");
    assert_eq!(wallpaper_pixels(&fx).unwrap(), [10, 100, 200, 255]);
    set_personal_wallpaper(&fx.paths, &revision(&fx), 1, 1, &[27; 4]).unwrap();
    let pinned = revision(&fx);
    fs::remove_file(&file).unwrap();
    for damaged in [false, true] {
        if damaged {
            fs::write(&file, b"not an image").unwrap();
        }
        assert!(follow_theme_wallpaper(&fx.paths, &pinned).is_err());
        assert_eq!(revision(&fx), pinned);
        assert_eq!(wallpaper_pixels(&fx).unwrap(), [27; 4]);
    }
    fs::write(file, ONE_BLUE_PIXEL_PNG).unwrap();
    let follow = follow_theme_wallpaper(&fx.paths, &pinned).unwrap();
    assert_eq!(follow.appearance.selected_background.as_deref(), Some("nightwatch.png"));
    assert_eq!(wallpaper_pixels(&fx).unwrap(), [10, 100, 200, 255]);
}

#[test]
fn following_a_design_without_art_returns_to_the_builtin_wallpaper() {
    let fx = Fixture::new("plain-design");
    save_own_themes(&fx);
    set_personal_wallpaper(&fx.paths, &revision(&fx), 1, 1, &[76; 4]).unwrap();
    let pinned = apply_theme_result(&fx.paths, "plain", None).unwrap();
    assert!(pinned.appearance.wallpaper_pinned);
    let restored = follow_theme_wallpaper(&fx.paths, &pinned.revision).unwrap();
    assert!(!restored.appearance.wallpaper_pinned);
    assert_eq!(restored.appearance.theme_id, "plain");
    assert!(wallpaper_bytes(&fx.paths).is_none());
}

#[test]
fn a_pinned_picture_survives_creating_and_applying_a_personal_design() {
    let fx = Fixture::new("pinned-create");
    set_personal_wallpaper(&fx.paths, &revision(&fx), 1, 1, &[39; 4]).unwrap();
    let pixels = wallpaper_bytes(&fx.paths).unwrap();
    let path = fx.root.join("blue.png");
    fs::write(&path, ONE_BLUE_PIXEL_PNG).unwrap();
    let builtin = Theme::Dark.builtin();
    let created = save_custom_theme(&fx.paths, "Ocean", builtin.colors, builtin.appearance, &[path], true).unwrap();
    let choice = revision(&fx);
    assert_eq!(choice.theme_id(), created.id);
    assert_eq!(wallpaper_bytes(&fx.paths), Some(pixels));
    let result = follow_theme_wallpaper(&fx.paths, &choice).unwrap();
    assert_eq!(result.appearance.selected_background.as_deref(), Some("blue.png"));
    assert_eq!(wallpaper_pixels(&fx).unwrap(), [10, 100, 200, 255]);
}

#[test]
fn a_pinned_picture_survives_deleting_the_active_design_even_without_an_installed_catalog() {
    let fx = Fixture::new("pinned-delete");
    save_own_themes(&fx);
    apply_theme_result(&fx.paths, "fixture", Some("first.png")).unwrap();
    set_personal_wallpaper(&fx.paths, &revision(&fx), 1, 1, &[44; 4]).unwrap();
    let pixels = wallpaper_bytes(&fx.paths).unwrap();
    delete_custom_theme(&fx.paths, "fixture").unwrap();
    let choice = revision(&fx);
    assert_eq!(choice.theme_id(), "nullkeel-dark");
    assert_eq!(wallpaper_bytes(&fx.paths), Some(pixels));
    assert!(follow_theme_wallpaper(&fx.paths, &choice).is_ok());
}

#[test]
fn a_pinned_picture_cannot_be_released_by_a_stale_or_unverified_follow_request() {
    let fx = Fixture::new("pinned-stale");
    save_own_themes(&fx);
    apply_theme_result(&fx.paths, "fixture", Some("second.png")).unwrap();
    set_personal_wallpaper(&fx.paths, &revision(&fx), 1, 1, &[33; 4]).unwrap();
    let first = revision(&fx);
    set_personal_wallpaper(&fx.paths, &first, 1, 1, &[44; 4]).unwrap();
    let second = revision(&fx);
    let pixels = wallpaper_bytes(&fx.paths);
    let stale = follow_theme_wallpaper(&fx.paths, &first).unwrap_err();
    assert_eq!(stale.kind(), ErrorKind::Conflict);
    assert_eq!(revision(&fx), second);
    let store = fx.paths.theme_store();
    let mut design = store.get_theme("fixture").unwrap();
    let file = store.user_themes_dir().join(&design.id).join("theme.json");
    design.name = "Winter".into();
    fs::write(file, serde_json::to_vec(&design).unwrap()).unwrap();
    let renamed = follow_theme_wallpaper(&fx.paths, &second).unwrap_err();
    assert_eq!(renamed.kind(), ErrorKind::Conflict);
    assert_eq!(revision(&fx).choice(), second.choice());
    assert_eq!(wallpaper_bytes(&fx.paths), pixels);
}

#[test]
fn a_pinned_picture_restores_the_previous_preset_background_after_a_palette_change() {
    let fx = Fixture::new("pinned-preset");
    let preset = |theme, wallpaper| {
        set(
            &fx.paths,
            &AppearanceSetArgs {
                theme: Some(theme),
                wallpaper,
                ..Default::default()
            },
        )
        .unwrap()
    };
    preset(Theme::Dark, Some(Wallpaper::Nightwatch));
    preset(Theme::Light, Some(Wallpaper::QuietSignal));
    set_personal_wallpaper(&fx.paths, &revision(&fx), 1, 1, &[55; 4]).unwrap();
    let pixels = wallpaper_bytes(&fx.paths);
    assert!(preset(Theme::Dark, None).wallpaper_pinned);
    assert_eq!(wallpaper_bytes(&fx.paths), pixels);
    let restored = follow_theme_wallpaper(&fx.paths, &revision(&fx)).unwrap();
    assert_eq!(
        restored.appearance.selected_background.as_deref(),
        Some("nightwatch.png")
    );
    assert_eq!(
        preset(Theme::Light, None).selected_background.as_deref(),
        Some("quiet-signal.png")
    );
}

#[test]
fn a_preset_remembers_art_outside_the_three_wallpapers_through_pin_and_follow() {
    let fx = Fixture::new("preset-hoarfrost");
    let pictures = fx.paths.theme_store().system_dir().join("nullkeel-light/backgrounds");
    fs::create_dir_all(&pictures).unwrap();
    fs::write(pictures.join("hoarfrost.png"), ONE_ORANGE_PIXEL_PNG).unwrap();
    let choose = |theme| {
        set(
            &fx.paths,
            &AppearanceSetArgs {
                theme: Some(theme),
                ..Default::default()
            },
        )
        .unwrap()
    };
    apply_theme_result(&fx.paths, "nullkeel-light", Some("hoarfrost.png")).unwrap();
    set_personal_wallpaper(&fx.paths, &revision(&fx), 1, 1, &[15; 4]).unwrap();
    choose(Theme::Dark);
    let back = choose(Theme::Light);
    assert_eq!(back.background.as_deref(), Some("hoarfrost.png"));
    assert!(back.wallpaper_pinned);
    assert_eq!(wallpaper_pixels(&fx).unwrap(), [15; 4]);
    let released = follow_theme_wallpaper(&fx.paths, &revision(&fx)).unwrap();
    assert_eq!(
        released.appearance.selected_background.as_deref(),
        Some("hoarfrost.png")
    );
    assert_eq!(wallpaper_pixels(&fx).unwrap(), [200, 100, 10, 255]);
    choose(Theme::Dark);
    assert_eq!(
        choose(Theme::Light).selected_background.as_deref(),
        Some("hoarfrost.png")
    );
    assert_eq!(wallpaper_pixels(&fx).unwrap(), [200, 100, 10, 255]);
}

#[test]
fn a_pinned_picture_keeps_other_design_choices_when_history_restores_an_older_save() {
    let fx = Fixture::new("pinned-restore");
    save_own_themes(&fx);
    apply_theme_result(&fx.paths, "plain", None).unwrap();
    apply_theme_result(&fx.paths, "fixture", Some("second.png")).unwrap();
    restore(
        &fx.paths,
        &AppearanceRestoreArgs {
            revision: 1,
            expected_revision: Some(2),
        },
    )
    .unwrap();
    set_personal_wallpaper(&fx.paths, &revision(&fx), 1, 1, &[44; 4]).unwrap();
    let back = apply_theme_result(&fx.paths, "fixture", None).unwrap();
    assert!(back.appearance.wallpaper_pinned);
    let restored = follow_theme_wallpaper(&fx.paths, &back.revision).unwrap();
    assert_eq!(restored.appearance.selected_background.as_deref(), Some("second.png"));
    assert_eq!(wallpaper_pixels(&fx).unwrap(), [200, 100, 10, 255]);
}

#[test]
fn a_pinned_picture_follows_theme_switches_and_refuses_automatic_cycles() {
    let fx = Fixture::new("pinned-switch");
    save_own_themes(&fx);
    apply_theme_result(&fx.paths, "fixture", Some("second.png")).unwrap();
    set_personal_wallpaper(&fx.paths, &revision(&fx), 1, 1, &[61, 75, 37, 255]).unwrap();
    let pixels = wallpaper_bytes(&fx.paths).unwrap();
    for id in ["plain", "fixture"] {
        let saved = apply_theme_result(&fx.paths, id, None).unwrap();
        assert_eq!(saved.appearance.theme_id, id);
        assert_eq!(saved.appearance.wallpaper_origin, WallpaperKind::Personal);
        assert_eq!(saved.appearance.selected_background, None);
        assert_eq!(wallpaper_bytes(&fx.paths).as_ref(), Some(&pixels));
    }
    let before = get(&fx.paths).unwrap();
    assert_eq!(before.background.as_deref(), Some("second.png"));
    let error = cycle_background_result(&fx.paths).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Conflict);
    assert_eq!(get(&fx.paths).unwrap(), before);
    assert_eq!(wallpaper_bytes(&fx.paths).as_ref(), Some(&pixels));
}

#[test]
fn a_cycle_while_a_personal_picture_is_pinned_cannot_publish_a_change() {
    let fx = Fixture::new("pinned-cycle");
    save_own_themes(&fx);
    apply_theme_result(&fx.paths, "fixture", Some("second.png")).unwrap();
    set_personal_wallpaper(&fx.paths, &revision(&fx), 1, 1, &[33, 98, 56, 255]).unwrap();
    let initial = revision(&fx);
    assert!(cycle_background_result(&fx.paths).is_err());
    assert_eq!(revision(&fx), initial);
}

#[test]
fn revisiting_a_design_uses_its_own_background_after_history_rolls_over() {
    let fx = Fixture::new("per-theme");
    save_own_themes(&fx);
    let saved = apply_theme_result(&fx.paths, "fixture", Some("second.png")).unwrap();
    let orange = wallpaper_pixels(&fx).unwrap();
    apply_theme_result(&fx.paths, "plain", None).unwrap();
    for i in 0..33 {
        set(
            &fx.paths,
            &AppearanceSetArgs {
                studio: Some(i % 2 == 0),
                ..Default::default()
            },
        )
        .unwrap();
    }
    let shown = ThemeTrial::stage(&fx.paths, "fixture", None).unwrap();
    assert_eq!(shown.active(false).background, saved.appearance.background);
    let back = apply_theme_result(&fx.paths, "fixture", None).unwrap();
    assert_eq!(back.appearance.selected_background.as_deref(), Some("second.png"));
    assert_eq!(wallpaper_pixels(&fx), Some(orange));
}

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
fn a_checked_draft_detects_a_renamed_active_design_even_with_identical_colors() {
    let fx = Fixture::new("renamed-design");
    save_own_themes(&fx);
    apply_theme(&fx.paths, "fixture", Some("second.png")).unwrap();
    let base = revision(&fx);
    let store = fx.paths.theme_store();
    let mut theme = store.get_theme("fixture").unwrap();
    theme.name = "Winter".into();
    let file = store.user_themes_dir().join(&theme.id).join("theme.json");
    fs::write(file, serde_json::to_vec(&theme).unwrap()).unwrap();
    apply_theme(&fx.paths, "fixture", Some("second.png")).unwrap();
    let current = revision(&fx);
    let error = save_checked(
        &fx.paths,
        base.preferences(),
        &base,
        AppearanceEdits {
            theme: true,
            ..Default::default()
        },
        &NoAnimations,
    )
    .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Conflict);
    assert_eq!(revision(&fx), current);
}

#[test]
fn a_shadowed_builtin_keeps_its_own_thumbnails_and_selected_artwork() {
    let fx = Fixture::new("builtin-images");
    let store = fx.paths.theme_store();
    let builtin = Theme::Light.builtin();
    let mut copy = builtin.clone();
    copy.colors = crowbar_theme::builtin::nord().colors;
    let folder = store.user_themes_dir().join(&copy.id);
    fs::create_dir_all(folder.join("backgrounds")).unwrap();
    fs::write(folder.join("theme.json"), serde_json::to_vec(&copy).unwrap()).unwrap();
    let name = "hoarfrost.png";
    fs::write(folder.join("backgrounds").join(name), ONE_BLUE_PIXEL_PNG).unwrap();
    let personal = store.get_theme(&copy.id).unwrap();
    assert!(!personal.builtin);
    let one = preview_background(&fx.paths, &personal, name).unwrap();
    let two = preview_background(&fx.paths, &builtin, name).unwrap();
    assert_ne!(one.digest, two.digest);
    let mut draft = CatalogEdit {
        photo: None,
        personalization: None,
        expected_revision: None,
        theme: &builtin,
        background: Some(name),
        digest: Some(one.digest),
        studio: Some(true),
        reduced_motion: Some(false),
        high_contrast: None,
        text_size: None,
    };
    let base = revision(&fx);
    assert_eq!(
        save_catalog_checked(&fx.paths, &base, draft, &NoAnimations)
            .unwrap_err()
            .kind(),
        ErrorKind::Conflict
    );
    assert_eq!(revision(&fx), base);
    draft.digest = Some(two.digest);
    let outcome = save_catalog_checked(&fx.paths, &base, draft, &NoAnimations).unwrap();
    assert!(outcome.revision.choice().matches_theme(&builtin));
    assert!(outcome.appearance.studio && !outcome.appearance.reduced_motion);
    assert_eq!(outcome.appearance.selected_background.as_deref(), Some(name));
    assert_eq!(store.appearance_history().unwrap().len(), 1);
    assert_ne!(wallpaper_pixels(&fx).unwrap().len(), 4);
    assert_eq!(revision(&fx), outcome.revision);
    assert_eq!(store.get_theme(&copy.id).as_ref(), Some(&personal));
    assert_eq!(cycle_background(&fx.paths).unwrap_err().kind(), ErrorKind::Conflict);
}

#[test]
fn editing_only_the_current_designs_background_records_a_wallpaper_change() {
    let fx = Fixture::new("catalog-picture");
    save_own_themes(&fx);
    apply_theme(&fx.paths, "fixture", Some("first.png")).unwrap();
    let expected = revision(&fx);
    let store = fx.paths.theme_store();
    let theme = store.get_theme("fixture").unwrap();
    let edit = CatalogEdit {
        photo: None,
        personalization: None,
        expected_revision: None,
        theme: &theme,
        background: Some("second.png"),
        digest: None,
        studio: None,
        reduced_motion: None,
        high_contrast: None,
        text_size: None,
    };
    let saved = save_catalog_checked(&fx.paths, &expected, edit, &NoAnimations).unwrap();
    assert_eq!(saved.appearance.selected_background.as_deref(), Some("second.png"));
    let history = store.appearance_history().unwrap();
    assert_eq!(history[0].fields, [AppearanceField::Wallpaper]);
    assert_eq!(history[0].source, ChangeSource::Wallpaper);
}

#[test]
fn a_catalog_picture_and_accent_edit_is_an_appearance_change() {
    let fx = Fixture::new("mixed-accent-picture");
    save_own_themes(&fx);
    apply_theme(&fx.paths, "fixture", Some("first.png")).unwrap();
    let base = revision(&fx);
    let store = fx.paths.theme_store();
    let theme = store.get_theme("fixture").unwrap();
    let mut draft = base.choice().personalization().draft();
    draft.values.set_accent(&theme, Some("#ff8c42".parse().unwrap()));
    let edit = CatalogEdit {
        photo: None,
        personalization: Some(&draft),
        expected_revision: None,
        theme: &theme,
        background: Some("second.png"),
        digest: None,
        studio: None,
        reduced_motion: None,
        high_contrast: None,
        text_size: None,
    };
    let saved = save_catalog_checked(&fx.paths, &base, edit, &NoAnimations).unwrap();
    let history = store.appearance_history().unwrap();
    assert_eq!(history[0].revision, saved.appearance.revision);
    assert_eq!(history[0].fields, [AppearanceField::Accent, AppearanceField::Wallpaper]);
    assert_eq!(history[0].source, ChangeSource::Appearance);
    let mut active = saved.active_theme;
    assert!(active.background_path.take().is_some());
    assert_eq!(saved.revision.choice().active_without_path(), active);
}

#[test]
fn desktop_preview_keeps_committed_pixels_after_a_catalog_replacement_and_honors_a_photo() {
    let fx = Fixture::new("desktop-preview");
    save_own_themes(&fx);
    let store = fx.paths.theme_store();
    let design = store.get_theme("fixture").unwrap();
    let original = preview_background(&fx.paths, &design, "second.png").unwrap();
    apply_theme(&fx.paths, "fixture", Some("second.png")).unwrap();
    let base = revision(&fx);
    let path = store.user_themes_dir().join("fixture/backgrounds/second.png");
    fs::write(&path, ONE_BLUE_PIXEL_PNG).unwrap();
    let replacement = preview_background(&fx.paths, &design, "second.png").unwrap();
    assert_ne!(original.rgba, replacement.rgba);
    let shown = preview_wallpaper(&fx.paths, &base, None).unwrap();
    assert_eq!(shown.rgba, original.rgba);
    assert_eq!(revision(&fx), base);
    fs::remove_file(&path).unwrap();
    assert_eq!(preview_wallpaper(&fx.paths, &base, None).unwrap().rgba, original.rgba);
    let photo = [12, 22, 50, 255];
    set_personal_wallpaper(&fx.paths, &base, 1, 1, &photo).unwrap();
    let pinned = revision(&fx);
    assert_eq!(preview_wallpaper(&fx.paths, &pinned, None).unwrap().rgba, photo);
    let builtin = preview_wallpaper(&fx.paths, &pinned, Some(Wallpaper::SignalFeather)).unwrap();
    assert!(builtin.width <= 384 && builtin.height <= 216);
    assert_ne!(builtin.rgba, photo);
    assert_eq!(revision(&fx), pinned);
}

#[test]
fn a_catalog_draft_commits_the_chosen_art_and_switches_as_one_change() {
    let fx = Fixture::new("catalog-draft");
    save_own_themes(&fx);
    let base = revision(&fx);
    let theme = theme_catalog(&fx.paths)
        .themes
        .into_iter()
        .find(|t| t.id == "fixture")
        .unwrap();
    let picture = preview_background(&fx.paths, &theme, "second.png").unwrap();
    assert_eq!((picture.width, picture.height), (1, 1));
    assert!(!fx.paths.theme_store().appearance_directory().exists());
    let draft = CatalogEdit {
        photo: None,
        personalization: None,
        expected_revision: None,
        theme: &theme,
        background: Some("second.png"),
        digest: Some(picture.digest),
        studio: Some(true),
        reduced_motion: Some(false),
        high_contrast: None,
        text_size: None,
    };
    let motion = FakeMotion {
        reduced: Cell::new(true),
        fail: true,
    };
    let error = save_catalog_checked(&fx.paths, &base, draft, &motion).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Unavailable);
    assert_eq!(revision(&fx), base);
    let saved = save_catalog_checked(&fx.paths, &base, draft, &NoAnimations).unwrap();
    assert_eq!(saved.appearance.revision, 1);
    assert_eq!(saved.applications.unwrap().revision, 1);
    assert!(saved.appearance.studio && !saved.appearance.reduced_motion);
    assert_eq!(saved.revision.choice().colors(), &theme.colors);
    assert!(saved.revision.choice().matches_theme(&theme));
    assert_eq!(saved.appearance.selected_background.as_deref(), Some("second.png"));
    assert_eq!(saved.appearance, get(&fx.paths).unwrap());
    let history = fx.paths.theme_store().appearance_history().unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].fields.len(), 4);
    let error = save_catalog_checked(&fx.paths, &base, draft, &NoAnimations).unwrap_err();
    assert!(matches!(error, AppearanceError::Conflict { fields, .. } if fields.len() == 4));
    assert_eq!(revision(&fx), saved.revision);
}

#[test]
fn a_catalog_draft_refuses_replaced_art_or_design_and_merges_untouched_fields() {
    let fx = Fixture::new("catalog-replacement");
    save_own_themes(&fx);
    let base = revision(&fx);
    let store = fx.paths.theme_store();
    let theme = store.get_theme("fixture").unwrap();
    let picture = preview_background(&fx.paths, &theme, "second.png").unwrap();
    let draft = CatalogEdit {
        photo: None,
        personalization: None,
        expected_revision: None,
        theme: &theme,
        background: Some("second.png"),
        digest: Some(picture.digest),
        studio: None,
        reduced_motion: None,
        high_contrast: None,
        text_size: None,
    };
    let dir = store.user_themes_dir().join("fixture");
    let path = dir.join("backgrounds/second.png");
    fs::write(&path, ONE_BLUE_PIXEL_PNG).unwrap();
    let refuses = || {
        assert_eq!(
            save_catalog_checked(&fx.paths, &base, draft, &NoAnimations)
                .unwrap_err()
                .kind(),
            ErrorKind::Conflict
        );
        assert_eq!(revision(&fx), base);
    };
    refuses();
    fs::write(&path, ONE_ORANGE_PIXEL_PNG).unwrap();
    let mut other = theme.clone();
    other.colors = crowbar_theme::builtin::tokyo_night().colors;
    fs::write(dir.join("theme.json"), serde_json::to_vec(&other).unwrap()).unwrap();
    refuses();
    fs::write(dir.join("theme.json"), serde_json::to_vec(&theme).unwrap()).unwrap();
    set(
        &fx.paths,
        &AppearanceSetArgs {
            studio: Some(true),
            reduced_motion: Some(false),
            ..Default::default()
        },
    )
    .unwrap();
    let saved = save_catalog_checked(&fx.paths, &base, draft, &NoAnimations).unwrap();
    assert_eq!(saved.appearance.revision, 2);
    assert_eq!(saved.appearance.background.as_deref(), Some("second.png"));
    assert!(saved.appearance.studio && !saved.appearance.reduced_motion);
    assert_eq!(saved.revision.choice().colors(), &theme.colors);
}

#[test]
fn choosing_a_catalog_design_preserves_a_personal_picture_until_a_background_is_chosen() {
    let fx = Fixture::new("catalog-photo");
    save_own_themes(&fx);
    let store = fx.paths.theme_store();
    set_personal_wallpaper(&fx.paths, &revision(&fx), 1, 1, &[19; 4]).unwrap();
    let base = revision(&fx);
    let theme = store.get_theme("fixture").unwrap();
    let mut draft = CatalogEdit {
        photo: None,
        personalization: None,
        expected_revision: None,
        theme: &theme,
        background: None,
        digest: None,
        studio: None,
        reduced_motion: None,
        high_contrast: None,
        text_size: None,
    };
    let saved = save_catalog_checked(&fx.paths, &base, draft, &NoAnimations).unwrap();
    assert_eq!(saved.appearance.wallpaper_origin, WallpaperKind::Personal);
    assert_eq!(saved.appearance.selected_background, None);
    assert_eq!(
        saved.revision.choice().wallpaper_bytes(&store).unwrap(),
        base.choice().wallpaper_bytes(&store).unwrap()
    );
    draft.background = Some("first.png");
    let saved = save_catalog_checked(&fx.paths, &saved.revision, draft, &NoAnimations).unwrap();
    assert_eq!(saved.appearance.wallpaper_origin, WallpaperKind::Bundled);
    assert_eq!(saved.appearance.selected_background.as_deref(), Some("first.png"));
}

#[test]
fn catalog_reuse_keeps_revisions_distinct_and_rechecks_the_source() {
    let fx = Fixture::new("catalog-reuse");
    save_own_themes(&fx);
    let store = fx.paths.theme_store();
    let theme = store.get_theme("fixture").unwrap();
    let tile = preview_background(&fx.paths, &theme, "second.png").unwrap();
    let stage = || ThemeTrial::stage(&fx.paths, "fixture", Some("second.png"));
    let first = stage().unwrap();
    let second = stage().unwrap();
    assert_ne!(
        first.wallpaper().unwrap().revision,
        second.wallpaper().unwrap().revision
    );
    for trial in [&first, &second] {
        assert_eq!(trial.background_digest(), Some(tile.digest));
        assert_eq!(
            crowbar_theme::wallpaper::decode(trial.pixels().unwrap()).unwrap().1,
            tile.rgba
        );
    }
    let path = store.resolve_background_path(&theme, Some("second.png")).unwrap();
    fs::write(&path, ONE_BLUE_PIXEL_PNG).unwrap();
    let changed = stage().unwrap();
    assert_ne!(changed.background_digest(), Some(tile.digest));
    assert_ne!(
        crowbar_theme::wallpaper::decode(changed.pixels().unwrap()).unwrap().1,
        tile.rgba
    );
    fs::remove_file(path).unwrap();
    assert!(stage().is_err());
}

#[test]
fn a_trial_stages_only_in_memory_then_keeps_the_previewed_picture_and_latest_switches() {
    let fx = Fixture::new("trial");
    save_own_themes(&fx);
    let store = fx.paths.theme_store();
    let trial = ThemeTrial::stage(&fx.paths, "fixture", Some("second.png")).unwrap();
    assert_eq!(trial.base_revision(), 0);
    let active = trial.active(false);
    assert_eq!(active.theme_id, "fixture");
    assert_eq!(active.background.as_deref(), Some("second.png"));
    assert_eq!(active.background_path, None);
    assert_eq!(active.colors, crowbar_theme::builtin::nord().colors);
    assert_eq!(trial.active(true).colors, crowbar_theme::ThemeColors::studio_neutral());
    let bytes = trial.pixels().unwrap().to_vec();
    let (info, rgba) = crowbar_theme::wallpaper::decode(&bytes).unwrap();
    assert_eq!(rgba, [200, 100, 10, 255]);
    assert_eq!(active.background_revision, Some(info.revision.clone()));
    assert_eq!(trial.wallpaper(), Some(&info));
    assert_eq!(get(&fx.paths).unwrap().revision, 0);
    assert_eq!(store.appearance_history().unwrap().len(), 0);
    assert!(!store.appearance_directory().exists());
    assert!(!fx.paths.config_dir().join("appearance.lock").exists());
    assert!(!fx.paths.config_dir().join("ghostty.conf").exists());
    assert!(!fx.paths.xdg_config_dir().join("gtk-3.0").exists());
    set(
        &fx.paths,
        &AppearanceSetArgs {
            studio: Some(true),
            reduced_motion: Some(false),
            ..Default::default()
        },
    )
    .unwrap();
    let kept = trial.apply(&fx.paths, true, || true).unwrap();
    assert_eq!(kept.appearance.revision, 2);
    assert!(kept.appearance.studio && !kept.appearance.reduced_motion);
    assert_eq!(kept.appearance.selected_background.as_deref(), Some("second.png"));
    assert_eq!(wallpaper_bytes(&fx.paths).unwrap(), bytes);
    assert_eq!(kept.applications.unwrap().revision, 2);
    assert!(store.appearance_history().unwrap()[0].from_agent);
}

#[test]
fn a_trial_protects_the_persons_photo_until_they_name_a_background() {
    let fx = Fixture::new("trial-photo");
    save_own_themes(&fx);
    set_personal_wallpaper(&fx.paths, &revision(&fx), 1, 1, &[57; 4]).unwrap();
    let original = wallpaper_bytes(&fx.paths);
    let trial = ThemeTrial::stage(&fx.paths, "fixture", None).unwrap();
    assert!(trial.keeps_photo());
    assert!(trial.pixels().is_none());
    assert_eq!(trial.active(false).background_revision, None);
    let kept = trial.apply(&fx.paths, false, || true).unwrap();
    assert_eq!(kept.appearance.wallpaper_origin, WallpaperKind::Personal);
    assert_eq!(wallpaper_bytes(&fx.paths), original);
    let trial = ThemeTrial::stage(&fx.paths, "fixture", Some("second.png")).unwrap();
    assert!(!trial.keeps_photo());
    assert!(trial.pixels().is_some());
    assert_eq!(wallpaper_bytes(&fx.paths), original);
    let kept = trial.apply(&fx.paths, false, || true).unwrap();
    assert_eq!(kept.appearance.wallpaper_origin, WallpaperKind::Bundled);
    assert_eq!(kept.appearance.selected_background.as_deref(), Some("second.png"));
}

#[test]
fn keeping_a_trial_rechecks_the_reviewed_file_and_conflicting_saves() {
    let fx = Fixture::new("trial-conflict");
    save_own_themes(&fx);
    let store = fx.paths.theme_store();
    let trial = ThemeTrial::stage(&fx.paths, "fixture", Some("second.png")).unwrap();
    let file = store.user_themes_dir().join("fixture/backgrounds/second.png");
    fs::write(&file, ONE_BLUE_PIXEL_PNG).unwrap();
    assert_eq!(
        trial.apply(&fx.paths, false, || true).unwrap_err().kind(),
        ErrorKind::Conflict
    );
    assert_eq!(get(&fx.paths).unwrap().revision, 0);
    let trial = ThemeTrial::stage(&fx.paths, "plain", None).unwrap();
    assert!(trial.pixels().is_none());
    assert!(!trial.keeps_photo());
    let saved = apply_theme_result(&fx.paths, "fixture", Some("first.png")).unwrap();
    assert_eq!(
        trial.apply(&fx.paths, false, || true).unwrap_err().kind(),
        ErrorKind::Conflict
    );
    assert_eq!(get(&fx.paths).unwrap(), saved.appearance);
    assert_eq!(store.appearance_history().unwrap().len(), 1);
}

#[test]
fn named_actions_list_without_writing_and_apply_the_named_background_under_studio_mode() {
    let fx = Fixture::new("named");
    let run = |thing, act, args| run_json(thing, act, args, &fx.paths).unwrap().1;
    let defaults = run("theme", "list", json!({}));
    assert_eq!(defaults["active"], run("appearance", "get", json!({})));
    assert!(!fx.paths.config_dir().exists());
    save_own_themes(&fx);
    let catalog = run("theme", "list", json!({}));
    assert!(!catalog.to_string().contains(fx.root.to_str().unwrap()));
    let entries = catalog["themes"].as_array().unwrap();
    assert!(entries.contains(&json!({
        "id": "fixture", "name": "Fixture", "theme": "dark",
        "personal_theme": true, "favorite": false, "recent_rank": null,
        "backgrounds": ["first.png", "second.png"]
    })));
    assert_eq!(catalog["next_offset"], json!(null));
    run("appearance", "set", json!({"studio": true, "reduced_motion": false}));
    for (thing, act, args, number, name) in [
        (
            "theme",
            "apply",
            json!({"id":"fixture", "background":"second.png"}),
            2,
            "second.png",
        ),
        ("wallpaper", "set", json!({"background":"first.png"}), 3, "first.png"),
        ("wallpaper", "next", json!({}), 4, "second.png"),
        ("theme", "apply", json!({"id":"fixture"}), 5, "second.png"),
    ] {
        let mut saved = run(thing, act, args);
        let report = saved.as_object_mut().unwrap().remove("applications").unwrap();
        assert_eq!(report["revision"], number);
        assert_eq!(saved["theme_id"], "fixture");
        assert_eq!(saved["personal_theme"], true);
        assert_eq!(saved["theme"], "dark");
        assert_eq!(saved["studio"], true);
        assert_eq!(saved["reduced_motion"], false);
        assert_eq!(saved["revision"], number);
        assert_eq!(saved["wallpaper_origin"], "bundled");
        assert_eq!(saved["selected_background"], name);
        assert_eq!(saved["background"], name);
        assert_eq!(saved["wallpaper_revision"], saved["background_revision"]);
        assert_eq!(saved["wallpaper_revision"].as_str().unwrap().len(), 32);
        assert_eq!(saved, run("appearance", "get", json!({})));
        assert_eq!(saved, run("theme", "list", json!({}))["active"]);
        assert_eq!(saved, serde_json::to_value(get(&fx.paths).unwrap()).unwrap());
    }
}

#[test]
fn reapplying_a_changed_personal_palette_uses_its_first_background_even_in_studio_mode() {
    let fx = Fixture::new("same-id-new-palette");
    save_own_themes(&fx);
    let paths = &fx.paths;
    let store = paths.theme_store();
    set(
        paths,
        &AppearanceSetArgs {
            studio: Some(true),
            ..Default::default()
        },
    )
    .unwrap();
    apply_theme(paths, "fixture", Some("second.png")).unwrap();
    let saved = revision(&fx);
    let mut replacement = store.get_theme("fixture").unwrap();
    replacement.colors = crowbar_theme::builtin::tokyo_night().colors;
    let file = store.user_themes_dir().join("fixture/theme.json");
    fs::write(file, serde_json::to_vec(&replacement).unwrap()).unwrap();

    assert_eq!(cycle_background(paths).unwrap_err().kind(), ErrorKind::Conflict);
    assert_eq!(
        set_background(paths, "first.png").unwrap_err().kind(),
        ErrorKind::Conflict
    );
    assert_eq!(revision(&fx), saved);
    let selected = apply_theme_result(paths, "fixture", None).unwrap();
    assert_eq!(selected.appearance.selected_background.as_deref(), Some("first.png"));
    assert!(selected.appearance.studio);
    assert!(selected.revision.choice().matches_theme(&replacement));
}

#[test]
fn undo_distinguishes_saved_palettes_with_the_same_personal_id_under_studio_mode() {
    use crowbar_theme::store::WallpaperEdit;

    for decision in [Overlap::Keep, Overlap::Replace] {
        let fx = Fixture::new("agent-palette");
        save_own_themes(&fx);
        let paths = &fx.paths;
        let store = paths.theme_store();
        let original = store.get_theme("plain").unwrap();
        apply_theme(paths, "plain", None).unwrap();
        let mut agent = store.lock_appearance().unwrap().with_agent_source(true);
        let mut prefs = agent.current().preferences();
        prefs.studio = true;
        agent.commit_builtin(&prefs, WallpaperEdit::Keep).unwrap();
        drop(agent);
        let mut later = original.clone();
        later.colors.accent = 0x7aa2f7;
        let file = store.user_themes_dir().join("plain/theme.json");
        fs::write(file, serde_json::to_vec(&later).unwrap()).unwrap();
        apply_theme(paths, "plain", None).unwrap();
        let request = ThemeUndoArgs {
            revision: Some(2),
            expected_revision: Some(3),
            agent: true,
            review: true,
            ..Default::default()
        };
        let review = undo(paths, &request).unwrap();
        assert_eq!(review.status, HistoryStatus::NeedsDecision);
        assert!(review.conflicts.contains(&AppearanceField::Theme));
        let theme = review
            .values
            .iter()
            .find(|v| v.field == AppearanceField::Theme)
            .unwrap();
        assert!(theme.current.contains("Accent #7aa2f7"), "{theme:?}");
        assert!(theme.proposed.contains("Accent #c2dfe7"), "{theme:?}");
        assert!(
            review
                .undo_overlaps()
                .any(|line| line.contains("#7aa2f7") && line.contains("#c2dfe7"))
        );
        assert!(revision(&fx).choice().matches_theme(&later));
        let applied = undo(
            paths,
            &ThemeUndoArgs {
                review: false,
                overlap: Some(decision),
                ..request
            },
        )
        .unwrap();
        assert_eq!(applied.appearance.revision, 4);
        assert!(!applied.appearance.studio);
        let expected = if decision == Overlap::Replace {
            &original
        } else {
            &later
        };
        assert!(revision(&fx).choice().matches_theme(expected));
    }
}

#[test]
fn named_actions_reject_strangers_and_invalid_arguments_before_a_write() {
    let fx = Fixture::new("named-refusals");
    save_own_themes(&fx);
    apply_theme(&fx.paths, "fixture", None).unwrap();
    let before = revision(&fx);
    let bytes = wallpaper_bytes(&fx.paths);
    for (thing, act, args) in [
        ("theme", "apply", json!({"id":"missing"})),
        ("theme", "apply", json!({"id":"../fixture"})),
        ("theme", "apply", json!({"id":"fixture","background":null})),
        ("theme", "apply", json!({"id":"nord","background":"first.png"})),
        ("theme", "apply", json!({"id":"fixture","other":true})),
        ("theme", "list", json!({"offset":-1})),
        ("wallpaper", "set", json!({"background":"nightwatch.png"})),
        ("wallpaper", "set", json!({"background":"../second.png"})),
        ("wallpaper", "set", json!({"background":"second.png","id":"fixture"})),
        ("wallpaper", "next", json!({"background":"first.png"})),
    ] {
        let error = run_json(thing, act, args.clone(), &fx.paths).unwrap_err();
        assert_eq!(error.kind, ErrorKind::InvalidInput, "{thing} {act} {args}");
        assert!(!error.message.contains("Unknown action"));
        assert_eq!(revision(&fx), before);
        assert_eq!(wallpaper_bytes(&fx.paths), bytes);
    }
}

#[test]
fn named_writes_still_report_the_committed_identity_when_an_app_cannot_sync() {
    let fx = Fixture::new("named-warning");
    save_own_themes(&fx);
    fs::create_dir_all(fx.paths.xdg_config_dir().join("gtk-4.0/colors.css")).unwrap();
    for (thing, act, args, revision, background) in [
        ("theme", "apply", json!({"id":"fixture"}), 1, "first.png"),
        ("wallpaper", "next", json!({}), 2, "second.png"),
        ("wallpaper", "set", json!({"background":"first.png"}), 3, "first.png"),
    ] {
        let (_, answer) = run_json(thing, act, args, &fx.paths).unwrap();
        assert_eq!(answer["revision"], revision);
        assert_eq!(answer["theme_id"], "fixture");
        assert_eq!(answer["selected_background"], background);
        assert_eq!(answer["applications"]["revision"], revision);
        assert_eq!(answer["applications"]["gtk4"], "write-failed");
        assert!(answer["warnings"][0].as_str().unwrap().contains("GTK 4"));
        assert_eq!(
            serde_json::from_value::<Appearance>(answer).unwrap(),
            get(&fx.paths).unwrap()
        );
    }
}

#[test]
fn named_actions_page_through_large_catalogs_within_the_reply_limit() {
    let fx = Fixture::new("named-page");
    let store = fx.paths.theme_store();
    let mut theme = crowbar_theme::builtin::nord();
    theme.backgrounds = vec!["\u{1}".repeat(255); 16];
    for n in 0..16 {
        theme.id = format!("huge-{n}");
        let dir = store.user_themes_dir().join(&theme.id);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("theme.json"), serde_json::to_vec(&theme).unwrap()).unwrap();
    }
    let mut ids = Vec::new();
    loop {
        let (_, page) = run_json("theme", "list", json!({"offset":ids.len()}), &fx.paths).unwrap();
        assert!(serde_json::to_vec_pretty(&page).unwrap().len() < 256 * 1024);
        let themes = page["themes"].as_array().unwrap();
        assert!(!themes.is_empty());
        ids.extend(themes.iter().map(|theme| theme["id"].as_str().unwrap().to_owned()));
        if page["next_offset"].is_null() {
            break;
        }
        assert_eq!(page["next_offset"], ids.len());
    }
    assert_eq!(
        ids,
        store
            .list_themes()
            .into_iter()
            .map(|theme| theme.id)
            .collect::<Vec<_>>()
    );
    assert!(!store.appearance_directory().exists());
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

fn wallpaper_bytes(paths: &AppearancePaths) -> Option<Vec<u8>> {
    let store = paths.theme_store();
    store.display_appearance().unwrap().wallpaper_bytes(&store).unwrap()
}

fn wallpaper_pixels(fx: &Fixture) -> Option<Vec<u8>> {
    let bytes = wallpaper_bytes(&fx.paths)?;
    Some(crowbar_theme::wallpaper::decode(&bytes).unwrap().1.to_vec())
}

#[test]
fn an_explicit_builtin_choice_under_studio_replaces_a_retained_same_id_override() {
    let fx = Fixture::new("retained-override");
    let store = fx.paths.theme_store();
    let builtin = Theme::Dark.builtin();
    let mut personal = builtin.clone();
    personal.name = "Harbor".into();
    personal.colors = crowbar_theme::builtin::nord().colors;
    let folder = store.user_themes_dir().join(&personal.id);
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join("theme.json"), serde_json::to_vec(&personal).unwrap()).unwrap();
    let active = store.apply_theme(&personal.id, None, Some(true)).unwrap();
    let saved = revision(&fx);
    let prefs = saved.preferences().clone();
    assert!(saved.choice().personal_theme());
    assert!(!saved.uses_builtin_theme());
    assert_eq!(saved.choice().colors(), &personal.colors);
    let result = save_checked(
        &fx.paths,
        &prefs,
        &saved,
        AppearanceEdits {
            theme: true,
            ..Default::default()
        },
        &NoAnimations,
    )
    .unwrap();
    assert_eq!(result.active_theme.colors, crowbar_theme::ThemeColors::studio_neutral());
    assert_eq!(result.active_theme.generation, active.generation + 1);
    assert!(result.revision.uses_builtin_theme());
    assert_eq!(result.revision.choice().colors(), &builtin.colors);
    set(
        &fx.paths,
        &AppearanceSetArgs {
            studio: Some(false),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(store.load_active().colors, builtin.colors);
    assert_eq!(store.load_active().theme_name, builtin.name);
    assert_eq!(store.get_theme(&builtin.id).unwrap().colors, personal.colors);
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
    assert!(wallpaper_bytes(&fx.paths).is_none());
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
    assert_eq!(result.active_theme.theme_id, draft.theme.theme_id());
    assert_eq!(
        result.active_theme.background.as_deref(),
        Some(draft.wallpaper.background_filename())
    );
    assert!(wallpaper_bytes(&fx.paths).is_none());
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
    let data = wallpaper_bytes(&paths).unwrap();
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

    assert!(
        fx.paths
            .config_dir()
            .join(crowbar_theme::store::APPEARANCE_LOCK)
            .is_file()
    );
}

#[test]
fn a_damaged_or_linked_wallpaper_invalidates_the_revision() {
    let fx = Fixture::new("identity-invalid");
    set_personal_wallpaper(&fx.paths, &revision(&fx), 1, 1, &[1; 4]).unwrap();
    let path = single_picture(&fx);
    let target = fx.root.join("picture");
    fs::rename(&path, &target).unwrap();
    let check = || {
        assert_eq!(get(&fx.paths).unwrap_err().kind, ErrorKind::CorruptState);
        assert_eq!(load_for_edit(&fx.paths).unwrap_err().kind, ErrorKind::CorruptState);
        assert_eq!(load_identity(&fx.paths).unwrap_err().kind, ErrorKind::CorruptState);
    };
    check();
    fs::write(&path, b"partial").unwrap();
    check();
    fs::remove_file(&path).unwrap();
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
    restore_wallpaper(&fx.paths, &revision(&fx)).unwrap();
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
    let original = wallpaper_bytes(&fx.paths).unwrap();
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
    assert_eq!(wallpaper_bytes(&fx.paths).unwrap(), original);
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
fn deleting_an_inactive_theme_cannot_overwrite_a_newer_committed_choice() {
    let fx = Fixture::new("stale-delete");
    save_own_themes(&fx);
    let store = fx.paths.theme_store();
    store.apply_theme("fixture", None, None).unwrap();
    let saved = AppearancePreferences {
        theme: Theme::Light,
        ..Default::default()
    };
    set(
        &fx.paths,
        &AppearanceSetArgs {
            theme: Some(saved.theme),
            ..Default::default()
        },
    )
    .unwrap();
    let before = revision(&fx);
    assert_eq!(store.load_active().theme_id, "nullkeel-light");
    delete_custom_theme(&fx.paths, "fixture").unwrap();
    assert_eq!(revision(&fx), before);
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
    set_personal_wallpaper(&fx.paths, &revision(&fx), 1, 1, &[5; 4]).unwrap();
    let before = revision(&fx);
    damage_pixels(&fx);
    let error = create(std::slice::from_ref(&first)).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::CorruptState);
    assert!(!folder.exists());
    assert_eq!(revision(&fx), before);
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
    let before = revision(&fx);
    damage_pixels(&fx);
    let original = store.get_theme("fixture").unwrap();
    let error = delete_custom_theme(&fx.paths, "fixture").unwrap_err();
    assert_eq!(error.kind(), ErrorKind::CorruptState);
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
    assert!(!fx.paths.theme_store().active_path().exists());
    assert_eq!(create("New", true).unwrap_err().kind(), ErrorKind::Conflict);
    assert!(!fx.paths.theme_store().active_path().exists());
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
    let active = staged.commit(paths).unwrap().active_theme;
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
fn cycling_wallpaper_merges_a_concurrent_accent_but_keeping_a_preview_rechecks_it() {
    for lock_accent in [None, Some(true)] {
        let fx = Fixture::new("wallpaper-accent");
        save_own_themes(&fx);
        let paths = &fx.paths;
        apply_theme(paths, "fixture", Some("first.png")).unwrap();
        let cycle = themes::PreparedTheme::stage(paths, None, None).unwrap();
        let trial = ThemeTrial::stage_background(paths, "fixture", "second.png").unwrap();
        let latest = set(
            paths,
            &AppearanceSetArgs {
                accent: lock_accent
                    .is_none()
                    .then(|| AccentEdit::Set("#ff8c42".parse().unwrap())),
                lock_accent,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(
            trial.apply(paths, false, || true).unwrap_err(),
            AppearanceError::Conflict {
                fields: vec![AppearanceField::Accent],
                latest: Box::new(revision(&fx)),
            }
        );
        assert_eq!(get(paths).unwrap(), latest);

        let saved = cycle.commit(paths).unwrap();
        assert_eq!(saved.appearance.revision, latest.revision + 1);
        assert_eq!(saved.appearance.accent, latest.accent);
        assert_eq!(saved.appearance.theme_accent, latest.theme_accent);
        assert_eq!(saved.active_theme.colors.accent, latest.accent.value.rgb());
        assert_eq!(saved.active_theme.background.as_deref(), Some("second.png"));
        assert_eq!(get(paths).unwrap(), saved.appearance);
    }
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
        assert!(!paths.theme_store().appearance_directory().exists());
    }
}

#[test]
fn damaged_pixels_prevent_a_staged_theme_from_replacing_or_clearing_the_picture() {
    let fx = Fixture::new("failed-wallpaper");
    save_own_themes(&fx);
    set_personal_wallpaper(&fx.paths, &revision(&fx), 1, 1, &[4; 4]).unwrap();
    let before = revision(&fx);
    let head = fx.paths.theme_store().active_path();
    let saved = fs::read(&head).unwrap();
    damage_pixels(&fx);
    for id in ["fixture", "plain"] {
        let error = apply_theme(&fx.paths, id, None).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::CorruptState);
        assert_eq!(revision(&fx), before);
        assert_eq!(fs::read(&head).unwrap(), saved);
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
    let store = fx.paths.theme_store();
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
        ("missing", Some("../first.png"), "Theme not found."),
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
        assert!(!store.appearance_directory().exists());
        assert!(!store.config_dir().join(crowbar_theme::store::APPEARANCE_LOCK).exists());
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
fn the_action_reports_catalog_selection_and_displayed_pixels_from_one_committed_revision() {
    for case in crowbar_theme::saved_appearance_fixtures::cases() {
        let fx = Fixture::new("identity");
        case.install(&fx.paths.theme_store()).unwrap();
        assert_eq!(load_identity(&fx.paths).unwrap(), case.expected, "{}", case.name);
        let (origin, pixels) = match &case.expected.wallpaper {
            WallpaperSource::BuiltIn { .. } => ("built-in", None),
            WallpaperSource::Pixels(info) => (
                match info.origin {
                    WallpaperOrigin::Personal => "personal",
                    WallpaperOrigin::Bundled => "bundled",
                    WallpaperOrigin::Ambiguous => "ambiguous",
                },
                Some(&info.revision),
            ),
        };
        assert_eq!(
            serde_json::to_value(get(&fx.paths).unwrap()).unwrap(),
            serde_json::json!({
                "theme_id": case.expected.theme_id, "revision": 1,
                "apps": default_apps(&case.expected.theme_id),
                "personal_theme": case.expected.theme_id == "harbor",
                "accent": { "source": "author", "choice_source": "author", "choice": crowbar_theme::hex(case.active.colors.accent), "value": crowbar_theme::hex(case.active.colors.accent) },
                "theme_accent": null,
                "visuals": case.active.visuals,
                "cursor": {
                    "family": {"source":"default","choice_source":"default","choice":"outline","value":"outline"},
                    "size": {"source":"default","choice_source":"default","choice":24,"value":24},
                    "adjustment": {"family":null,"size":null}
                },
                "icons": {
                    "treatment": {"source":"default","choice_source":"default","choice":"outline","value":"outline"},
                    "folder": {"source":"default","choice_source":"default","choice":"accent","value":"accent"},
                    "adjustment": {"treatment":null,"folder":null}
                },
                "typography": {
                    "interface": { "family": "manrope", "weight": "regular", "source": "default", "adjustment": null },
                    "monospace": { "family": "ibm-plex-mono", "weight": "regular", "source": "default", "adjustment": null },
                },
                "background": case.expected.background, "background_revision": case.expected.background_revision,
                "selected_background": case.selected, "wallpaper_origin": origin, "wallpaper_revision": pixels,
                "wallpaper_pinned": matches!(origin,"personal"|"ambiguous"),
                "theme": "dark", "wallpaper": "signal-feather", "studio": false,
                "reduced_motion": true, "high_contrast": false, "text_size": 13, "contrast_adjusted": false, "custom_wallpaper": case.pixels.is_some(), "automation_paused": false
            }),
            "{}",
            case.name
        );
        assert_eq!(wallpaper_bytes(&fx.paths), case.pixels, "{}", case.name);
    }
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
            let bytes = wallpaper_bytes(&paths).unwrap();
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
        assert!(!revision(&fx).choice().personal_theme());
        assert_eq!(load_identity(&fx.paths).unwrap().selected_background(), Some(name));
        assert!(!personal.exists());
        assert!(installed.is_dir());
        assert!(delete_custom_theme(&fx.paths, id).is_err());
        assert!(store.load_active() == after);
    }
}

#[test]
fn cycling_never_selects_a_different_design_with_the_same_id() {
    for (identical, studio) in [(false, false), (true, true)] {
        let fx = Fixture::new("cycle-override");
        let store = fx.paths.theme_store();
        let mut personal = Theme::Dark.builtin();
        if !identical {
            personal.colors = crowbar_theme::builtin::nord().colors;
        }
        let folder = store.user_themes_dir().join(&personal.id);
        fs::create_dir_all(folder.join("backgrounds")).unwrap();
        for name in &personal.backgrounds {
            fs::write(folder.join("backgrounds").join(name), ONE_BLUE_PIXEL_PNG).unwrap();
        }
        fs::write(folder.join("theme.json"), serde_json::to_vec(&personal).unwrap()).unwrap();
        set(
            &fx.paths,
            &AppearanceSetArgs {
                theme: Some(Theme::Dark),
                studio: Some(studio),
                ..Default::default()
            },
        )
        .unwrap();
        let check = || {
            let before = revision(&fx);
            let bytes = before.choice().wallpaper_bytes(&store).unwrap();
            assert_eq!(cycle_background(&fx.paths).unwrap_err().kind(), ErrorKind::Conflict);
            assert_eq!(
                set_background(&fx.paths, "nightwatch.png").unwrap_err().kind(),
                ErrorKind::Conflict
            );
            assert_eq!(revision(&fx), before);
            assert_eq!(revision(&fx).choice().wallpaper_bytes(&store).unwrap(), bytes);
        };
        check();
        apply_theme(&fx.paths, &personal.id, None).unwrap();
        assert!(revision(&fx).choice().personal_theme());
        cycle_background(&fx.paths).unwrap();
        fs::remove_dir_all(folder).unwrap();
        check();
    }
}

#[test]
fn deleting_a_shadowed_override_preserves_the_explicit_builtin_and_personal_pixels() {
    for (identical, studio) in [(false, false), (true, true)] {
        let fx = Fixture::new("shadowed-override");
        let store = fx.paths.theme_store();
        let mut personal = Theme::Dark.builtin();
        if !identical {
            personal.colors = crowbar_theme::builtin::nord().colors;
        }
        let folder = store.user_themes_dir().join(&personal.id);
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("theme.json"), serde_json::to_vec(&personal).unwrap()).unwrap();
        store.apply_theme(&personal.id, None, Some(studio)).unwrap();
        let stale = revision(&fx);
        assert!(!stale.uses_builtin_theme());
        set(
            &fx.paths,
            &AppearanceSetArgs {
                theme: Some(Theme::Dark),
                ..Default::default()
            },
        )
        .unwrap();
        let selected = revision(&fx);
        assert!(selected.uses_builtin_theme());
        let edit = AppearanceEdits {
            theme: true,
            ..Default::default()
        };
        let error = save_checked(&fx.paths, stale.preferences(), &stale, edit, &NoAnimations).unwrap_err();
        assert_eq!(
            error,
            AppearanceError::Conflict {
                fields: vec![AppearanceField::Theme],
                latest: Box::new(selected.clone()),
            }
        );
        let pixel = [41, 10, 123, 255];
        set_personal_wallpaper(&fx.paths, &selected, 1, 1, &pixel).unwrap();
        let before = revision(&fx);
        let bytes = before.choice().wallpaper_bytes(&store).unwrap();
        delete_custom_theme(&fx.paths, &personal.id).unwrap();
        assert!(!folder.exists());
        assert_eq!(revision(&fx), before);
        assert_eq!(revision(&fx).choice().wallpaper_bytes(&store).unwrap(), bytes);
        assert_eq!(wallpaper_pixels(&fx).as_deref(), Some(pixel.as_slice()));
    }
}

#[test]
fn deleting_an_inactive_override_cannot_overwrite_a_newer_committed_choice() {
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
    set(
        &fx.paths,
        &AppearanceSetArgs {
            theme: Some(saved.theme),
            ..Default::default()
        },
    )
    .unwrap();
    let before = revision(&fx);
    let active = store.load_active();
    assert_eq!(active.theme_id, "warm-paper");
    delete_custom_theme(&fx.paths, &personal.id).unwrap();
    assert_eq!(revision(&fx), before);
    assert!(store.load_active() == active);
    assert_eq!(load_preferences(&fx.paths).unwrap(), Some(saved));
    assert!(!folder.exists());
}

#[test]
fn every_writer_advances_the_same_choice() {
    let fx = Fixture::new("one-authority");
    save_own_themes(&fx);
    let paths = &fx.paths;
    let store = paths.theme_store();
    let active = apply_theme(paths, "fixture", Some("second.png")).unwrap();
    let choice = store.saved_appearance().unwrap().unwrap();
    assert_eq!(choice.revision(), 1);
    assert_eq!(choice.active(&store), active);
    let identity = load_identity(paths).unwrap();
    let expected = revision(&fx);
    assert_eq!(get(paths).unwrap(), Appearance::from_saved(&choice, &store));
    assert_eq!(expected.choice(), &choice);
    let update = AppearanceSetArgs {
        studio: Some(true),
        reduced_motion: Some(false),
        ..Default::default()
    };
    assert!(set(paths, &update).unwrap().studio);
    assert_eq!(load_identity(paths).unwrap(), identity);
    assert_eq!(store.saved_appearance().unwrap().unwrap().revision(), 2);
    set_personal_wallpaper(paths, &expected, 1, 1, &[11, 12, 13, 14]).unwrap();
    let saved = store.saved_appearance().unwrap().unwrap();
    assert_eq!(saved.revision(), 3);
    assert_eq!(saved.wallpaper_info().unwrap().origin, WallpaperOrigin::Personal);
    assert_eq!(saved.active(&store).theme_id, "fixture");
    assert!(saved.preferences().studio);
    assert!(!saved.preferences().reduced_motion);
    restore_wallpaper(paths, &revision(&fx)).unwrap();
    assert_eq!(store.saved_appearance().unwrap().unwrap().revision(), 4);
    assert!(!get(paths).unwrap().custom_wallpaper);
    cycle_background(paths).unwrap();
    assert_eq!(store.saved_appearance().unwrap().unwrap().revision(), 5);
    assert_eq!(load_identity(paths).unwrap().selected_background(), Some("first.png"));
}

#[test]
fn linked_active_references_are_refused_without_modifying_the_target() {
    let fx = Fixture::new("linked-reference");
    let store = fx.paths.theme_store();
    apply_theme(&fx.paths, "nord", None).unwrap();
    let file = fx.root.join("other");
    let head = store.active_path();
    fs::rename(&head, &file).unwrap();
    let bytes = fs::read(&file).unwrap();
    for symlink in [true, false] {
        if symlink {
            std::os::unix::fs::symlink(&file, &head).unwrap();
        } else {
            fs::hard_link(&file, &head).unwrap();
        }
        assert_eq!(get(&fx.paths).unwrap_err().kind, ErrorKind::CorruptState);
        assert_eq!(load_identity(&fx.paths).unwrap_err().kind, ErrorKind::CorruptState);
        assert_eq!(
            apply_theme(&fx.paths, "tokyo-night", None).unwrap_err().kind(),
            ErrorKind::CorruptState
        );
        assert_eq!(store.load_active().theme_id, Theme::Dark.theme_id());
        assert_eq!(fs::read(&file).unwrap(), bytes);
        fs::remove_file(&head).unwrap();
    }
}

fn single_picture(fx: &Fixture) -> PathBuf {
    let mut pictures = fs::read_dir(fx.paths.theme_store().appearance_directory())
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "rgba"));
    let picture = pictures.next().unwrap();
    assert!(pictures.next().is_none());
    picture
}

fn damage_pixels(fx: &Fixture) {
    let image = single_picture(fx);
    let mut bytes = fs::read(&image).unwrap();
    *bytes.last_mut().unwrap() ^= 1;
    fs::write(image, bytes).unwrap();
}

#[test]
fn motion_is_restored_and_corruption_reported_if_the_saved_payload_changed() {
    let fx = Fixture::new("damaged-payload");
    let store = fx.paths.theme_store();
    set_personal_wallpaper(&fx.paths, &revision(&fx), 1, 1, &[9; 4]).unwrap();
    damage_pixels(&fx);
    let image = single_picture(&fx);
    let bytes = fs::read(&image).unwrap();
    let before = store.saved_appearance().unwrap();
    let motion = FakeMotion {
        reduced: Cell::new(true),
        fail: false,
    };
    let update = AppearanceSetArgs {
        reduced_motion: Some(false),
        ..Default::default()
    };
    let error = set_with_motion(&fx.paths, &update, &motion).unwrap_err();
    assert_eq!(error.kind, ErrorKind::CorruptState);
    assert!(motion.reduced.get());
    assert_eq!(store.saved_appearance().unwrap(), before);
    assert_eq!(fs::read(image).unwrap(), bytes);
}

#[test]
fn drafts_read_a_committed_choice_while_another_writer_holds_the_lock() {
    let fx = Fixture::new("draft-during-save");
    apply_theme(&fx.paths, "nord", None).unwrap();
    let store = fx.paths.theme_store();
    let writer = store.lock_appearance().unwrap();
    let (draft, active) = load_for_edit(&fx.paths).unwrap();
    assert_eq!(draft.choice(), writer.current());
    assert_eq!(active.theme_id, "nord");
}

#[test]
fn a_retry_waiting_for_the_writer_projects_the_new_commit_and_preserves_personal_edits() {
    use crowbar_theme::store::WallpaperEdit;
    use std::os::unix::fs::MetadataExt;
    let fx = Fixture::new("queued-projection");
    let store = fx.paths.theme_store();
    let first = store.apply_theme("nullkeel-dark", None, None).unwrap();
    let path = fx.paths.xdg_config_dir().join("foot/theme.ini");
    let dark = fs::read_to_string(&path).unwrap();
    assert_eq!(dark, crowbar_theme::render_foot_ini(&first));
    let mut writer = store.lock_appearance().unwrap();
    let (sender, receiver) = std::sync::mpsc::sync_channel(0);
    let paths = fx.paths.clone();
    let worker = std::thread::spawn(move || {
        assert_eq!(paths.theme_store().display_appearance().unwrap().revision(), 1);
        sender.send(()).unwrap();
        sync_apps(&paths).unwrap()
    });
    receiver.recv().unwrap();
    let prefs = AppearancePreferences {
        theme: Theme::Light,
        ..Default::default()
    };
    writer.commit_builtin(&prefs, WallpaperEdit::Keep).unwrap();
    let latest = writer.current().clone();
    let changed = store.active_fingerprint();
    assert_eq!(fs::read_to_string(&path).unwrap(), dark);
    let settings = fx.paths.xdg_config_dir().join("gtk-3.0/settings.ini");
    fs::write(&settings, "[Settings]\ngtk-font-name=Inter 15\n").unwrap();
    drop(writer);
    let report = worker.join().unwrap();
    assert_eq!(report.revision, latest.revision());
    assert_eq!(report.foot, AppStatus::RestartRequired);
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        crowbar_theme::render_foot_ini(&latest.active(&store))
    );
    assert_eq!(
        fs::read_to_string(&settings).unwrap(),
        "[Settings]\ngtk-font-name=Inter 15\ngtk-application-prefer-dark-theme=false\n"
    );
    let inode = fs::metadata(&path).unwrap().ino();
    let again = sync_apps(&fx.paths).unwrap();
    assert_eq!(again.foot, AppStatus::Unchanged);
    assert_eq!(fs::metadata(&path).unwrap().ino(), inode);
    assert_eq!(store.active_fingerprint(), changed);
    assert_eq!(store.display_appearance().unwrap(), latest);
}

#[test]
fn a_refusal_before_publication_cannot_start_projection() {
    let fx = Fixture::new("projection-refusal");
    let store = fx.paths.theme_store();
    store.apply_theme("nullkeel-dark", None, None).unwrap();
    let before = store.display_appearance().unwrap();
    let outputs = || {
        [
            "foot/theme.ini",
            "crowbaros/ghostty.conf",
            "gtk-3.0/colors.css",
            "gtk-4.0/colors.css",
        ]
        .map(|path| fs::read(fx.paths.xdg_config_dir().join(path)).unwrap())
    };
    let original = outputs();
    let args = AppearanceSetArgs {
        theme: Some(Theme::Light),
        ..Default::default()
    };
    let motion = FakeMotion {
        reduced: Cell::new(true),
        fail: true,
    };
    assert!(set_with_motion(&fx.paths, &args, &motion).is_err());
    assert_eq!(store.display_appearance().unwrap(), before);
    assert_eq!(outputs(), original);
    fs::write(store.active_path(), b"broken").unwrap();
    assert_eq!(sync_apps(&fx.paths).unwrap_err().kind, ErrorKind::CorruptState);
    assert_eq!(outputs(), original);
}

#[test]
fn undo_and_restore_only_reload_ghostty_when_its_effective_palette_changes_or_needs_repair() {
    let fx = Fixture::new("history-neutral");
    let config = fx.paths.xdg_config_dir().join("ghostty");
    fs::create_dir_all(&config).unwrap();
    fs::write(config.join("config"), "config-file = ../crowbaros/ghostty.conf").unwrap();
    let paths = fx
        .paths
        .clone()
        .with_session_bus(format!("unix:path={}", fx.root.join("unavailable").display()));
    for theme in [Theme::Light, Theme::WarmPaper] {
        set(
            &paths,
            &AppearanceSetArgs {
                theme: Some(theme),
                studio: Some(true),
                ..Default::default()
            },
        )
        .unwrap();
    }
    let result = undo(&paths, &ThemeUndoArgs::default()).unwrap();
    assert_eq!(result.appearance.theme, Theme::Light);
    assert_eq!(result.applications.unwrap().ghostty, AppStatus::Unchanged);
    let args = AppearanceRestoreArgs {
        revision: 2,
        expected_revision: None,
    };
    let result = restore(&paths, &args).unwrap();
    assert_eq!(result.appearance.theme, Theme::WarmPaper);
    assert_eq!(result.applications.unwrap().ghostty, AppStatus::Unchanged);
    let palette = paths.config_dir().join("ghostty.conf");
    let original = fs::read(&palette).unwrap();
    fs::remove_file(&palette).unwrap();
    let result = undo(&paths, &ThemeUndoArgs::default()).unwrap();
    assert_eq!(result.applications.unwrap().ghostty, AppStatus::ReloadFailed);
    assert_eq!(fs::read(palette).unwrap(), original);
}

#[test]
fn a_reviewed_undo_preserves_later_choices_and_does_not_apply_anything_while_waiting() {
    let fx = Fixture::new("review-undo");
    let store = fx.paths.theme_store();
    let first = AppearanceSetArgs {
        theme: Some(Theme::Light),
        studio: Some(true),
        ..Default::default()
    };
    set(&fx.paths, &first).unwrap();
    set(
        &fx.paths,
        &AppearanceSetArgs {
            theme: Some(Theme::WarmPaper),
            reduced_motion: Some(false),
            ..Default::default()
        },
    )
    .unwrap();
    let snapshot = || {
        (
            store.active_fingerprint(),
            store.display_appearance().unwrap(),
            fs::read(fx.paths.xdg_config_dir().join("foot/theme.ini")).unwrap(),
        )
    };
    let prior = snapshot();
    let mut args = ThemeUndoArgs {
        revision: Some(1),
        ..Default::default()
    };
    let question = undo(&fx.paths, &args).unwrap();
    assert_eq!(question.status, HistoryStatus::NeedsDecision);
    assert_eq!(question.source_revision, 1);
    assert_eq!(question.appearance.revision, 2);
    assert_eq!(question.fields, [AppearanceField::Studio]);
    assert_eq!(question.conflicts, [AppearanceField::Theme]);
    assert_eq!(snapshot(), prior);
    args.overlap = Some(Overlap::Keep);
    assert_eq!(undo(&fx.paths, &args).unwrap_err().kind, ErrorKind::InvalidInput);
    assert_eq!(snapshot(), prior);
    args.expected_revision = Some(question.appearance.revision);
    let kept = undo(&fx.paths, &args).unwrap();
    assert_eq!(kept.status, HistoryStatus::Applied);
    assert_eq!(kept.appearance.revision, 3);
    assert_eq!(kept.conflicts, [AppearanceField::Theme]);
    let after = snapshot();
    assert_eq!(after.1.theme_id(), "warm-paper");
    assert!(!after.1.preferences().studio);
    assert!(!after.1.preferences().reduced_motion);
    assert_eq!(
        after.2,
        crowbar_theme::render_foot_ini(&after.1.active(&store)).as_bytes()
    );
    args.overlap = Some(Overlap::Replace);
    assert_eq!(undo(&fx.paths, &args).unwrap_err().kind, ErrorKind::Conflict);
    assert_eq!(snapshot(), after);
    args.expected_revision = Some(kept.appearance.revision);
    let reversed = undo(&fx.paths, &args).unwrap();
    assert_eq!(reversed.appearance.revision, 4);
    assert_eq!(reversed.fields, [AppearanceField::Theme]);
    assert_eq!(store.load_active().theme_id, "nullkeel-dark");
    assert!(!get(&fx.paths).unwrap().reduced_motion);
    let page = history(&fx.paths, &AppearanceHistoryArgs::default()).unwrap();
    assert_eq!(page.entries.len(), 4);
    assert_eq!(page.entries[0].source, ChangeSource::Undo);
}

#[test]
fn history_pages_bound_large_accent_edits_and_keep_every_design_reachable() {
    let fx = Fixture::new("many-accents");
    let store = fx.paths.theme_store();
    let mut writer = store.lock_appearance().unwrap();
    let mut design = Theme::Dark.builtin();
    for turn in 0..9 {
        let base = writer.current().clone();
        let mut draft = base.personalization().draft();
        let color = if turn % 2 == 0 { "#ff8c42" } else { "#46c992" };
        for index in 0..128 {
            design.id = format!("design-{index:057}");
            draft.values.set_accent(&design, Some(color.parse().unwrap()));
        }
        writer.stage_personalization(&base, &draft).unwrap();
        writer
            .commit(&base.preferences(), None, crowbar_theme::store::WallpaperEdit::Keep)
            .unwrap();
    }
    drop(writer);
    let mut query = AppearanceHistoryArgs::default();
    let mut revisions = Vec::new();
    loop {
        let page = history(&fx.paths, &query).unwrap();
        assert!(serde_json::to_vec_pretty(&page).unwrap().len() < 256 * 1024);
        assert!(!page.entries.is_empty());
        for entry in page.entries {
            assert_eq!(entry.accent_changes.len(), 128);
            revisions.push(entry.revision);
        }
        let Some(cursor) = page.next_before else { break };
        assert_eq!(revisions.last(), Some(&cursor));
        assert!(revisions.len() < 9);
        query.before = Some(cursor);
    }
    assert_eq!(revisions, (1..=9).rev().collect::<Vec<_>>());
}

#[test]
fn local_history_pages_cover_pins_beyond_the_recent_window_without_repeating_entries() {
    let fx = Fixture::new("history-pages");
    let paths = &fx.paths;
    let store = paths.theme_store();
    assert_eq!(
        history(paths, &AppearanceHistoryArgs::default()).unwrap().entries.len(),
        0
    );
    assert!(!store.config_dir().exists());
    for index in 1..=34 {
        set(
            paths,
            &AppearanceSetArgs {
                reduced_motion: Some(index % 2 == 0),
                ..Default::default()
            },
        )
        .unwrap();
        if index <= 3 {
            pin(
                paths,
                &AppearancePinArgs {
                    revision: index,
                    expected_revision: Some(index),
                    remove: false,
                },
            )
            .unwrap();
        }
    }
    let first = history(paths, &AppearanceHistoryArgs::default()).unwrap();
    assert_eq!(first.entries.len(), 30);
    assert_eq!(first.next_before, Some(5));
    let second = history(
        paths,
        &AppearanceHistoryArgs {
            before: first.next_before,
            ..Default::default()
        },
    )
    .unwrap();
    assert!(second.entries.iter().all(|e| e.pinned));
    assert_eq!(second.entries.iter().map(|e| e.revision).collect::<Vec<_>>(), [3, 2, 1]);
    assert_eq!(second.next_before, None);
    assert!(serde_json::to_vec_pretty(&first).unwrap().len() < 256 * 1024);
    pin(
        paths,
        &AppearancePinArgs {
            revision: 2,
            expected_revision: None,
            remove: true,
        },
    )
    .unwrap();
    let args = AppearanceRestoreArgs {
        revision: 2,
        expected_revision: Some(34),
    };
    assert_eq!(restore(paths, &args).unwrap_err().kind, ErrorKind::InvalidInput);
    let args = AppearanceRestoreArgs { revision: 1, ..args };
    let restored = restore(paths, &args).unwrap();
    assert_eq!(restored.appearance.revision, 35);
    assert_eq!(restored.fields, [AppearanceField::ReducedMotion]);
    assert!(!get(paths).unwrap().reduced_motion);
    assert_eq!(restore(paths, &args).unwrap_err().kind, ErrorKind::Conflict);
    let same = restore(
        paths,
        &AppearanceRestoreArgs {
            expected_revision: None,
            ..args
        },
    )
    .unwrap();
    assert_eq!(same.status, HistoryStatus::Unchanged);
    assert_eq!(same.appearance.revision, 35);
    assert_eq!(store.appearance_history().unwrap()[0].source, ChangeSource::Restore);
}

#[test]
fn history_subscribers_receive_restore_and_undo_once_and_skip_pins_and_overlap_review() {
    let fx = Fixture::new("history-events");
    let paths = &fx.paths;
    for theme in [Theme::Light, Theme::WarmPaper] {
        set(
            paths,
            &AppearanceSetArgs {
                theme: Some(theme),
                ..Default::default()
            },
        )
        .unwrap();
    }
    let mut subscription = crowbar_theme::ThemeSubscription::new(paths.theme_store()).unwrap();
    pin(
        paths,
        &AppearancePinArgs {
            revision: 1,
            expected_revision: None,
            remove: false,
        },
    )
    .unwrap();
    assert!(subscription.drain().unwrap().is_none());
    let question = undo(
        paths,
        &ThemeUndoArgs {
            revision: Some(1),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(question.status, HistoryStatus::NeedsDecision);
    assert!(subscription.drain().unwrap().is_none());
    assert_eq!(subscription.revision(), Some(2));

    let restored = restore(
        paths,
        &AppearanceRestoreArgs {
            revision: 1,
            expected_revision: Some(2),
        },
    )
    .unwrap();
    assert_eq!(
        subscription.drain().unwrap().unwrap().theme_id,
        restored.appearance.theme_id
    );
    assert_eq!(subscription.revision(), Some(3));
    assert!(subscription.drain().unwrap().is_none());

    let undone = undo(paths, &ThemeUndoArgs::default()).unwrap();
    assert_eq!(
        subscription.drain().unwrap().unwrap().theme_id,
        undone.appearance.theme_id
    );
    assert_eq!(undone.appearance.theme_id, question.appearance.theme_id);
    assert_eq!(subscription.revision(), Some(4));
    assert!(subscription.drain().unwrap().is_none());
}

#[test]
fn reset_blocks_an_old_trial_and_a_draft_even_when_the_same_design_was_saved() {
    let fx = Fixture::new("reset-stale");
    let (base, _) = load_for_edit(&fx.paths).unwrap();
    let mut draft = base.preferences().clone();
    draft.studio = true;
    let preview = ThemeTrial::stage(&fx.paths, "nord", None).unwrap();
    fx.paths.theme_store().reset_appearance(false).unwrap();
    let edit = save_checked(&fx.paths, &draft, &base, AppearanceEdits::default(), &NoAnimations);
    assert!(matches!(edit, Err(AppearanceError::Conflict { .. })));
    let applied = preview.apply(&fx.paths, false, || true);
    assert!(matches!(applied, Err(AppearanceError::Conflict { .. })));
    assert_eq!(get(&fx.paths).unwrap().revision, 1);
}

#[test]
fn recovery_allows_a_new_wallpaper_immediately_after_reset() {
    let fx = Fixture::new("recovery-wallpaper");
    let folder = fx.paths.system_themes_dir().join("nullkeel-dark/backgrounds");
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join("nightwatch.png"), ONE_BLUE_PIXEL_PNG).unwrap();
    for (act, args) in [("next", json!({})), ("set", json!({"background":"nightwatch.png"}))] {
        let safe = reset(&fx.paths).unwrap();
        assert_eq!(safe.active_theme.background_path, None);
        let (_, answer) = run_json("wallpaper", act, args, &fx.paths).unwrap();
        assert_eq!(answer["revision"], safe.appearance.revision + 1);
        assert_eq!(answer["selected_background"], "nightwatch.png");
        assert_eq!(answer["automation_paused"], true);
        assert_eq!(revision(&fx).choice().last_reset(), safe.appearance.revision);
        assert_eq!(wallpaper_pixels(&fx).unwrap(), [10, 100, 200, 255]);
    }
}

#[test]
fn recovery_restores_the_embedded_palette_and_retains_a_shadowing_design_and_its_pixels() {
    let fx = Fixture::new("recovery-shadow");
    let store = fx.paths.theme_store();
    let builtin = Theme::Dark.builtin();
    let mut copy = builtin.clone();
    copy.colors = crowbar_theme::builtin::nord().colors;
    let folder = store.user_themes_dir().join(&copy.id);
    let picture = folder.join("backgrounds/signal-feather.png");
    fs::create_dir_all(folder.join("backgrounds")).unwrap();
    let json = serde_json::to_vec(&copy).unwrap();
    fs::write(folder.join("theme.json"), &json).unwrap();
    fs::write(&picture, ONE_BLUE_PIXEL_PNG).unwrap();
    let first = apply_theme_result(&fx.paths, &copy.id, Some("signal-feather.png")).unwrap();
    assert!(first.appearance.personal_theme);
    assert!(first.appearance.custom_wallpaper);
    let before = wallpaper_bytes(&fx.paths);
    let safe = reset(&fx.paths).unwrap();
    assert_eq!(safe.appearance.revision, 2);
    assert_eq!(safe.revision.choice().last_reset(), 2);
    assert!(safe.appearance.automation_paused);
    assert_eq!(safe.active_theme.colors, builtin.colors);
    assert_eq!(safe.active_theme.background_path, None);
    assert!(!safe.appearance.personal_theme);
    assert_eq!(
        safe.appearance.selected_background.as_deref(),
        Some("signal-feather.png")
    );
    assert_eq!(cycle_background(&fx.paths).unwrap_err().kind(), ErrorKind::Conflict);
    assert_eq!(
        set_background(&fx.paths, "nightwatch.png").unwrap_err().kind(),
        ErrorKind::Conflict
    );
    assert_eq!(revision(&fx), safe.revision);
    assert_eq!(wallpaper_bytes(&fx.paths), None);
    assert_eq!(fs::read(&picture).unwrap(), ONE_BLUE_PIXEL_PNG);
    assert_eq!(fs::read(folder.join("theme.json")).unwrap(), json);
    fs::write(folder.join("theme.json"), b"damaged").unwrap();
    fs::remove_file(&picture).unwrap();
    let mut writer = store.lock_appearance().unwrap();
    let plan = writer.prepare_restore(1).unwrap();
    writer.apply_history(plan).unwrap();
    drop(writer);
    assert_eq!(wallpaper_bytes(&fx.paths), before);
    assert!(get(&fx.paths).unwrap().personal_theme);
    let safe = reset(&fx.paths).unwrap();
    assert_eq!(safe.appearance.revision, 4);
    assert_eq!(safe.active_theme.colors, builtin.colors);
    assert_eq!(fs::read(folder.join("theme.json")).unwrap(), b"damaged");
    assert_eq!(store.appearance_history().unwrap().len(), 4);
}

#[test]
fn history_scenes_show_the_installed_artwork_saved_with_the_design_and_hide_other_pixels() {
    let fx = Fixture::new("history-installed");
    let store = fx.paths.theme_store();
    let pictures = store.system_dir().join("nullkeel-light/backgrounds");
    fs::create_dir_all(&pictures).unwrap();
    let source = pictures.join("hoarfrost.png");
    fs::write(&source, ONE_ORANGE_PIXEL_PNG).unwrap();
    apply_theme_result(&fx.paths, "nullkeel-light", Some("hoarfrost.png")).unwrap();
    fs::write(&source, ONE_BLUE_PIXEL_PNG).unwrap();
    let first = history_scene(&fx.paths, 1).unwrap();
    let artwork = first.artwork.expect("stored installed artwork");
    assert_eq!((artwork.width, artwork.height), (1, 1));
    assert_eq!(artwork.rgba, [200, 100, 10, 255]);
    set(
        &fx.paths,
        &AppearanceSetArgs {
            studio: Some(true),
            ..Default::default()
        },
    )
    .unwrap();
    let studio = history_scene(&fx.paths, 2).unwrap();
    assert!(studio.picture_available && studio.artwork.is_none());
    set(
        &fx.paths,
        &AppearanceSetArgs {
            studio: Some(false),
            ..Default::default()
        },
    )
    .unwrap();
    set_personal_wallpaper(&fx.paths, &revision(&fx), 1, 1, &[55; 4]).unwrap();
    let personal = history_scene(&fx.paths, 4).unwrap();
    assert!(personal.picture_available && personal.artwork.is_none());
    reset(&fx.paths).unwrap();
    let builtin = history_scene(&fx.paths, 5).unwrap().artwork.unwrap();
    assert!(builtin.width <= 384 && builtin.height <= 216);
}

#[test]
fn history_scenes_withhold_pictures_with_no_matching_background_revision() {
    for origin in [WallpaperOrigin::Ambiguous, WallpaperOrigin::Bundled] {
        let fx = Fixture::new("history-orphan");
        let bytes = origin.encode(1, 1, [33; 16], &[21; 4]).unwrap();
        fx.paths
            .theme_store()
            .lock_appearance()
            .unwrap()
            .commit(
                &AppearancePreferences::default(),
                None,
                crowbar_theme::store::WallpaperEdit::Replace(&bytes),
            )
            .unwrap();
        let scene = history_scene(&fx.paths, 1).unwrap();
        assert!(scene.picture_available && scene.artwork.is_none());
    }
}

#[test]
fn history_scenes_use_retained_colors_without_returning_pixels_or_substituting_catalog_art() {
    let fx = Fixture::new("history-scenes");
    assert!(history_scene(&fx.paths, 1).is_err());
    assert!(!fx.paths.config_dir().exists());
    save_own_themes(&fx);
    let store = fx.paths.theme_store();
    apply_theme(&fx.paths, "fixture", Some("second.png")).unwrap();
    let first = history_scene(&fx.paths, 1).unwrap();
    assert_eq!(first.name, "Fixture");
    assert!(first.artwork.is_none());
    assert_eq!(first.colors, crowbar_theme::builtin::nord().colors);
    assert!(first.dark && first.in_catalog && first.picture_available);
    reset(&fx.paths).unwrap();
    fs::remove_dir_all(store.user_themes_dir().join("fixture")).unwrap();
    let before = fs::read(store.active_path()).unwrap();
    let missing_design = history_scene(&fx.paths, 1).unwrap();
    assert!(!missing_design.in_catalog);
    assert!(missing_design.artwork.is_none());
    assert!(missing_design.picture_available);
    assert_eq!(missing_design.colors, first.colors);
    let picture = fs::read_dir(store.appearance_directory())
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| path.extension().is_some_and(|ext| ext == "rgba"))
        .unwrap();
    fs::remove_file(picture).unwrap();
    let HistoryScene {
        name,
        colors,
        dark,
        in_catalog,
        picture_available,
        artwork,
    } = history_scene(&fx.paths, 1).unwrap();
    assert_eq!(name, first.name);
    assert!(artwork.is_none());
    assert_eq!(colors, first.colors);
    assert!(dark && !in_catalog && !picture_available);
    assert!(
        restore(
            &fx.paths,
            &AppearanceRestoreArgs {
                revision: 1,
                expected_revision: Some(2)
            }
        )
        .is_err()
    );
    assert_eq!(fs::read(store.active_path()).unwrap(), before);
    assert!(history_scene(&fx.paths, 2).unwrap().picture_available);
}

#[test]
fn history_requires_a_readable_builtin_picture_before_publishing_a_restore() {
    let fx = Fixture::new("history-builtin");
    let path = fx.paths.config_dir().join("wallpaper.png");
    assert!(!history::builtin_available(&path));
    fs::create_dir_all(fx.paths.config_dir()).unwrap();
    fs::write(&path, b"broken").unwrap();
    assert!(!history::builtin_available(&path));
    fs::copy(
        crowbar_theme::store::shell_asset_path(Wallpaper::Nightwatch.asset_name()),
        &path,
    )
    .unwrap();
    assert!(history::builtin_available(&path));
}

#[test]
fn queries_explain_adjustments_and_locks_while_named_trials_match_their_commit() {
    let fx = Fixture::new("accent");
    save_own_themes(&fx);
    let run = |thing, act, args| run_json(thing, act, args, &fx.paths).unwrap().1;
    let get = || run("appearance", "get", json!({}));
    assert_eq!(get()["accent"]["source"], "author");
    let first = run("appearance", "set", json!({"accent":"#ff8c42","expected_revision":0}));
    assert_eq!(first["revision"], 1);
    assert_eq!(
        first["accent"],
        json!({"value":"#ff8c42","choice":"#ff8c42","source":"adjustment","choice_source":"adjustment"})
    );
    assert_eq!(get()["accent"], first["accent"]);
    let lock = run("appearance", "set", json!({"lock_accent":true,"studio":true}));
    assert_eq!(lock["accent"]["choice_source"], "locked");
    assert_eq!(lock["accent"]["source"], "studio");
    assert_eq!(lock["accent"]["choice"], "#ff8c42");
    assert_eq!(
        lock["accent"]["value"],
        crowbar_theme::hex(crowbar_theme::ThemeColors::studio_neutral().accent)
    );
    let clear = run("appearance", "set", json!({"studio":false}));
    assert_eq!(clear["accent"]["source"], "locked");
    let trial = ThemeTrial::stage(&fx.paths, "fixture", None).unwrap();
    let shown = trial.active(false);
    assert!(crowbar_theme::contrast_ratio(0xff8c42, shown.colors.surface_elevated) < 4.5);
    assert!(crowbar_theme::contrast_ratio(shown.colors.accent, shown.colors.surface_elevated) >= 4.5);
    assert_ne!(shown.colors.accent, trial.design().colors.accent);
    assert_eq!(trial.active(true).colors, crowbar_theme::ThemeColors::studio_neutral());
    let kept = trial.apply(&fx.paths, false, || true).unwrap();
    assert_eq!(kept.active_theme.colors, shown.colors);
    assert_eq!(get()["accent"]["value"], crowbar_theme::hex(shown.colors.accent));
    assert_eq!(get()["accent"]["source"], "accessibility");
    assert_eq!(get()["accent"]["choice"], "#ff8c42");
    assert_eq!(get()["accent"]["choice_source"], "locked");
    let stale = ThemeTrial::stage(&fx.paths, "plain", None).unwrap();
    let release = run("appearance", "set", json!({"lock_accent":false}));
    assert_eq!(release["theme_id"], "fixture");
    assert_eq!(release["accent"]["source"], "author");
    assert_eq!(
        stale.apply(&fx.paths, false, || true).unwrap_err().kind(),
        ErrorKind::Conflict
    );
    let dark = run("appearance", "set", json!({"theme":"dark"}));
    assert_eq!(dark["accent"], first["accent"]);
    let inherit = run("appearance", "set", json!({"accent":"inherit"}));
    assert_eq!(inherit["accent"]["source"], "author");
    assert_eq!(inherit["accent"]["value"], "#49d7e8");
    let reviewed = get();
    for (args, kind) in [
        (json!({"accent":"#eeeeee","expected_revision":1}), ErrorKind::Conflict),
        (json!({"lock_accent":true,"expected_revision":0}), ErrorKind::Conflict),
        (json!({"expected_revision":1}), ErrorKind::InvalidInput),
        (json!({"accent":null}), ErrorKind::InvalidInput),
        (json!({"accent":"invalid"}), ErrorKind::InvalidInput),
        (json!({"lock_accent":null}), ErrorKind::InvalidInput),
    ] {
        assert_eq!(run_json("appearance", "set", args, &fx.paths).unwrap_err().kind, kind);
        assert_eq!(get(), reviewed);
    }
}

#[test]
fn a_trial_rechecks_its_own_accent_but_preserves_an_edit_to_another_design() {
    let fx = Fixture::new("accent-trial");
    save_own_themes(&fx);
    let store = fx.paths.theme_store();
    let stage = || ThemeTrial::stage(&fx.paths, "fixture", Some("first.png")).unwrap();
    let change = |id: &str| {
        let base = revision(&fx);
        let mut draft = base.choice().personalization().draft();
        draft
            .values
            .set_accent(&store.get_theme(id).unwrap(), Some("#ff8c42".parse().unwrap()));
        save_checked(
            &fx.paths,
            base.preferences(),
            &base,
            AppearanceEdits {
                personalization: Some(draft),
                ..Default::default()
            },
            &NoAnimations,
        )
        .unwrap()
    };
    let earlier = stage();
    let reviewed = change("fixture");
    assert_eq!(reviewed.appearance.theme_id, "nullkeel-dark");
    assert_eq!(
        earlier.apply(&fx.paths, false, || true).unwrap_err().kind(),
        ErrorKind::Conflict
    );
    assert_eq!(get(&fx.paths).unwrap(), reviewed.appearance);
    let next = stage();
    assert_eq!(next.active(false).colors.accent, 0xff9149);
    let other = change("plain");
    let applied = next.apply(&fx.paths, false, || true).unwrap();
    assert_eq!(applied.appearance.revision, other.appearance.revision + 1);
    assert_eq!(applied.active_theme.colors, next.active(false).colors);
    let plain = store.get_theme("plain").unwrap();
    assert_eq!(
        applied
            .revision
            .choice()
            .personalization()
            .accents(&plain)
            .adjustment
            .unwrap()
            .rgb(),
        0xff8c42
    );
}

#[test]
fn a_personal_accent_stays_with_its_saved_design_after_removal_and_a_same_id_preset_is_separate() {
    let fx = Fixture::new("accent-override");
    let store = fx.paths.theme_store();
    let builtin = Theme::Dark.builtin();
    let mut other = builtin.clone();
    other.colors = crowbar_theme::builtin::nord().colors;
    other.name = "Personal Dark".into();
    let folder = store.user_themes_dir().join(&other.id);
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join("theme.json"), serde_json::to_vec(&other).unwrap()).unwrap();
    let edit = |args| run_json("appearance", "set", args, &fx.paths).unwrap().1;
    let embedded = edit(json!({"theme": "dark", "accent":"#46c992"}));
    assert_eq!(embedded["personal_theme"], false);
    assert_eq!(embedded["theme_accent"], "#46c992");
    store.apply_theme(&other.id, None, None).unwrap();
    let local = edit(json!({"accent":"#ff8c42"}));
    assert_eq!(local["personal_theme"], true);
    assert_eq!(local["accent"]["value"], "#ff9149");
    fs::remove_dir_all(folder).unwrap();
    assert!(store.get_theme(&other.id).unwrap().builtin);
    let locked = edit(json!({"studio":true, "lock_accent":true}));
    assert_eq!(locked["accent"]["choice"], "#ff8c42");
    assert_eq!(locked["accent"]["source"], "studio");
    assert_eq!(revision(&fx).choice().colors(), &other.colors);
    let again = edit(json!({"theme":"dark","studio":false,"lock_accent":false}));
    assert_eq!(again["personal_theme"], false);
    assert_eq!(again["accent"], embedded["accent"]);
    let back = restore(
        &fx.paths,
        &AppearanceRestoreArgs {
            revision: local["revision"].as_u64().unwrap(),
            expected_revision: again["revision"].as_u64(),
        },
    )
    .unwrap();
    assert!(back.appearance.personal_theme);
    assert_eq!(back.appearance.accent.value.rgb(), 0xff9149);
    assert_eq!(revision(&fx).choice().colors(), &other.colors);
    assert_eq!(
        edit(json!({"accent":"inherit"}))["accent"]["value"],
        crowbar_theme::hex(other.colors.accent)
    );
    assert_eq!(edit(json!({"theme":"dark"}))["accent"], embedded["accent"]);
}

#[test]
fn explicit_preset_accent_requests_recheck_unchanged_fields_before_publication() {
    for remembered in [false, true] {
        for lock in [false, true] {
            let fx = Fixture::new("preset-accent-overlap");
            let paths = &fx.paths;
            if remembered {
                let pictures = paths.theme_store().system_dir().join("nullkeel-light/backgrounds");
                fs::create_dir_all(&pictures).unwrap();
                fs::write(pictures.join("hoarfrost.png"), ONE_ORANGE_PIXEL_PNG).unwrap();
                apply_theme_result(paths, "nullkeel-light", Some("hoarfrost.png")).unwrap();
            }
            set(
                paths,
                &AppearanceSetArgs {
                    theme: Some(Theme::Dark),
                    ..Default::default()
                },
            )
            .unwrap();
            let base = revision(&fx);
            let request = AppearanceSetArgs {
                theme: Some(Theme::Light),
                accent: (!lock).then_some(AccentEdit::Inherit),
                lock_accent: lock.then_some(false),
                ..Default::default()
            };
            let mut draft = base.choice().personalization().draft();
            let green = "#46c992".parse().unwrap();
            if lock {
                draft.values.locked_accent = Some(green);
            } else {
                draft.values.set_accent(&Theme::Light.builtin(), Some(green));
            }
            let latest = save_checked(
                paths,
                base.preferences(),
                &base,
                AppearanceEdits {
                    personalization: Some(draft),
                    ..Default::default()
                },
                &NoAnimations,
            )
            .unwrap();
            assert_eq!(
                request.save_preset(paths, &base, &NoAnimations).unwrap_err(),
                AppearanceError::Conflict {
                    fields: vec![AppearanceField::Accent],
                    latest: Box::new(latest.revision.clone()),
                },
                "remembered={remembered} lock={lock}"
            );
            assert_eq!(revision(&fx), latest.revision);
            let disjoint = AppearanceSetArgs {
                theme: Some(Theme::Light),
                accent: lock.then_some(AccentEdit::Inherit),
                lock_accent: (!lock).then_some(false),
                ..Default::default()
            };
            let applied = disjoint.save_preset(paths, &base, &NoAnimations).unwrap().appearance;
            assert_eq!(applied.accent.choice, green);
            assert_eq!(applied.theme_accent, (!lock).then_some(green));
            if remembered {
                assert_eq!(applied.selected_background.as_deref(), Some("hoarfrost.png"));
            }
        }
    }
}

#[test]
fn a_remembered_picture_and_an_accent_use_one_reviewed_preset_save() {
    let fx = Fixture::new("accent-preset-picture");
    let pictures = fx.paths.theme_store().system_dir().join("nullkeel-light/backgrounds");
    fs::create_dir_all(&pictures).unwrap();
    fs::write(pictures.join("hoarfrost.png"), ONE_ORANGE_PIXEL_PNG).unwrap();
    apply_theme_result(&fx.paths, "nullkeel-light", Some("hoarfrost.png")).unwrap();
    let run = |args| run_json("appearance", "set", args, &fx.paths);
    run(json!({"theme":"dark","accent":"#ff8c42"})).unwrap();
    let earlier = revision(&fx);
    let edit = |expected| run(json!({"theme":"light","accent":"#2255aa","expected_revision":expected}));
    assert_eq!(edit(1).unwrap_err().kind, ErrorKind::Conflict);
    fs::write(pictures.join("hoarfrost.png"), b"unreadable").unwrap();
    assert_eq!(edit(1).unwrap_err().kind, ErrorKind::Conflict);
    assert_eq!(edit(2).unwrap_err().kind, ErrorKind::InvalidInput);
    fs::write(pictures.join("hoarfrost.png"), ONE_ORANGE_PIXEL_PNG).unwrap();
    assert_eq!(revision(&fx), earlier);
    let saved = edit(2).unwrap().1;
    assert_eq!(saved["revision"], 3);
    assert_eq!(saved["theme_accent"], "#2255aa");
    assert_eq!(saved["selected_background"], "hoarfrost.png");
    assert_eq!(wallpaper_pixels(&fx).unwrap(), [200, 100, 10, 255]);
    let dark = run(json!({"theme":"dark"})).unwrap().1;
    assert_eq!(dark["theme_accent"], "#ff8c42");
}

#[test]
fn style_edits_combine_with_a_palette_and_preserve_other_fields_when_only_density_changes() {
    let fx = Fixture::new("visual-choices");
    let call = |act, args| run_json("appearance", act, args, &fx.paths).map(|(_, answer)| answer);
    let edit = json!({
        "theme":"light", "accent":"#ff8c42",
        "visuals":{"style":"sharp", "density":"compact", "frame_border":"bold", "dock_icons":"large"}
    });
    let first = call("set", edit).unwrap();
    assert_eq!(first["revision"], 1);
    assert_eq!(first["theme_id"], "nullkeel-light");
    assert_eq!(first["visuals"]["style"], "sharp");
    assert_eq!(first["visuals"]["density"], "compact");
    assert_eq!(first["visuals"]["bar_height"], "inherit");
    assert_eq!(first["visuals"]["frame_border"], "bold");
    let update = call("set", json!({"visuals":{"density":"spacious"}, "expected_revision":1})).unwrap();
    assert_eq!(update["revision"], 2);
    assert!(update.get("applications").is_none());
    assert_eq!(update["accent"], first["accent"]);
    let mut expected = first["visuals"].clone();
    expected["density"] = "spacious".into();
    assert_eq!(call("get", json!({})).unwrap()["visuals"], expected);
    assert_eq!(
        call("history", json!({})).unwrap()["entries"][0]["fields"],
        json!(["density"])
    );
    for invalid in [
        json!({}),
        json!(null),
        json!({"density":null}),
        json!({"style":"night"}),
        json!({"frame_border":3}),
        json!({"auto_hide":true}),
        json!({"dock_icons":"massive"}),
    ] {
        assert_eq!(
            call("set", json!({"visuals":invalid})).unwrap_err().kind,
            ErrorKind::InvalidInput
        );
    }
    assert_eq!(call("get", json!({})).unwrap()["revision"], 2);
    let reset = call("reset", json!({})).unwrap();
    assert_eq!(reset["visuals"]["style"], "crowbar");
    assert_eq!(reset["visuals"]["density"], "comfortable");
    assert_eq!(reset["visuals"]["dock_icons"], "inherit");
}

#[test]
fn a_staged_theme_keeps_the_style_and_does_not_overwrite_a_later_density_edit() {
    use crowbar_theme::style::{Density, Style};
    let fx = Fixture::new("trial-style");
    run_json("appearance", "set", json!({"visuals":{"style":"soft"}}), &fx.paths).unwrap();
    let trial = ThemeTrial::stage(&fx.paths, "nord", None).unwrap();
    assert_eq!(trial.active(false).visuals.style, Style::Soft);
    run_json("appearance", "set", json!({"visuals":{"density":"compact"}}), &fx.paths).unwrap();
    let kept = trial.apply(&fx.paths, false, || true).unwrap().appearance;
    assert_eq!(kept.visuals.style, Style::Soft);
    assert_eq!(kept.visuals.density, Density::Compact);
    assert_eq!(kept.theme_id, "nord");
}

#[test]
fn a_preset_rechecks_an_explicit_style_choice_even_when_it_matched_at_the_start() {
    use crowbar_theme::style::{Style, StyleField};
    let fx = Fixture::new("preset-style");
    let expected = revision(&fx);
    let request =
        |changes| serde_json::from_value::<AppearanceSetArgs>(json!({"theme":"light","visuals":changes})).unwrap();
    let style = request(json!({"style":"crowbar"}));
    let density = request(json!({"density":"compact"}));
    run_json("appearance", "set", json!({"visuals":{"style":"classic"}}), &fx.paths).unwrap();
    assert_eq!(
        style.save_preset(&fx.paths, &expected, &NoAnimations).unwrap_err(),
        AppearanceError::Conflict {
            fields: vec![AppearanceField::Visual(StyleField::Style)],
            latest: Box::new(revision(&fx))
        }
    );
    let saved = density.save_preset(&fx.paths, &expected, &NoAnimations).unwrap();
    assert_eq!(saved.appearance.revision, 2);
    assert_eq!(saved.appearance.visuals.style, Style::Classic);
    assert_eq!(saved.appearance.theme_id, "nullkeel-light");
}

#[test]
fn typography_actions_retain_a_locked_choice_and_expose_the_adjustment_underneath() {
    let fx = Fixture::new("fonts");
    let call = |act, args| run_json("appearance", act, args, &fx.paths).map(|(_, answer)| answer);
    let defaults = call("get", json!({})).unwrap();
    assert_eq!(defaults["typography"]["interface"]["source"], "default");
    assert_eq!(defaults["typography"]["monospace"]["family"], "ibm-plex-mono");
    let first = call(
        "set",
        json!({"typography":{
            "pairing":"modern","lock_monospace":true,"monospace_weight":"bold","interface_weight":"bold"
        }}),
    )
    .unwrap();
    assert_eq!(first["revision"], 1);
    let saved = &first["typography"];
    assert_eq!(saved["interface"]["family"], "inter");
    assert_eq!(saved["interface"]["weight"], "bold");
    assert!(saved["interface"].get("size").is_none());
    assert_eq!(saved["interface"]["source"], "adjustment");
    assert_eq!(saved["monospace"]["family"], "jetbrains-mono");
    assert_eq!(saved["monospace"]["weight"], "bold");
    assert_eq!(saved["monospace"]["source"], "locked");
    let other = call("set", json!({"theme":"light","typography":{"pairing":"geometric"}})).unwrap();
    assert_eq!(other["typography"]["interface"]["family"], "space-grotesk");
    assert_eq!(other["typography"]["monospace"]["family"], "jetbrains-mono");
    assert_eq!(other["typography"]["monospace"]["adjustment"]["family"], "space-mono");
    let unlocked = call(
        "set",
        json!({"typography":{"lock_monospace":false},"expected_revision":2}),
    )
    .unwrap();
    assert_eq!(unlocked["typography"]["monospace"]["family"], "space-mono");
    assert!(unlocked.get("applications").is_none());
    let back = call(
        "set",
        json!({"theme":"dark","typography":{"interface_weight":"semibold","monospace_weight":"regular"}}),
    )
    .unwrap();
    assert_eq!(back["typography"]["interface"]["weight"], "semibold");
    assert_eq!(back["typography"]["interface"]["family"], "inter");
    assert_eq!(back["typography"]["monospace"]["weight"], "regular");
    assert_eq!(back["typography"]["monospace"]["source"], "adjustment");
    for bad in [
        json!({}),
        json!(null),
        json!({"pairing":"custom"}),
        json!({"monospace_family":"inter"}),
        json!({"interface_family":"path/to/font"}),
        json!({"interface_size":48}),
        json!({"monospace_size":null}),
        json!({"interface_weight":"thin"}),
        json!({"lock_interface":"true"}),
        json!({"lock_monospace":null}),
    ] {
        assert_eq!(
            call("set", json!({"typography":bad})).unwrap_err().kind,
            ErrorKind::InvalidInput
        );
    }
    assert_eq!(call("get", json!({})).unwrap()["revision"], 4);
    let cleared = call("set", json!({"typography":{"reset":"interface"}})).unwrap();
    assert_eq!(cleared["typography"]["interface"], defaults["typography"]["interface"]);
    assert_eq!(cleared["typography"]["monospace"], back["typography"]["monospace"]);
    assert_eq!(call("reset", json!({})).unwrap()["typography"], defaults["typography"]);
}

#[test]
fn undoing_and_restoring_a_text_size_rewrite_the_terminal_settings_that_carry_it() {
    let fx = Fixture::new("text-size-terminal");
    let foot = || fs::read_to_string(fx.paths.xdg_config_dir().join("foot/theme.ini")).unwrap();
    let larger = "font=IBM Plex Mono:size=16\n";
    run_json("appearance", "set", json!({"text_size": 20}), &fx.paths).unwrap();
    assert!(foot().contains(larger), "{}", foot());
    let undone = undo(&fx.paths, &ThemeUndoArgs::default()).unwrap();
    assert_eq!(undone.fields, [AppearanceField::TextSize]);
    assert_eq!(undone.appearance.text_size.px(), 13);
    assert!(undone.applications.is_some());
    assert!(!foot().contains("font="), "{}", foot());
    let restored = restore(
        &fx.paths,
        &AppearanceRestoreArgs {
            revision: 1,
            expected_revision: None,
        },
    )
    .unwrap();
    assert_eq!(restored.appearance.text_size.px(), 20);
    assert!(foot().contains(larger), "{}", foot());
}

#[test]
fn reviewing_an_undo_of_a_text_size_names_the_size_now_and_the_size_it_would_restore() {
    let fx = Fixture::new("text-size-review");
    let set = |px| {
        run_json("appearance", "set", json!({"text_size": px}), &fx.paths)
            .unwrap()
            .1
    };
    assert_eq!(set(16)["revision"], 1);
    assert_eq!(set(18)["revision"], 2);
    let request = ThemeUndoArgs {
        revision: Some(1),
        expected_revision: Some(2),
        ..Default::default()
    };
    let review = undo(&fx.paths, &request).unwrap();
    assert_eq!(review.status, HistoryStatus::NeedsDecision);
    assert_eq!(review.conflicts, [AppearanceField::TextSize]);
    let size = review
        .values
        .iter()
        .find(|value| value.field == AppearanceField::TextSize)
        .unwrap();
    assert_eq!((size.current.as_str(), size.proposed.as_str()), ("18 px", "13 px"));
    assert!(
        review
            .undo_overlaps()
            .any(|line| line.contains("18 px") && line.contains("13 px"))
    );
    assert_eq!(get(&fx.paths).unwrap().text_size.px(), 18);
}

#[test]
fn typography_lock_is_idempotent_and_a_preset_rechecks_the_reviewed_choice() {
    let fx = Fixture::new("font-pin");
    let set = |args| run_json("appearance", "set", args, &fx.paths).unwrap().1;
    let pair = set(json!({"typography":{"pairing":"modern","lock_interface":true}}));
    let switched = set(json!({"theme":"light","typography":{"pairing":"traditional"}}));
    let again = set(json!({"typography":{"lock_interface":true}}));
    assert_eq!(again["typography"], switched["typography"]);
    assert_eq!(
        again["typography"]["interface"]["family"],
        pair["typography"]["interface"]["family"]
    );
    set(json!({"theme":"dark"}));
    let expected = revision(&fx);
    let identical: AppearanceSetArgs =
        serde_json::from_value(json!({"theme":"dark","typography":{"interface_family":"inter"}})).unwrap();
    let other: AppearanceSetArgs =
        serde_json::from_value(json!({"theme":"dark","typography":{"monospace_weight":"bold"}})).unwrap();
    set(json!({"theme":"dark","typography":{"interface_family":"ibm-plex-sans"}}));
    assert_eq!(
        identical.save_preset(&fx.paths, &expected, &NoAnimations).unwrap_err(),
        AppearanceError::Conflict {
            fields: vec![AppearanceField::InterfaceFont],
            latest: Box::new(revision(&fx))
        }
    );
    let kept = other
        .save_preset(&fx.paths, &expected, &NoAnimations)
        .unwrap()
        .appearance;
    assert_eq!(
        kept.typography.interface.adjustment.unwrap().family.name(),
        "IBM Plex Sans"
    );
}

#[test]
fn typography_trials_show_the_target_design_and_cannot_keep_a_replaced_adjustment() {
    let fx = Fixture::new("trial-fonts");
    let set = |args| run_json("appearance", "set", args, &fx.paths).unwrap();
    set(json!({"theme":"light","typography":{"pairing":"traditional"}}));
    set(json!({"theme":"dark","typography":{"pairing":"modern","lock_monospace":true}}));
    let trial = ThemeTrial::stage(&fx.paths, "nullkeel-light", None).unwrap();
    let fonts = trial.active(true).typography.requested();
    assert_eq!(fonts.interface.choice.family.name(), "Source Sans 3");
    assert_eq!(fonts.monospace.choice.family.name(), "JetBrains Mono");
    set(json!({"typography":{"monospace_weight":"semibold"}}));
    let kept = trial.apply(&fx.paths, false, || true).unwrap();
    assert_eq!(kept.active_theme.typography.requested(), fonts);
    let stale = ThemeTrial::stage(&fx.paths, "nullkeel-light", None).unwrap();
    set(json!({"typography":{"interface_weight":"bold"}}));
    assert_eq!(
        stale.apply(&fx.paths, false, || true).unwrap_err(),
        AppearanceError::Conflict {
            fields: vec![AppearanceField::InterfaceFont],
            latest: Box::new(revision(&fx)),
        }
    );
}

#[test]
fn typography_history_keeps_a_full_set_of_adjustments_within_the_action_limit() {
    use crowbar_theme::typography::{FontEdits, Pairing, Weight};
    let fx = Fixture::new("many-fonts");
    let store = fx.paths.theme_store();
    let mut writer = store.lock_appearance().unwrap();
    let mut design = Theme::Dark.builtin();
    for turn in 0..3 {
        let base = writer.current().clone();
        let mut draft = base.personalization().draft();
        let mut fonts = Default::default();
        FontEdits {
            pairing: Some(if turn == 1 {
                Pairing::Modern
            } else {
                Pairing::Traditional
            }),
            lock_interface: Some(true),
            lock_monospace: Some(true),
            interface_weight: Some(Weight::Semibold),
            monospace_weight: Some(Weight::Semibold),
            ..Default::default()
        }
        .apply(&mut fonts);
        for index in 0..128 {
            if turn == 2 {
                design.id = format!("design-{index:057}");
                draft.values.set_accent(&design, None);
                draft.values.set_typography(&design, Default::default());
            }
            design.id = format!("design-{:057}", if turn == 2 { index + 128 } else { index });
            let color = if turn == 1 { "#ff8c42" } else { "#46c992" };
            draft.values.set_accent(&design, Some(color.parse().unwrap()));
            draft.values.set_typography(&design, fonts);
        }
        writer.stage_personalization(&base, &draft).unwrap();
        writer
            .commit(&base.preferences(), None, crowbar_theme::store::WallpaperEdit::Keep)
            .unwrap();
    }
    drop(writer);
    let mut cursor = None;
    let mut revisions = Vec::new();
    loop {
        let page = history(
            &fx.paths,
            &AppearanceHistoryArgs {
                before: cursor,
                ..Default::default()
            },
        )
        .unwrap();
        let bytes = serde_json::to_vec_pretty(&page).unwrap().len() + 1;
        assert!(bytes <= 256 * 1024, "history output uses {bytes} bytes");
        for entry in page.entries {
            revisions.push(entry.revision);
            assert_eq!(entry.font_changes.len(), if entry.revision == 3 { 257 } else { 129 });
        }
        cursor = page.next_before;
        if cursor.is_none() {
            break;
        }
    }
    assert_eq!(revisions, [3, 2, 1]);
}

#[test]
fn icon_choices_retain_the_underlying_adjustments_and_recover_without_asset_paths() {
    let fx = Fixture::new("icons");
    let call = |act, args| run_json("appearance", act, args, &fx.paths).map(|(_, answer)| answer);
    let initial = call("get", json!({})).unwrap();
    assert_eq!(initial["icons"]["treatment"]["value"], "outline");
    assert_eq!(initial["icons"]["folder"]["source"], "default");
    let first = call(
        "set",
        json!({"icons":{"treatment":"duotone","folder":"teal","lock":true}}),
    )
    .unwrap();
    assert_eq!(first["icons"]["folder"]["source"], "locked");
    let next = call(
        "set",
        json!({"theme":"light","studio":true,"icons":{"treatment":"solid","folder":"rose"}}),
    )
    .unwrap();
    assert_eq!(next["icons"]["treatment"]["value"], "duotone");
    assert_eq!(next["icons"]["adjustment"]["treatment"], "solid");
    assert_eq!(next["icons"]["folder"]["value"], "neutral");
    assert_eq!(next["icons"]["folder"]["source"], "studio");
    assert_eq!(next["icons"]["folder"]["choice"], "teal");
    assert_eq!(next["icons"]["folder"]["choice_source"], "locked");
    let relock = call("set", json!({"icons":{"treatment":"outline","lock":true}})).unwrap();
    assert_eq!(relock["icons"]["folder"], next["icons"]["folder"]);
    let local = call(
        "set",
        json!({"studio":false,"icons":{"reset":"treatment","lock":false}}),
    )
    .unwrap();
    assert_eq!(local["icons"]["folder"]["value"], "rose");
    assert_eq!(local["icons"]["treatment"]["source"], "default");
    let page = call("history", json!({})).unwrap();
    let entry = &page["entries"][0];
    for side in ["before", "after"] {
        assert_eq!(entry[side]["icons"]["adjustment"]["folder"], "rose");
    }
    let edit = entry["icon_changes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|edit| edit["scope"] == "theme")
        .unwrap();
    assert_eq!(edit["before"], json!({"treatment":"outline","folder":null}));
    assert_eq!(edit["after"], json!({"treatment":null,"folder":null}));
    for bad in [
        json!(null),
        json!({}),
        json!({"treatment":"other"}),
        json!({"folder":"#abcdef"}),
        json!({"reset":null}),
        json!({"lock":1}),
        json!({"path":"custom.svg"}),
    ] {
        assert_eq!(
            call("set", json!({"icons":bad})).unwrap_err().kind,
            ErrorKind::InvalidInput
        );
    }
    assert_eq!(call("get", json!({})).unwrap()["revision"], local["revision"]);
    let back = call("set", json!({"theme":"dark"})).unwrap();
    assert_eq!(back["icons"]["treatment"]["value"], "duotone");
    assert_eq!(back["icons"]["folder"]["source"], "adjustment");
    assert_eq!(call("reset", json!({})).unwrap()["icons"], initial["icons"]);
}

#[test]
fn icon_trials_follow_live_locks_and_recheck_the_previewed_design_before_keep() {
    let fx = Fixture::new("trial-icons");
    let set = |args| run_json("appearance", "set", args, &fx.paths).unwrap();
    set(json!({"theme":"light","icons":{"treatment":"solid","folder":"blue"}}));
    set(json!({"theme":"dark","icons":{"treatment":"duotone","lock":true}}));
    let trial = ThemeTrial::stage(&fx.paths, "nullkeel-light", None).unwrap();
    let icons = trial.active(true).icons;
    assert_eq!(icons.adjustment.treatment, Some(crowbar_theme::icons::Treatment::Solid));
    assert_eq!(
        icons.locked.unwrap().treatment,
        crowbar_theme::icons::Treatment::Duotone
    );
    set(json!({"icons":{"lock":false}}));
    let kept = trial.apply(&fx.paths, false, || true).unwrap().active_theme;
    assert_eq!(kept.icons.adjustment, icons.adjustment);
    assert_eq!(kept.icons.locked, None);
    let stale = ThemeTrial::stage(&fx.paths, "nullkeel-light", None).unwrap();
    set(json!({"icons":{"folder":"gold"}}));
    assert_eq!(
        stale.apply(&fx.paths, false, || true).unwrap_err(),
        AppearanceError::Conflict {
            fields: vec![AppearanceField::FolderColor],
            latest: Box::new(revision(&fx)),
        }
    );
}

#[test]
fn cursor_settings_are_independent_of_icons_and_report_the_choice_under_each_lock() {
    let fx = Fixture::new("cursor");
    let call = |act, args| run_json("appearance", act, args, &fx.paths).map(|(_, answer)| answer);
    let initial = call("get", json!({})).unwrap();
    assert_eq!(initial["cursor"]["family"]["value"], "outline");
    assert_eq!(initial["cursor"]["size"]["value"], 24);
    let first = call("set", json!({"cursor":{"family":"duotone","size":40,"lock_size":true}})).unwrap();
    assert_eq!(first["icons"], initial["icons"]);
    let second = call(
        "set",
        json!({"theme":"light","studio":true,"icons":{"treatment":"solid"},"cursor":{"size":20,"lock_family":true}}),
    )
    .unwrap();
    assert_eq!(second["cursor"]["family"]["value"], "outline");
    assert_eq!(second["cursor"]["family"]["source"], "locked");
    assert_eq!(second["cursor"]["adjustment"]["size"], 20);
    assert_eq!(second["cursor"]["size"], first["cursor"]["size"]);
    let before = call("set", json!({"cursor":{"lock_size":false}})).unwrap();
    assert_eq!(before["cursor"]["size"]["value"], 20);
    assert_eq!(before["cursor"]["size"]["source"], "adjustment");
    for bad in [
        json!(null),
        json!({}),
        json!({"size":"small"}),
        json!({"size":31}),
        json!({"lock_family":1}),
        json!({"reset":null}),
        json!({"family":"missing"}),
        json!({"family":"../icons"}),
        json!({"path":"left_ptr"}),
    ] {
        assert_eq!(
            call("set", json!({"cursor":bad})).unwrap_err().kind,
            ErrorKind::InvalidInput
        );
    }
    assert_eq!(call("get", json!({})).unwrap()["revision"], before["revision"]);
    let dark = call("set", json!({"theme":"dark","cursor":{"lock_family":false}})).unwrap();
    assert_eq!(dark["cursor"]["family"]["value"], "duotone");
    assert_eq!(dark["cursor"]["size"]["value"], 40);
    assert_eq!(call("reset", json!({})).unwrap()["cursor"], initial["cursor"]);
}

#[test]
fn cursor_trials_keep_live_locks_but_recheck_both_adjustments() {
    let fx = Fixture::new("cursor-trial");
    let set = |args| run_json("appearance", "set", args, &fx.paths).unwrap();
    set(json!({"theme":"light","cursor":{"family":"solid","size":20}}));
    set(json!({"theme":"dark","cursor":{"family":"duotone","size":32,"lock_size":true}}));
    let trial = ThemeTrial::stage(&fx.paths, "nullkeel-light", None).unwrap();
    let selection = trial.active(false).cursor.selection();
    assert_eq!(selection.family, crowbar_theme::cursor::Family::Solid);
    assert_eq!(selection.size.pixels(), 32);
    set(json!({"cursor":{"lock_size":false}}));
    let kept = trial.apply(&fx.paths, false, || true).unwrap().active_theme;
    assert_eq!(kept.cursor.selection().size.pixels(), 20);
    let stale = ThemeTrial::stage(&fx.paths, "nullkeel-light", None).unwrap();
    set(json!({"cursor":{"family":"outline","size":48}}));
    assert_eq!(
        stale.apply(&fx.paths, false, || true).unwrap_err(),
        AppearanceError::Conflict {
            fields: vec![AppearanceField::CursorFamily, AppearanceField::CursorSize],
            latest: Box::new(revision(&fx))
        }
    );
}

#[test]
fn a_private_trial_repairs_unreadable_controls_without_touching_the_design_or_app_files() {
    let fx = Fixture::new("trial-contrast");
    let store = fx.paths.theme_store();
    let mut colors = crowbar_theme::builtin::nord().colors;
    colors.text = colors.canvas;
    colors.muted = colors.surface;
    colors.focus = colors.canvas;
    let design = store
        .save_custom_theme("Fog", colors.clone(), crowbar_theme::Appearance::Dark, &[])
        .unwrap();
    let before = store.load_active();
    let trial = ThemeTrial::stage(&fx.paths, &design.id, None).unwrap();
    let active = trial.active(false);
    assert!(crowbar_theme::contrast_ratio(active.colors.text, active.colors.canvas) >= 4.5);
    assert_eq!(active.contrast, crowbar_theme::accessibility::ContrastMode::Adjusted);
    assert_eq!(trial.design().colors, colors);
    assert_eq!(store.display_appearance().unwrap().revision(), 0);
    assert!(!fx.paths.xdg_config_dir().join("foot/theme.ini").exists());
    drop(trial);
    assert_eq!(store.load_active(), before);
}

fn projected_palettes(paths: &AppearancePaths) -> [String; 4] {
    [
        paths.xdg_config_dir().join("foot/theme.ini"),
        paths.config_dir().join("ghostty.conf"),
        paths.xdg_config_dir().join("gtk-3.0/colors.css"),
        paths.xdg_config_dir().join("gtk-4.0/colors.css"),
    ]
    .map(|path| fs::read_to_string(path).unwrap())
}

#[test]
fn undo_and_restore_project_a_contrast_only_change_into_every_managed_palette() {
    let fx = Fixture::new("history-contrast");
    save_own_themes(&fx);
    apply_theme(&fx.paths, "fixture", Some("first.png")).unwrap();
    let ordinary = projected_palettes(&fx.paths);
    let enabled = set(
        &fx.paths,
        &AppearanceSetArgs {
            high_contrast: Some(true),
            ..Default::default()
        },
    )
    .unwrap();
    let high = projected_palettes(&fx.paths);
    assert!(high.iter().zip(&ordinary).all(|(a, b)| a != b));
    let reverted = undo(&fx.paths, &ThemeUndoArgs::default()).unwrap();
    assert_eq!(reverted.fields, [AppearanceField::HighContrast]);
    assert!(!reverted.appearance.high_contrast);
    assert!(projected_palettes(&fx.paths) == ordinary);
    assert_eq!(reverted.applications.unwrap().revision, reverted.appearance.revision);
    let restored = restore(
        &fx.paths,
        &AppearanceRestoreArgs {
            revision: enabled.revision,
            expected_revision: Some(reverted.appearance.revision),
        },
    )
    .unwrap();
    assert_eq!(restored.fields, [AppearanceField::HighContrast]);
    assert!(restored.appearance.high_contrast);
    assert!(projected_palettes(&fx.paths) == high);
    assert_eq!(restored.applications.unwrap().revision, restored.appearance.revision);
}

#[test]
fn a_contrast_edit_projects_the_current_design_and_preserves_motion_across_other_writers() {
    let fx = Fixture::new("project-contrast");
    save_own_themes(&fx);
    let store = fx.paths.theme_store();
    let active = apply_theme(&fx.paths, "fixture", Some("second.png")).unwrap();
    let app_files = || projected_palettes(&fx.paths);
    let before = app_files();
    let base = revision(&fx);
    let motion = FakeMotion {
        reduced: Cell::new(false),
        fail: false,
    };
    let mut draft = base.preferences().clone();
    draft.high_contrast = true;
    set(
        &fx.paths,
        &AppearanceSetArgs {
            reduced_motion: Some(false),
            ..Default::default()
        },
    )
    .unwrap();
    let saved = save_checked(&fx.paths, &draft, &base, AppearanceEdits::default(), &motion).unwrap();
    assert!(saved.appearance.high_contrast && !saved.appearance.reduced_motion);
    assert!(motion.reduced.get());
    assert_eq!(saved.applications.unwrap().revision, 3);
    assert!(base.choice().same_design(saved.revision.choice()));
    assert_eq!(saved.active_theme.background_revision, active.background_revision);
    for generated in app_files() {
        assert!(
            generated.contains("000000") && generated.contains("ffffff"),
            "{generated}"
        );
    }
    let stale = save_checked(&fx.paths, &draft, &base, AppearanceEdits::default(), &motion);
    assert_eq!(
        stale.unwrap_err(),
        AppearanceError::Conflict {
            fields: vec![AppearanceField::HighContrast],
            latest: Box::new(saved.revision),
        }
    );
    let restored = set_with_motion(
        &fx.paths,
        &AppearanceSetArgs {
            high_contrast: Some(false),
            ..Default::default()
        },
        &motion,
    )
    .unwrap();
    assert!(!motion.reduced.get());
    assert_eq!(restored.active_theme.colors, active.colors);
    assert_eq!(app_files(), before);
    assert_eq!(store.appearance_history().unwrap().len(), 4);
}

#[test]
fn an_existing_catalog_picture_and_a_contrast_edit_share_a_revision() {
    let fx = Fixture::new("catalog-contrast");
    save_own_themes(&fx);
    let prior = apply_theme_result(&fx.paths, "fixture", Some("first.png")).unwrap();
    let theme = fx.paths.theme_store().get_theme("fixture").unwrap();
    let draft = CatalogEdit {
        photo: None,
        personalization: None,
        expected_revision: None,
        theme: &theme,
        background: Some("second.png"),
        digest: None,
        studio: None,
        reduced_motion: None,
        high_contrast: Some(true),
        text_size: None,
    };
    let saved = save_catalog_checked(&fx.paths, &prior.revision, draft, &NoAnimations).unwrap();
    assert!(saved.appearance.high_contrast);
    assert_eq!(saved.appearance.revision, prior.appearance.revision + 1);
    assert_eq!(saved.appearance.selected_background.as_deref(), Some("second.png"));
    assert_eq!(saved.active_theme.colors.canvas, 0);
    let mut next = draft;
    next.background = Some("first.png");
    let stale = save_catalog_checked(&fx.paths, &prior.revision, next, &NoAnimations);
    let AppearanceError::Conflict { fields, .. } = stale.unwrap_err() else {
        panic!()
    };
    assert!(fields.contains(&AppearanceField::HighContrast));
    assert_eq!(revision(&fx), saved.revision);
}

#[test]
fn an_agent_undo_review_reads_without_the_writer_and_rejects_a_stale_or_removed_change() {
    use crowbar_theme::store::WallpaperEdit;
    let fx = Fixture::new("review-agent");
    let store = fx.paths.theme_store();
    let mut agent = store.lock_appearance().unwrap().with_agent_source(true);
    let mut prefs = agent.current().preferences();
    prefs.high_contrast = true;
    agent.commit(&prefs, None, WallpaperEdit::Keep).unwrap();
    let mut writer = agent.with_agent_source(false);
    prefs.studio = true;
    writer.commit(&prefs, None, WallpaperEdit::Keep).unwrap();
    let review = ThemeUndoArgs {
        revision: Some(1),
        expected_revision: Some(2),
        agent: true,
        review: true,
        ..Default::default()
    };
    let before = store.active_fingerprint();
    let plan = undo(&fx.paths, &review).unwrap();
    assert_eq!(plan.status, HistoryStatus::Review);
    assert_eq!(plan.fields, [AppearanceField::HighContrast]);
    assert_eq!(plan.values[0].current, "on");
    assert_eq!(plan.values[0].proposed, "off");
    assert!(plan.appearance.studio);
    assert!(plan.applications.is_none());
    assert_eq!(store.active_fingerprint(), before);
    prefs.reduced_motion = !prefs.reduced_motion;
    writer.commit(&prefs, None, WallpaperEdit::Keep).unwrap();
    assert_eq!(undo(&fx.paths, &review).unwrap_err().kind, ErrorKind::Conflict);
    writer.remove_history(1).unwrap();
    drop(writer);
    let head = store.active_fingerprint();
    for read in [true, false] {
        let removed = ThemeUndoArgs {
            expected_revision: Some(3),
            review: read,
            ..review
        };
        assert_eq!(undo(&fx.paths, &removed).unwrap_err().kind, ErrorKind::InvalidInput);
        assert_eq!(store.active_fingerprint(), head);
    }
}

#[test]
fn pinning_over_a_draft_keeps_the_selected_catalog_background_for_follow() {
    let fx = Fixture::new("pin-over-draft");
    save_own_themes(&fx);
    let base = revision(&fx);
    let theme = fx.paths.theme_store().get_theme("fixture").unwrap();
    let picture = fx.root.join("photo.png");
    fs::write(&picture, ONE_ORANGE_PIXEL_PNG).unwrap();
    let pin = PhotoEdit::Pin(PersonalPicture::read(&picture).unwrap());
    for name in ["second.png", "first.png"] {
        let current = revision(&fx);
        let edit = CatalogEdit {
            photo: Some(&pin),
            theme: &theme,
            background: Some(name),
            digest: None,
            expected_revision: Some(current.choice().revision()),
            personalization: None,
            studio: None,
            reduced_motion: None,
            high_contrast: None,
            text_size: None,
        };
        let result = save_catalog_checked(&fx.paths, &current, edit, &NoAnimations).unwrap();
        assert!(result.appearance.wallpaper_pinned);
        assert_eq!(result.appearance.background.as_deref(), Some(name));
        let followed = follow_theme_wallpaper(&fx.paths, &result.revision).unwrap();
        assert_eq!(followed.appearance.selected_background.as_deref(), Some(name));
    }
    assert_eq!(revision(&fx).choice().revision(), base.choice().revision() + 4);
}

#[test]
fn a_new_pin_keeps_the_edited_presets_explicit_or_default_picture() {
    for (wallpaper, name) in [(None, "hoarfrost.png"), (Some(Wallpaper::Nightwatch), "nightwatch.png")] {
        let fx = Fixture::new("pin-preset");
        let base = revision(&fx);
        let file = fx.root.join("photo.png");
        fs::write(&file, ONE_ORANGE_PIXEL_PNG).unwrap();
        let draft = AppearancePreferences {
            theme: Theme::Light,
            wallpaper: wallpaper.unwrap_or_default(),
            ..base.preferences().clone()
        };
        let changes = AppearanceEdits {
            photo: Some(PhotoEdit::Pin(PersonalPicture::read(&file).unwrap())),
            wallpaper: wallpaper.is_some(),
            ..Default::default()
        };
        let result = save_checked(&fx.paths, &draft, &base, changes, &NoAnimations).unwrap();
        assert!(result.appearance.wallpaper_pinned);
        assert_eq!(result.appearance.background.as_deref(), Some(name));
        assert_eq!(result.revision.choice().revision(), base.choice().revision() + 1);
    }
}
