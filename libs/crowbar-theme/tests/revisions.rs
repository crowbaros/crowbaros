// SPDX-License-Identifier: MIT
#![cfg(test)]

use crowbar_theme::{
    ActiveTheme, Theme, ThemeStore, builtin,
    preferences::AppearancePreferences,
    store::{AppearanceLock, DesktopChange, WallpaperEdit},
    wallpaper::{self, Origin},
};
use std::{fs, io, os::unix::fs::PermissionsExt};

fn store(root: &tempfile::TempDir) -> ThemeStore {
    ThemeStore::new(root.path().join("crowbaros"), root.path().join("system"))
}

fn apply(lock: &mut AppearanceLock, theme: Option<&Theme>, wallpaper: WallpaperEdit<'_>) -> io::Result<bool> {
    lock.publish(DesktopChange {
        theme,
        wallpaper,
        preferences: None,
        ..DesktopChange::default()
    })
}

fn picture(store: &ThemeStore) -> std::path::PathBuf {
    fs::read_dir(store.appearance_directory())
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| path.extension().is_some_and(|ext| ext == "rgba"))
        .unwrap()
}

fn names(dir: &std::path::Path) -> Vec<String> {
    let mut names: Vec<_> = fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

#[test]
fn a_fresh_account_has_no_files_until_the_first_choice_and_only_one_store_afterward() {
    let root = tempfile::tempdir().unwrap();
    let first = store(&root);
    let fresh = first.display_appearance().unwrap();
    assert_eq!(fresh.revision(), 0);
    assert!(fresh.shows_edition(&builtin::nullkeel_dark()));
    assert_eq!(fresh.background(), Some("signal-feather.png"));
    assert_eq!(fresh.preferences(), &AppearancePreferences::default());
    assert!(fresh.recent().is_empty());
    assert!(first.saved_appearance().unwrap().is_none());
    assert!(!first.config_dir().exists());

    let bytes = Origin::Personal.encode(1, 1, [3; 16], &[42, 9, 4, 8]).unwrap();
    let mut writer = first.lock_appearance().unwrap();
    let preferences = AppearancePreferences {
        reduced_motion: false,
        ..Default::default()
    };
    writer
        .publish(DesktopChange {
            theme: Some(&builtin::nord()),
            wallpaper: WallpaperEdit::Personal(&bytes),
            preferences: Some(preferences),
            ..DesktopChange::default()
        })
        .unwrap();
    drop(writer);
    let reopened = store(&root);
    let saved = reopened.saved_appearance().unwrap().unwrap();
    assert_eq!(saved.revision(), 1);
    assert_eq!(saved.preferences(), &preferences);
    assert_eq!(saved.colors(), &builtin::nord().colors);
    assert_eq!(saved.background(), Some("signal-feather.png"));
    assert_eq!(saved.recent(), ["nord"]);
    assert_eq!(saved.wallpaper_bytes(&reopened).unwrap(), Some(bytes));
    let dir = reopened.appearance_directory();
    assert_eq!(dir.metadata().unwrap().permissions().mode() & 0o777, 0o700);
    for entry in fs::read_dir(&dir).unwrap().map(Result::unwrap) {
        assert_eq!(entry.metadata().unwrap().permissions().mode() & 0o777, 0o600);
    }
    let record = fs::read_to_string(reopened.active_path()).unwrap();
    assert!(!record.contains(root.path().to_str().unwrap()));
    assert_eq!(names(reopened.config_dir()), ["appearance", "appearance.lock"]);
}

#[test]
fn applying_a_theme_publishes_only_the_committed_record_and_managed_app_settings() {
    let root = tempfile::tempdir().unwrap();
    let store = store(&root);
    store.apply_theme("nord", None).unwrap();
    assert!(root.path().join("foot/theme.ini").is_file());
    assert_eq!(store.saved_appearance().unwrap().unwrap().theme_id(), "nord");
    assert_eq!(
        names(store.config_dir()),
        ["appearance", "appearance.lock", "ghostty.conf"]
    );
    assert_eq!(
        names(&store.appearance_directory()),
        ["active.json", "fontconfig.sha256", "foot.sha256", "ghostty.sha256"]
    );
}

#[test]
fn a_missing_or_foreign_picture_protects_ordinary_edits_including_replace_and_restore() {
    for damage in ["missing", "header", "short", "link", "symlink"] {
        let root = tempfile::tempdir().unwrap();
        let store = store(&root);
        let bytes = Origin::Personal.encode(1, 1, [1; 16], &[3; 4]).unwrap();
        let external = root.path().join("unrelated");
        fs::write(&external, &bytes).unwrap();
        let mut lock = store.lock_appearance().unwrap();
        apply(&mut lock, Some(&builtin::nord()), WallpaperEdit::Personal(&bytes)).unwrap();
        drop(lock);
        let original = store.saved_appearance().unwrap().unwrap();
        let head = store.active_path();
        let before = fs::read(&head).unwrap();
        let path = picture(&store);
        match damage {
            "missing" => fs::remove_file(&path).unwrap(),
            "header" => fs::write(&path, Origin::Bundled.encode(1, 1, [1; 16], &[3; 4]).unwrap()).unwrap(),
            "short" => fs::write(&path, &bytes[..bytes.len() - 1]).unwrap(),
            "link" => fs::hard_link(&path, root.path().join("linked")).unwrap(),
            "symlink" => {
                fs::remove_file(&path).unwrap();
                std::os::unix::fs::symlink(&external, &path).unwrap();
            }
            _ => unreachable!(),
        }
        assert!(original.wallpaper_bytes(&store).is_err(), "{damage}");
        assert!(store.lock_appearance().is_err(), "{damage}");
        assert!(store.saved_appearance().is_err(), "{damage}");
        assert_eq!(store.load_active(), ActiveTheme::fallback());
        assert_eq!(fs::read(&head).unwrap(), before);
        assert_eq!(fs::read(&external).unwrap(), bytes);
    }
}

#[test]
fn changed_pixels_are_never_shown_but_do_not_stop_another_choice() {
    let root = tempfile::tempdir().unwrap();
    let store = store(&root);
    let encode = |pixel| Origin::Personal.encode(1, 1, [1; 16], &[pixel; 4]).unwrap();
    let mut lock = store.lock_appearance().unwrap();
    apply(&mut lock, None, WallpaperEdit::Personal(&encode(3))).unwrap();
    fs::write(picture(&store), encode(4)).unwrap();
    assert!(lock.current().wallpaper_bytes(&store).is_err());
    assert!(lock.save_preferences(|choices| choices.reduced_motion = false).unwrap());
    assert!(apply(&mut lock, None, WallpaperEdit::Personal(&encode(3))).unwrap());
    assert_eq!(lock.current().wallpaper_bytes(&store).unwrap(), Some(encode(3)));
}

#[test]
fn a_record_written_while_locked_is_never_replaced() {
    let root = tempfile::tempdir().unwrap();
    let store = store(&root);
    store.apply_theme("nord", None).unwrap();
    let mut lock = store.lock_appearance().unwrap();
    let head = store.active_path();
    let record: serde_json::Value = serde_json::from_slice(&fs::read(&head).unwrap()).unwrap();
    for (field, value) in [("schema_version", 7), ("revision", 9)] {
        let mut other = record.clone();
        other[field] = value.into();
        let bytes = serde_json::to_vec(&other).unwrap();
        fs::write(&head, &bytes).unwrap();
        assert!(lock.save_preferences(|choices| choices.reduced_motion = false).is_err());
        assert!(lock.undo().is_err());
        assert_eq!(fs::read(&head).unwrap(), bytes);
        assert_eq!(lock.project_app_files().foot, crowbar_theme::store::FileStatus::Failed);
    }
}

#[test]
fn a_background_must_belong_to_its_theme_and_say_where_its_pixels_come_from() {
    let root = tempfile::tempdir().unwrap();
    let store = store(&root);
    let mut lock = store.lock_appearance().unwrap();
    let nord = builtin::nord();
    let encode = |origin: Origin| origin.encode(1, 1, [3; 16], &[4; 4]).unwrap();
    let bundled = encode(Origin::Bundled);
    for (name, pixels) in [
        ("nightwatch.png", &bundled),
        ("../nord.png", &bundled),
        ("quiet-signal.png", &encode(Origin::Personal)),
        ("quiet-signal.png", &b"not pixels".to_vec()),
    ] {
        let change = WallpaperEdit::Background { name, pixels };
        assert!(apply(&mut lock, Some(&nord), change).is_err(), "{name}");
    }
    assert!(apply(&mut lock, None, WallpaperEdit::Personal(&bundled)).is_err());
    let mut unsafe_id = nord.clone();
    unsafe_id.id = "../nord".into();
    assert!(apply(&mut lock, Some(&unsafe_id), WallpaperEdit::Keep).is_err());
    assert_eq!(lock.current().revision(), 0);
    assert!(!store.appearance_directory().exists());

    let name = "quiet-signal.png";
    let change = WallpaperEdit::Background { name, pixels: &bundled };
    apply(&mut lock, Some(&nord), change).unwrap();
    let identity = lock.current().identity(&store);
    assert_eq!(identity.selected_background(), Some(name));
    assert_eq!(identity.background_revision, Some("03".repeat(16)));
    apply(&mut lock, Some(&builtin::tokyo_night()), WallpaperEdit::Keep).unwrap();
    assert_eq!(lock.current().background(), Some("signal-feather.png"));
    assert_eq!(lock.current().identity(&store).selected_background(), None);
    assert_eq!(lock.current().background_for(&nord), Some(name));
}

#[test]
fn a_picture_left_by_an_interrupted_save_is_invisible_and_a_damaged_one_is_repaired() {
    let root = tempfile::tempdir().unwrap();
    let first = store(&root);
    first.apply_theme("nord", None).unwrap();
    let head = first.active_path();
    let previous = fs::read(&head).unwrap();
    let before = first.saved_appearance().unwrap().unwrap();
    let pixels = Origin::Personal.encode(1, 1, [0x43; 16], &[4; 4]).unwrap();
    let edit = |store: &ThemeStore| apply(&mut store.lock_appearance()?, None, WallpaperEdit::Personal(&pixels));
    edit(&first).unwrap();
    let image = picture(&first);
    fs::write(&head, &previous).unwrap();
    let reopened = store(&root);
    assert_eq!(reopened.saved_appearance().unwrap().as_ref(), Some(&before));
    assert!(reopened.wallpaper_info().unwrap().is_none());
    fs::write(&image, b"partial").unwrap();
    edit(&reopened).unwrap();
    assert_eq!(reopened.display_appearance().unwrap().revision(), 2);
    assert_eq!(fs::read(image).unwrap(), pixels);
}

#[test]
fn corrupt_or_foreign_records_are_preserved_and_display_defaults() {
    for fault in [
        "missing",
        "half written",
        "hard link",
        "symlink",
        "future version",
        "no revision",
        "unsafe theme",
        "unsafe background",
        "unsafe picture",
        "unsafe recent",
        "too many recent",
    ] {
        let root = tempfile::tempdir().unwrap();
        let store = store(&root);
        store.apply_theme("nullkeel-light", Some("quiet-signal.png")).unwrap();
        let head = store.active_path();
        let bytes = fs::read(&head).unwrap();
        let mut record: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        match fault {
            "missing" => fs::remove_file(&head).unwrap(),
            "half written" => fs::write(&head, &bytes[..bytes.len() / 2]).unwrap(),
            "hard link" => fs::hard_link(&head, root.path().join("alias")).unwrap(),
            "symlink" => {
                let target = root.path().join("target");
                fs::rename(&head, &target).unwrap();
                std::os::unix::fs::symlink(target, &head).unwrap();
            }
            _ => {
                match fault {
                    "future version" => record["schema_version"] = 9.into(),
                    "no revision" => record["revision"] = 0.into(),
                    "unsafe theme" => record["desktop"]["theme"]["id"] = "../nord".into(),
                    "unsafe background" => {
                        record["desktop"]["wallpaper"]["background"]["filename"] = "../sky.png".into();
                    }
                    "unsafe picture" => record["desktop"]["wallpaper"]["picture"]["id"] = "../sky".into(),
                    "unsafe recent" => record["recent"] = serde_json::json!(["a/b"]),
                    "too many recent" => record["recent"] = serde_json::json!(vec!["nord"; 17]),
                    _ => unreachable!(),
                }
                fs::write(&head, serde_json::to_vec(&record).unwrap()).unwrap();
            }
        }
        let contents = fs::read(&head).ok();
        assert_eq!(store.load_active(), ActiveTheme::fallback(), "{fault}");
        assert!(store.saved_appearance().is_err(), "{fault}");
        assert!(store.apply_theme("nord", None).is_err(), "{fault}");
        assert_eq!(fs::read(&head).ok(), contents, "{fault}");
    }
}

#[test]
fn a_record_with_a_field_or_a_name_this_build_cannot_use_still_shows_its_desktop() {
    let root = tempfile::tempdir().unwrap();
    let store = store(&root);
    store.apply_theme("nullkeel-light", None).unwrap();
    let head = store.active_path();
    let mut record: serde_json::Value = serde_json::from_slice(&fs::read(&head).unwrap()).unwrap();
    record["scene"] = "dawn".into();
    let preferences = &mut record["desktop"]["preferences"];
    preferences["typography"] = serde_json::json!({"interface": {"family": "Inter"}, "monospace": "Fira Code"});
    preferences["icons"] = serde_json::json!({"treatment": "solid", "apps": "../elsewhere"});
    preferences["cursor"].as_object_mut().unwrap().remove("size");
    fs::write(&head, serde_json::to_vec(&record).unwrap()).unwrap();
    let saved = store.saved_appearance().unwrap().unwrap();
    assert_eq!(saved.theme_id(), "nullkeel-light");
    let preferences = saved.preferences();
    assert_eq!(preferences.typography.interface.as_str(), "Manrope");
    assert_eq!(preferences.typography.monospace.as_str(), "Fira Code");
    assert_eq!(preferences.icons.apps, Default::default());
    assert_ne!(preferences.icons, Default::default());
    assert_eq!(saved.preferences().cursor, Default::default());
}

#[test]
fn readers_always_see_one_whole_desktop_while_writers_switch_the_palette_and_pixels() {
    let root = tempfile::tempdir().unwrap();
    let store = store(&root);
    let design = |revision: u8| {
        if revision.is_multiple_of(2) {
            builtin::nord()
        } else {
            builtin::tokyo_night()
        }
    };
    let publish = |revision: u8| {
        let bytes = Origin::Personal.encode(1, 1, [revision; 16], &[revision; 4]).unwrap();
        let mut lock = store.lock_appearance().unwrap();
        apply(&mut lock, Some(&design(revision)), WallpaperEdit::Personal(&bytes)).unwrap();
    };
    publish(1);
    let start = std::sync::Barrier::new(2);
    std::thread::scope(|scope| {
        let writer = scope.spawn(|| {
            start.wait();
            for i in 2..=40 {
                publish(i);
            }
        });
        start.wait();
        let mut previous = 0;
        while !writer.is_finished() {
            let saved = store.saved_appearance().unwrap().unwrap();
            let number = u8::try_from(saved.revision()).unwrap();
            assert!(number >= previous);
            previous = number;
            assert!(saved.shows_edition(&design(number)));
            match saved.wallpaper_bytes(&store) {
                Ok(pixels) => assert_eq!(wallpaper::decode(&pixels.unwrap()).unwrap().1, [number; 4]),
                Err(_) => assert!(store.saved_appearance().unwrap().unwrap().revision() > u64::from(number)),
            }
        }
        writer.join().unwrap();
    });
    assert_eq!(store.saved_appearance().unwrap().unwrap().revision(), 40);
}

#[test]
fn only_pictures_that_no_saved_desktop_names_are_removed() {
    let root = tempfile::tempdir().unwrap();
    let store = store(&root);
    let bytes = |i| Origin::Personal.encode(1, 1, [i; 16], &[i; 4]).unwrap();
    let mut writer = store.lock_appearance().unwrap();
    apply(&mut writer, None, WallpaperEdit::Personal(&bytes(0))).unwrap();
    let dir = store.appearance_directory();
    let lost = dir.join(format!("wallpaper-{}.rgba", "a".repeat(64)));
    fs::write(&lost, bytes(255)).unwrap();
    let other = dir.join(format!("wallpaper-{}.rgba", "0".repeat(64)));
    fs::write(&other, b"unrelated").unwrap();
    let link = dir.join(format!("wallpaper-{}.rgba", "1".repeat(64)));
    std::os::unix::fs::symlink(&other, &link).unwrap();
    let mut recent = Vec::new();
    for index in 1..=5 {
        apply(&mut writer, None, WallpaperEdit::Personal(&bytes(index))).unwrap();
        recent.push((writer.current().clone(), bytes(index)));
    }
    assert!(!lost.exists());
    assert_eq!(fs::read(&other).unwrap(), b"unrelated");
    assert!(link.is_symlink());
    for (saved, pixels) in &recent[2..] {
        assert_eq!(saved.wallpaper_bytes(&store).unwrap().as_ref(), Some(pixels));
    }
    assert!(recent[1].0.wallpaper_bytes(&store).is_err());
}

#[test]
fn an_interrupted_first_save_never_publishes_or_replaces_a_partial_store() {
    let root = tempfile::tempdir().unwrap();
    let store = store(&root);
    let mut writer = store.lock_appearance().unwrap();
    assert!(apply(&mut writer, None, WallpaperEdit::Personal(b"missing pixels")).is_err());
    assert!(store.saved_appearance().unwrap().is_none());
    assert_eq!(writer.current().revision(), 0);
    let abandoned = store.config_dir().join(".appearance-incomplete");
    fs::create_dir(&abandoned).unwrap();
    fs::write(abandoned.join("active.json"), b"unpublished").unwrap();
    assert!(
        writer
            .save_preferences(|choices| choices.reduced_motion = false)
            .unwrap()
    );
    assert_eq!(store.display_appearance().unwrap().revision(), 1);
    assert_eq!(fs::read(abandoned.join("active.json")).unwrap(), b"unpublished");
}

#[test]
fn simultaneous_first_writers_each_add_their_own_change() {
    let root = tempfile::tempdir().unwrap();
    let store = store(&root);
    let start = std::sync::Barrier::new(6);
    std::thread::scope(|scope| {
        for _ in 0..6 {
            scope.spawn(|| {
                start.wait();
                let mut lock = store.lock_appearance().unwrap();
                lock.save_preferences(|choices| choices.reduced_motion = !choices.reduced_motion)
                    .unwrap();
            });
        }
    });
    let saved = store.display_appearance().unwrap();
    assert_eq!(saved.revision(), 6);
    assert_eq!(saved.preferences(), &AppearancePreferences::default());
}

#[test]
fn the_recent_and_background_lists_stay_bounded_and_keep_what_was_used_last() {
    let root = tempfile::tempdir().unwrap();
    let store = store(&root);
    let mut writer = store.lock_appearance().unwrap();
    let mut theme = builtin::nord();
    for index in 0..140 {
        theme.id = format!("study-{index:03}");
        apply(&mut writer, Some(&theme), WallpaperEdit::Keep).unwrap();
    }
    let recent: Vec<_> = (124..140).rev().map(|index| format!("study-{index:03}")).collect();
    assert_eq!(writer.current().recent(), recent);
    for index in 124..140 {
        theme.id = format!("study-{index:03}");
        assert!(writer.current().background_for(&theme).is_some());
    }
    drop(writer);
    assert_eq!(store.display_appearance().unwrap().revision(), 140);
}
