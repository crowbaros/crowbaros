// SPDX-License-Identifier: MIT

use crowbar_theme::{
    ActiveTheme, ThemeColors, ThemeStore, builtin,
    preferences::AppearancePreferences,
    store::WallpaperEdit,
    wallpaper::{self, Origin},
};
use std::{fs, os::unix::fs::PermissionsExt};

fn store(root: &tempfile::TempDir) -> ThemeStore {
    ThemeStore::new(root.path().join("crowbaros"), root.path().join("system"))
}

#[test]
fn a_fresh_account_has_no_files_until_the_first_choice_and_only_one_store_afterward() {
    let root = tempfile::tempdir().unwrap();
    let first = store(&root);
    let fresh = first.display_appearance().unwrap();
    assert_eq!(fresh.revision(), 0);
    assert_eq!(fresh.theme_id(), "nullkeel-dark");
    assert_eq!(fresh.colors(), &builtin::nullkeel_dark().colors);
    assert_eq!(fresh.background(), Some("signal-feather.png"));
    assert_eq!(fresh.preferences(), AppearancePreferences::default());
    assert!(first.saved_appearance().unwrap().is_none());
    assert!(!first.config_dir().exists());

    let bytes = Origin::Personal.encode(1, 1, [3; 16], &[42, 9, 4, 8]).unwrap();
    let mut writer = first.lock_appearance().unwrap();
    let (active, mut prefs) = first
        .prepare_selection("nord", Some("quiet-signal.png"), Some(true), None)
        .unwrap();
    prefs.reduced_motion = false;
    writer
        .commit(&prefs, Some(active), WallpaperEdit::Replace(&bytes))
        .unwrap();
    drop(writer);
    let reopened = store(&root);
    let saved = reopened.saved_appearance().unwrap().unwrap();
    assert_eq!(saved.revision(), 1);
    assert_eq!(saved.preferences(), prefs);
    assert_eq!(saved.colors(), &builtin::nord().colors);
    assert_eq!(saved.active(&reopened).colors, ThemeColors::studio_neutral());
    assert_eq!(saved.background(), Some("quiet-signal.png"));
    assert_eq!(saved.wallpaper_bytes(&reopened).unwrap(), Some(bytes));
    assert_eq!(
        reopened.appearance_directory().metadata().unwrap().permissions().mode() & 0o777,
        0o700
    );

    prefs.studio = false;
    reopened
        .lock_appearance()
        .unwrap()
        .commit(&prefs, None, WallpaperEdit::Keep)
        .unwrap();
    assert_eq!(reopened.load_active().colors, builtin::nord().colors);
    assert_eq!(reopened.saved_appearance().unwrap().unwrap().revision(), 2);
    let mut names = fs::read_dir(reopened.config_dir())
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect::<Vec<_>>();
    names.sort();
    assert_eq!(names, ["appearance", "appearance.lock"]);
}

#[test]
fn a_personal_copy_cannot_inherit_an_installed_choices_second_background() {
    let root = tempfile::tempdir().unwrap();
    let store = store(&root);
    let theme = builtin::nullkeel_dark();
    store
        .apply_theme(&theme.id, Some("nightwatch.png"), Some(true))
        .unwrap();
    let folder = store.user_themes_dir().join(&theme.id);
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join("theme.json"), serde_json::to_vec(&theme).unwrap()).unwrap();

    let (active, _) = store.prepare_selection(&theme.id, None, None, None).unwrap();
    assert_eq!(active.background, theme.backgrounds.first().cloned());
    assert!(active.studio);
}

#[test]
fn applying_a_theme_publishes_only_the_committed_record_and_managed_app_settings() {
    let root = tempfile::tempdir().unwrap();
    let store = store(&root);
    store.apply_theme("nord", None, Some(false)).unwrap();
    assert!(root.path().join("foot/theme.ini").is_file());
    assert_eq!(store.saved_appearance().unwrap().unwrap().theme_id(), "nord");
    let mut names = fs::read_dir(store.config_dir())
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect::<Vec<_>>();
    names.sort();
    assert_eq!(names, ["appearance", "appearance.lock", "ghostty.conf"]);
}

fn object(store: &ThemeStore, prefix: &str) -> std::io::Result<std::path::PathBuf> {
    fs::read_dir(store.appearance_directory())?
        .filter_map(Result::ok)
        .find(|entry| entry.file_name().as_encoded_bytes().starts_with(prefix.as_bytes()))
        .map(|entry| entry.path())
        .ok_or_else(|| std::io::Error::other("Missing revision object"))
}

#[test]
fn missing_and_tampered_assets_protect_ordinary_edits_including_replace_and_restore() {
    for damage in ["missing", "header", "short", "payload", "link", "symlink"] {
        let root = tempfile::tempdir().unwrap();
        let store = store(&root);
        let bytes = Origin::Personal.encode(1, 1, [1; 16], &[3; 4]).unwrap();
        let external = root.path().join("unrelated");
        fs::write(&external, &bytes).unwrap();
        let (active, prefs) = store.prepare_selection("nord", None, None, None).unwrap();
        store
            .lock_appearance()
            .unwrap()
            .commit(&prefs, Some(active), WallpaperEdit::Replace(&bytes))
            .unwrap();
        let original = store.saved_appearance().unwrap().unwrap();
        let head = store.active_path();
        let before = fs::read(&head).unwrap();
        let path = object(&store, "wallpaper-").unwrap();
        match damage {
            "missing" => fs::remove_file(&path).unwrap(),
            "header" => fs::write(&path, Origin::Bundled.encode(1, 1, [1; 16], &[3; 4]).unwrap()).unwrap(),
            "short" => fs::write(&path, &bytes[..bytes.len() - 1]).unwrap(),
            "payload" => fs::write(&path, Origin::Personal.encode(1, 1, [1; 16], &[4; 4]).unwrap()).unwrap(),
            "link" => fs::hard_link(&path, root.path().join("linked")).unwrap(),
            "symlink" => {
                fs::remove_file(&path).unwrap();
                std::os::unix::fs::symlink(&external, &path).unwrap();
            }
            _ => unreachable!(),
        }
        assert!(original.wallpaper_bytes(&store).is_err(), "{damage}");
        for edit in [
            WallpaperEdit::Keep,
            WallpaperEdit::Restore,
            WallpaperEdit::Replace(&bytes),
        ] {
            let result = store
                .lock_appearance()
                .and_then(|mut lock| lock.commit(&original.preferences(), None, edit));
            assert!(result.is_err(), "{damage}");
            assert_eq!(fs::read(&head).unwrap(), before);
            assert_eq!(fs::read(&external).unwrap(), bytes);
        }
        if damage != "payload" {
            assert!(store.saved_appearance().is_err(), "{damage}");
            assert_eq!(store.load_active(), ActiveTheme::fallback());
        }
    }
}

#[test]
fn a_future_reference_written_while_locked_is_never_replaced() {
    let root = tempfile::tempdir().unwrap();
    let store = store(&root);
    store.apply_theme("nord", None, None).unwrap();
    let mut lock = store.lock_appearance().unwrap();
    let head = store.active_path();
    let mut future: serde_json::Value = serde_json::from_slice(&fs::read(&head).unwrap()).unwrap();
    future["schema_version"] = 7.into();
    let bytes = serde_json::to_vec(&future).unwrap();
    fs::write(&head, &bytes).unwrap();
    assert!(
        lock.commit(&AppearancePreferences::default(), None, WallpaperEdit::Keep)
            .is_err()
    );
    assert_eq!(fs::read(&head).unwrap(), bytes);
    assert_eq!(store.load_active(), ActiveTheme::fallback());
}

#[test]
fn a_design_cannot_bind_a_revision_to_absent_or_different_pixels() {
    for origin in [None, Some(Origin::Personal), Some(Origin::Bundled)] {
        let root = tempfile::tempdir().unwrap();
        let store = store(&root);
        if let Some(origin) = origin {
            let bytes = origin.encode(1, 1, [3; 16], &[4; 4]).unwrap();
            store
                .lock_appearance()
                .unwrap()
                .commit(&AppearancePreferences::default(), None, WallpaperEdit::Replace(&bytes))
                .unwrap();
        }
        let revision = if origin == Some(Origin::Bundled) { "04" } else { "03" };
        assert!(
            store
                .apply_with_wallpaper("nord", Some("quiet-signal.png"), None, Some(revision.repeat(16)))
                .is_err()
        );
        assert_ne!(store.load_active().theme_id, "nord");
    }
}

#[test]
fn retaining_a_bundled_revision_requires_its_original_theme_and_filename() {
    let root = tempfile::tempdir().unwrap();
    let store = store(&root);
    let mut active = ActiveTheme::from_theme(builtin::nord(), false, Some("quiet-signal.png".into()));
    let revision = "03".repeat(16);
    active.background_revision = Some(revision.clone());
    let pixels = Origin::Bundled.encode(1, 1, [3; 16], &[7; 4]).unwrap();
    store
        .lock_appearance()
        .unwrap()
        .commit(
            &AppearancePreferences::default(),
            Some(active),
            WallpaperEdit::Replace(&pixels),
        )
        .unwrap();
    let before = store.lock_appearance().unwrap().current().clone();
    for (theme, file) in [("nullkeel-dark", "quiet-signal.png"), ("nord", "signal-feather.png")] {
        assert!(
            store
                .apply_with_wallpaper(theme, Some(file), Some(true), Some(revision.clone()))
                .is_err()
        );
        assert_eq!(store.saved_appearance().unwrap().as_ref(), Some(&before));
    }
    let retained = store
        .apply_with_wallpaper("nord", Some("quiet-signal.png"), Some(true), Some(revision.clone()))
        .unwrap();
    assert!(retained.studio);
    assert_eq!(retained.background_revision, Some(revision));
    assert_eq!(
        store
            .saved_appearance()
            .unwrap()
            .unwrap()
            .wallpaper_bytes(&store)
            .unwrap(),
        Some(pixels)
    );
}

#[test]
fn a_personal_copy_cannot_inherit_the_installed_background_revision() {
    let root = tempfile::tempdir().unwrap();
    let store = store(&root);
    let theme = builtin::nord();
    let file = "quiet-signal.png";
    let mut active = ActiveTheme::from_theme(theme.clone(), false, Some(file.into()));
    let revision = "03".repeat(16);
    active.background_revision = Some(revision.clone());
    let pixels = Origin::Bundled.encode(1, 1, [3; 16], &[7; 4]).unwrap();
    store
        .lock_appearance()
        .unwrap()
        .commit(
            &AppearancePreferences::default(),
            Some(active),
            WallpaperEdit::Replace(&pixels),
        )
        .unwrap();
    let original = store.display_appearance().unwrap();
    let folder = store.user_themes_dir().join(&theme.id);
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join("theme.json"), serde_json::to_vec(&theme).unwrap()).unwrap();
    assert!(
        store
            .apply_with_wallpaper(&theme.id, Some(file), Some(true), Some(revision))
            .is_err()
    );
    assert_eq!(store.display_appearance().unwrap(), original);
    let personal = store.apply_theme(&theme.id, Some(file), Some(true)).unwrap();
    assert_eq!(personal.background_revision, None);
    assert!(store.display_appearance().unwrap().personal_theme());
    assert_eq!(store.load_identity().unwrap().selected_background(), None);
}

#[test]
fn unpublished_objects_are_invisible_and_reusable_only_when_their_bytes_match() {
    use std::os::unix::fs::MetadataExt;

    let root = tempfile::tempdir().unwrap();
    let first = store(&root);
    first.apply_theme("nord", None, None).unwrap();
    let head = first.active_path();
    let previous = fs::read(&head).unwrap();
    let old: serde_json::Value = serde_json::from_slice(&previous).unwrap();
    let before = first.saved_appearance().unwrap().unwrap();
    let pixels = Origin::Personal.encode(1, 1, [0x43; 16], &[4; 4]).unwrap();
    let edit = |store: &ThemeStore| {
        store
            .lock_appearance()?
            .commit(&before.preferences(), None, WallpaperEdit::Replace(&pixels))
    };
    edit(&first).unwrap();
    let published = fs::read(&head).unwrap();
    let new: serde_json::Value = serde_json::from_slice(&published).unwrap();
    let path = first
        .appearance_directory()
        .join(format!("revision-{}.json", new["record"].as_str().unwrap()));
    let record = fs::read(&path).unwrap();
    let saved: serde_json::Value = serde_json::from_slice(&record).unwrap();
    assert_eq!(saved["previous"], old["record"]);
    assert_eq!(saved["revision"], 2);
    assert_eq!(new["revision"], 2);
    assert!(!String::from_utf8_lossy(&record).contains(root.path().to_str().unwrap()));
    let image = object(&first, "wallpaper-").unwrap();
    let inode = image.metadata().unwrap().ino();
    fs::write(&head, &previous).unwrap();
    let reopened = store(&root);
    assert_eq!(reopened.saved_appearance().unwrap().as_ref(), Some(&before));
    assert!(reopened.wallpaper_info().unwrap().is_none());
    fs::write(&image, b"partial").unwrap();
    assert!(edit(&reopened).is_err());
    assert_eq!(fs::read(&image).unwrap(), b"partial");
    assert_eq!(fs::read(&head).unwrap(), previous);
    fs::write(&image, &pixels).unwrap();
    edit(&reopened).unwrap();
    assert_eq!(reopened.display_appearance().unwrap().revision(), 2);
    assert_eq!(reopened.appearance_history().unwrap().len(), 2);
    assert_eq!(image.metadata().unwrap().ino(), inode);
    assert_eq!(fs::read(image).unwrap(), pixels);
    for entry in fs::read_dir(reopened.appearance_directory()).unwrap() {
        assert_eq!(entry.unwrap().metadata().unwrap().mode() & 0o777, 0o600);
    }
}

#[test]
fn a_revision_from_before_background_recall_keeps_its_picture_and_history_across_a_save() {
    use sha2::{Digest, Sha256};

    let root = tempfile::tempdir().unwrap();
    let first = store(&root);
    let picture = Origin::Bundled.encode(1, 1, [7; 16], &[1, 2, 3, 255]).unwrap();
    let theme = builtin::nullkeel_dark();
    let name = "nightwatch.png";
    let (active, prefs) = first.prepare_selection(&theme.id, Some(name), None, None).unwrap();
    first
        .lock_appearance()
        .unwrap()
        .commit(&prefs, Some(active), WallpaperEdit::Replace(&picture))
        .unwrap();
    let history = first.appearance_history().unwrap();
    let encoded = fs::read(object(&first, "revision-").unwrap()).unwrap();
    let mut record: serde_json::Value = serde_json::from_slice(&encoded).unwrap();
    record.as_object_mut().unwrap().remove("remembered").unwrap();
    let legacy = serde_json::to_vec(&record).unwrap();
    let id = format!("{:x}", Sha256::digest(&legacy));
    let path = first.appearance_directory().join(format!("revision-{id}.json"));
    fs::write(&path, &legacy).unwrap();
    let mut head: serde_json::Value = serde_json::from_slice(&fs::read(first.active_path()).unwrap()).unwrap();
    head["record"] = id.into();
    let reference = serde_json::to_vec(&head).unwrap();
    fs::write(first.active_path(), &reference).unwrap();

    let reopened = store(&root);
    let saved = reopened.display_appearance().unwrap();
    assert_eq!(saved.background_for(&theme), Some(name));
    assert_eq!(saved.wallpaper_bytes(&reopened).unwrap(), Some(picture));
    assert_eq!(reopened.appearance_history().unwrap(), history);
    assert_eq!(fs::read(reopened.active_path()).unwrap(), reference);
    reopened.apply_theme("nord", None, None).unwrap();
    let next = reopened.display_appearance().unwrap();
    assert_eq!(next.revision(), 2);
    assert_eq!(next.background_for(&theme), Some(name));
    assert_eq!(reopened.appearance_history().unwrap()[1..], history);
    assert_eq!(fs::read(path).unwrap(), legacy);
}

#[test]
fn corrupt_or_future_revisions_are_preserved_and_display_defaults() {
    use sha2::{Digest, Sha256};

    for fault in [
        "missing head",
        "bad head",
        "hard-linked head",
        "symlinked head",
        "mismatched number",
        "missing record",
        "damaged record",
        "future record",
        "foreign field",
        "null backgrounds",
        "unsafe background",
        "broken history",
    ] {
        let root = tempfile::tempdir().unwrap();
        let store = store(&root);
        store.apply_theme("nullkeel-light", None, None).unwrap();
        let dir = store.appearance_directory();
        let head = dir.join("active.json");
        let mut reference: serde_json::Value = serde_json::from_slice(&fs::read(&head).unwrap()).unwrap();
        let record = object(&store, "revision-").unwrap();
        let mut value: serde_json::Value = serde_json::from_slice(&fs::read(&record).unwrap()).unwrap();
        match fault {
            "missing head" => fs::remove_file(&head).unwrap(),
            "bad head" => fs::write(&head, b"{").unwrap(),
            "hard-linked head" => fs::hard_link(&head, root.path().join("alias")).unwrap(),
            "symlinked head" => {
                let target = root.path().join("target");
                fs::rename(&head, &target).unwrap();
                std::os::unix::fs::symlink(target, &head).unwrap();
            }
            "mismatched number" => {
                reference["revision"] = 99.into();
                fs::write(&head, serde_json::to_vec(&reference).unwrap()).unwrap();
            }
            "missing record" => fs::remove_file(&record).unwrap(),
            "damaged record" => fs::write(&record, b"damaged").unwrap(),
            _ => {
                match fault {
                    "future record" => value["schema_version"] = 9.into(),
                    "foreign field" => value["future_choice"] = true.into(),
                    "null backgrounds" => value["remembered"] = serde_json::Value::Null,
                    "unsafe background" => {
                        value["remembered"] =
                            serde_json::json!([{"design": "aa".repeat(32), "filename": "../sky.png"}]);
                    }
                    "broken history" => value["previous"] = "aa".repeat(32).into(),
                    _ => unreachable!(),
                }
                let data = serde_json::to_vec(&value).unwrap();
                let id = format!("{:x}", Sha256::digest(&data));
                fs::write(dir.join(format!("revision-{id}.json")), data).unwrap();
                reference["record"] = id.into();
                fs::write(&head, serde_json::to_vec(&reference).unwrap()).unwrap();
            }
        }
        let contents = fs::read(&head).ok();
        assert_eq!(store.load_active(), ActiveTheme::fallback(), "{fault}");
        assert!(store.saved_appearance().is_err(), "{fault}");
        assert!(store.apply_theme("nord", None, None).is_err(), "{fault}");
        assert_eq!(fs::read(&head).ok(), contents, "{fault}");
    }
}

#[test]
fn readers_can_finish_an_older_revision_while_writers_switch_the_palette_and_pixels() {
    let root = tempfile::tempdir().unwrap();
    let store = store(&root);
    let publish = |revision: u8| {
        let design = if revision.is_multiple_of(2) {
            "nord"
        } else {
            "tokyo-night"
        };
        let mut lock = store.lock_appearance().unwrap();
        let (active, prefs) = store.prepare_selection(design, None, Some(false), None).unwrap();
        let bytes = Origin::Personal.encode(1, 1, [revision; 16], &[revision; 4]).unwrap();
        lock.commit(&prefs, Some(active), WallpaperEdit::Replace(&bytes))
            .unwrap();
    };
    publish(1);
    let first = store.saved_appearance().unwrap().unwrap();
    let start = std::sync::Barrier::new(2);
    std::thread::scope(|scope| {
        let writer = scope.spawn(|| {
            start.wait();
            for i in 2..=24 {
                publish(i);
            }
        });
        start.wait();
        let mut previous = 0;
        loop {
            let saved = store.saved_appearance().unwrap().unwrap();
            let number = u8::try_from(saved.revision()).unwrap();
            assert!(number >= previous);
            previous = number;
            let design = if number.is_multiple_of(2) {
                builtin::nord()
            } else {
                builtin::tokyo_night()
            };
            assert_eq!(saved.theme_id(), design.id);
            assert_eq!(saved.colors(), &design.colors);
            let pixels = saved.wallpaper_bytes(&store).unwrap().unwrap();
            assert_eq!(wallpaper::decode(&pixels).unwrap().1, [number; 4]);
            if writer.is_finished() {
                break;
            }
            std::thread::yield_now();
        }
        writer.join().unwrap();
    });
    assert_eq!(store.saved_appearance().unwrap().unwrap().revision(), 24);
    let original = first.wallpaper_bytes(&store).unwrap().unwrap();
    assert_eq!(wallpaper::decode(&original).unwrap().1, [1; 4]);
}

#[test]
fn thirty_revisions_keep_their_distinct_pixels_and_the_picture_needed_to_undo_the_oldest_change() {
    use sha2::{Digest, Sha256};

    let root = tempfile::tempdir().unwrap();
    let store = store(&root);
    let bytes = |i| Origin::Personal.encode(1, 1, [i; 16], &[i; 4]).unwrap();
    let original = bytes(0);
    let mut writer = store.lock_appearance().unwrap();
    writer
        .commit(
            &AppearancePreferences::default(),
            None,
            WallpaperEdit::Replace(&original),
        )
        .unwrap();
    let dir = store.appearance_directory();
    let orphan = bytes(255);
    let lost = dir.join(format!("wallpaper-{:x}.rgba", Sha256::digest(&orphan)));
    fs::write(&lost, orphan).unwrap();
    let other = dir.join(format!("wallpaper-{}.rgba", "0".repeat(64)));
    fs::write(&other, b"unrelated").unwrap();
    let link = dir.join(format!("revision-{}.json", "1".repeat(64)));
    std::os::unix::fs::symlink(&other, &link).unwrap();
    let mut retained = Vec::new();
    for index in 1..=43 {
        let pixels = bytes(if index == 42 { 14 } else { index });
        writer
            .commit(&writer.current().preferences(), None, WallpaperEdit::Replace(&pixels))
            .unwrap();
        if index >= 14 {
            retained.push((writer.current().clone(), pixels));
        }
    }
    let count = |prefix: &str| {
        fs::read_dir(&dir)
            .unwrap()
            .map(Result::unwrap)
            .filter(|file| {
                file.path() != other && file.path() != link && file.file_name().to_string_lossy().starts_with(prefix)
            })
            .count()
    };
    assert_eq!(count("revision-"), 30);
    assert_eq!(count("wallpaper-"), 30);
    assert!(!lost.exists());
    assert_eq!(fs::read(&other).unwrap(), b"unrelated");
    assert!(link.is_symlink());
    for (saved, pixels) in retained {
        assert_eq!(saved.wallpaper_bytes(&store).unwrap(), Some(pixels));
    }
}

#[test]
fn an_interrupted_first_save_never_publishes_or_replaces_a_partial_store() {
    let root = tempfile::tempdir().unwrap();
    let store = store(&root);
    let mut writer = store.lock_appearance().unwrap();
    let prefs = AppearancePreferences::default();
    assert!(
        writer
            .commit(&prefs, None, WallpaperEdit::Replace(b"missing pixels"))
            .is_err()
    );
    assert!(store.saved_appearance().unwrap().is_none());
    assert_eq!(writer.current().revision(), 0);
    let abandoned = store.config_dir().join(".appearance-incomplete");
    fs::create_dir(&abandoned).unwrap();
    fs::write(abandoned.join("active.json"), b"unpublished").unwrap();
    writer.commit(&prefs, None, WallpaperEdit::Keep).unwrap();
    assert_eq!(store.display_appearance().unwrap().revision(), 1);
    assert_eq!(fs::read(abandoned.join("active.json")).unwrap(), b"unpublished");
}

#[test]
fn deleting_a_design_requires_a_readable_committed_selection() {
    let root = tempfile::tempdir().unwrap();
    let store = store(&root);
    let theme = store
        .save_custom_theme("Jetty", builtin::nord().colors, crowbar_theme::Appearance::Dark, &[])
        .unwrap();
    store.apply_theme(&theme.id, None, None).unwrap();
    fs::write(store.active_path(), b"partial").unwrap();
    assert!(store.delete_custom_theme(&theme.id).is_err());
    assert_eq!(store.get_theme(&theme.id), Some(theme));
    assert_eq!(fs::read(store.active_path()).unwrap(), b"partial");
}

#[test]
fn simultaneous_first_writers_advance_one_history() {
    let root = tempfile::tempdir().unwrap();
    let store = store(&root);
    let start = std::sync::Barrier::new(6);
    std::thread::scope(|scope| {
        for _ in 0..6 {
            scope.spawn(|| {
                start.wait();
                let mut lock = store.lock_appearance().unwrap();
                let mut prefs = lock.current().preferences();
                prefs.studio = !prefs.studio;
                lock.commit(&prefs, None, WallpaperEdit::Keep).unwrap();
            });
        }
    });
    let saved = store.display_appearance().unwrap();
    assert_eq!(saved.revision(), 6);
    assert_eq!(saved.preferences(), AppearancePreferences::default());
}

#[test]
fn recovery_preserves_motion_pins_and_history_and_ignores_broken_catalogs() {
    let root = tempfile::tempdir().unwrap();
    let store = store(&root);
    let mut prefs = AppearancePreferences {
        studio: true,
        reduced_motion: false,
        ..Default::default()
    };
    let mut writer = store.lock_appearance().unwrap();
    writer.commit_builtin(&prefs, WallpaperEdit::Restore).unwrap();
    writer.set_pinned(1, true).unwrap();
    drop(writer);
    let folder = store.user_themes_dir().join("nullkeel-dark");
    fs::create_dir_all(&folder).unwrap();
    let fake = folder.join("theme.json");
    fs::write(&fake, b"broken personal theme").unwrap();
    fs::write(root.path().join("system"), b"broken system folder").unwrap();
    store.reset_appearance(false).unwrap();
    let saved = store.display_appearance().unwrap();
    assert_eq!(saved.revision(), 2);
    prefs.studio = false;
    assert_eq!(saved.preferences(), prefs);
    assert_eq!(saved.colors(), &builtin::nullkeel_dark().colors);
    assert_eq!(saved.wallpaper_info(), None);
    assert_eq!(saved.background(), Some("signal-feather.png"));
    assert!(!saved.personal_theme());
    assert_eq!(fs::read(&fake).unwrap(), b"broken personal theme");
    let changes = store.appearance_history().unwrap();
    assert!(changes[1].pinned);
    assert_eq!(serde_json::to_value(changes[0].source).unwrap(), "reset");
    let mut writer = store.lock_appearance().unwrap();
    let plan = writer.prepare_restore(1).unwrap();
    writer.apply_history(plan).unwrap();
    assert!(writer.current().preferences().studio);
    assert_eq!(writer.current().last_reset(), 2);
    writer.commit_builtin(&prefs, WallpaperEdit::Keep).unwrap();
    assert_eq!(writer.current().last_reset(), 2);
}

#[test]
fn recovery_on_a_fresh_account_leaves_a_marker_even_with_no_visual_difference() {
    let root = tempfile::tempdir().unwrap();
    let store = store(&root);
    for revision in [1, 2] {
        store.reset_appearance(false).unwrap();
        let saved = store.display_appearance().unwrap();
        assert_eq!(saved.revision(), revision);
        assert_eq!(saved.preferences(), AppearancePreferences::default());
        assert!(saved.automation_paused());
        assert_eq!(saved.last_reset(), revision);
    }
}

#[test]
fn recovery_leaves_damaged_pictures_alone_and_refuses_to_restore_them() {
    for damage in ["missing", "payload", "symlink"] {
        let root = tempfile::tempdir().unwrap();
        let store = store(&root);
        let bytes = Origin::Personal.encode(1, 1, [1; 16], &[3; 4]).unwrap();
        let external = root.path().join("unrelated");
        fs::write(&external, &bytes).unwrap();
        let (active, prefs) = store.prepare_selection("nord", None, None, None).unwrap();
        store
            .lock_appearance()
            .unwrap()
            .commit(&prefs, Some(active), WallpaperEdit::Replace(&bytes))
            .unwrap();
        let path = object(&store, "wallpaper-").unwrap();
        match damage {
            "missing" => fs::remove_file(&path).unwrap(),
            "payload" => fs::write(&path, Origin::Personal.encode(1, 1, [1; 16], &[4; 4]).unwrap()).unwrap(),
            "symlink" => {
                fs::remove_file(&path).unwrap();
                std::os::unix::fs::symlink(&external, &path).unwrap();
            }
            _ => unreachable!(),
        }
        let before = fs::read(&path).ok();
        store.reset_appearance(false).unwrap();
        assert_eq!(fs::read(&external).unwrap(), bytes);
        assert_eq!(fs::read(&path).ok(), before);
        assert_eq!(path.is_symlink(), damage == "symlink");
        let writer = store.lock_appearance().unwrap();
        assert_eq!(writer.current().revision(), 2);
        assert_eq!(writer.current().theme_id(), "nullkeel-dark");
        assert_eq!(writer.current().wallpaper_info(), None);
        assert!(writer.prepare_restore(1).is_err());
        assert!(writer.prepare_undo(2).is_err());
        assert_eq!(store.appearance_history().unwrap().len(), 2);
    }
}

#[test]
fn recovery_never_replaces_an_unverifiable_history_head() {
    for file in ["active", "record", "newer"] {
        let root = tempfile::tempdir().unwrap();
        let store = store(&root);
        store.apply_theme("nord", None, None).unwrap();
        let active = store.active_path();
        let record = object(&store, "revision-").unwrap();
        match file {
            "active" => fs::write(&active, b"invalid").unwrap(),
            "record" => fs::write(&record, b"invalid").unwrap(),
            "newer" => {
                let mut head: serde_json::Value = serde_json::from_slice(&fs::read(&active).unwrap()).unwrap();
                head["schema_version"] = 42.into();
                fs::write(&active, serde_json::to_vec(&head).unwrap()).unwrap();
            }
            _ => unreachable!(),
        }
        let before = (fs::read(&active).unwrap(), fs::read(&record).unwrap());
        assert!(store.reset_appearance(false).is_err());
        assert_eq!(before, (fs::read(active).unwrap(), fs::read(record).unwrap()));
    }
}

#[test]
fn favorites_are_private_and_track_origin_without_publishing_an_appearance() {
    let root = tempfile::tempdir().unwrap();
    let catalog = store(&root);
    let nord = catalog.get_theme("nord").unwrap();
    assert!(catalog.theme_favorites().unwrap().is_empty());
    assert!(!catalog.config_dir().exists());
    catalog.set_theme_favorite(&nord, true).unwrap();
    catalog.set_theme_favorite(&nord, true).unwrap();
    let reopened = store(&root);
    let marks = reopened.theme_favorites().unwrap();
    assert_eq!(marks.len(), 1);
    assert!(marks[0].matches(&nord));
    let folder = reopened.user_themes_dir().join("nord");
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join("theme.json"), serde_json::to_vec(&nord).unwrap()).unwrap();
    let personal = reopened.get_theme("nord").unwrap();
    assert!(!marks[0].matches(&personal));
    assert!(reopened.set_theme_favorite(&nord, false).is_err());
    reopened.set_theme_favorite(&personal, true).unwrap();
    assert_eq!(reopened.theme_favorites().unwrap().len(), 2);
    reopened.set_theme_favorite(&personal, false).unwrap();
    assert_eq!(reopened.theme_favorites().unwrap(), marks);
    let path = reopened.config_dir().join("theme-favorites.json");
    assert_eq!(path.metadata().unwrap().permissions().mode() & 0o777, 0o600);
    assert!(!fs::read_to_string(&path).unwrap().contains('/'));
    assert!(!reopened.appearance_directory().exists());
    assert!(reopened.appearance_history().unwrap().is_empty());
}

#[test]
fn unreadable_or_linked_favorites_cannot_overwrite_other_settings() {
    use std::os::unix::fs::symlink;
    let root = tempfile::tempdir().unwrap();
    let catalog = store(&root);
    let theme = catalog.get_theme("nord").unwrap();
    let path = catalog.config_dir().join("theme-favorites.json");
    fs::create_dir_all(catalog.config_dir()).unwrap();
    for value in [
        serde_json::json!([{"id":"../other","personal_theme":true}]),
        serde_json::json!(vec![serde_json::json!({"id":"nord","personal_theme":false}); 2]),
        serde_json::json!(
            (0..129)
                .map(|i| serde_json::json!({"id":format!("choice-{i}"),"personal_theme":false}))
                .collect::<Vec<_>>()
        ),
    ] {
        let bytes = serde_json::to_vec(&value).unwrap();
        fs::write(&path, &bytes).unwrap();
        assert!(catalog.theme_favorites().is_err());
        assert!(catalog.set_theme_favorite(&theme, true).is_err());
        assert_eq!(fs::read(&path).unwrap(), bytes);
    }
    fs::remove_file(&path).unwrap();
    let other = root.path().join("other");
    fs::write(&other, b"[]").unwrap();
    symlink(&other, &path).unwrap();
    assert!(catalog.theme_favorites().is_err());
    assert!(catalog.set_theme_favorite(&theme, true).is_err());
    assert_eq!(fs::read(&other).unwrap(), b"[]");
    assert!(path.is_symlink());
}
