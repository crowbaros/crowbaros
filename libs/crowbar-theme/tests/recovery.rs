// SPDX-License-Identifier: MIT
#![cfg(test)]

use crowbar_theme::{
    ActiveTheme, Theme, ThemeStore, ThemeSubscription, builtin,
    preferences::AppearancePreferences,
    store::{DesktopChange, SavedAppearance, WallpaperEdit},
    wallpaper::Origin,
};
use proptest::prelude::*;
use serde_json::json;
use std::{fs, os::unix::fs::symlink, path::PathBuf};

fn store(root: &tempfile::TempDir) -> ThemeStore {
    ThemeStore::new(root.path().join("crowbaros"), root.path().join("system"))
}

fn unreadable(store: &ThemeStore) -> PathBuf {
    store.appearance_directory().join("active.unreadable.json")
}

fn personal(byte: u8) -> Vec<u8> {
    Origin::Personal.encode(1, 1, [byte; 16], &[byte; 4]).unwrap()
}

fn assert_nullkeel(store: &ThemeStore) {
    let saved = store.display_appearance().unwrap();
    assert!(saved.shows_edition(&builtin::nullkeel_dark()));
    assert!(saved.automation_paused());
    assert_eq!(saved.wallpaper_info(), None);
    assert_eq!(saved.background(), Some("signal-feather.png"));
    let active = saved.active_without_path();
    let fallback = ActiveTheme {
        generation: active.generation,
        ..ActiveTheme::fallback()
    };
    assert_eq!(active, fallback);
}

fn publish_personal(store: &ThemeStore, theme: &Theme, picture: &[u8]) {
    let mut lock = store.lock_appearance().unwrap();
    lock.publish(DesktopChange {
        theme: Some(theme),
        wallpaper: WallpaperEdit::Personal(picture),
        preferences: None,
        ..DesktopChange::default()
    })
    .unwrap();
}

fn with_revision(revision: u64) -> Vec<u8> {
    let mut record = serde_json::to_value(SavedAppearance::default()).unwrap();
    record["revision"] = revision.into();
    record.to_string().into_bytes()
}

fn junk() -> impl Strategy<Value = Vec<u8>> {
    let future = (6..200_u32, any::<u64>(), any::<bool>()).prop_map(|(version, revision, reduced)| {
        json!({
            "schema_version": version,
            "revision": revision,
            "desktop": {"preferences": {"reduced_motion": reduced}, "scene": [1, 2]},
        })
        .to_string()
        .into_bytes()
    });
    prop_oneof![
        proptest::collection::vec(any::<u8>(), 0..200),
        future,
        (1_u64 << 53..=u64::MAX).prop_map(with_revision),
        Just(b"{\"schema_version\":5,\"revision\":\"many\"}".to_vec()),
        Just(b"[[[[".to_vec()),
        Just(vec![b' '; 300 * 1024]),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    #[test]
    fn a_reset_recovers_from_any_file_and_keeps_it(files in proptest::collection::vec(junk(), 1..6)) {
        let root = tempfile::tempdir().unwrap();
        let store = store(&root);
        store.apply_theme("nord", None).unwrap();
        let mut watcher = ThemeSubscription::new(store.clone()).unwrap();
        for bytes in files {
            fs::write(store.active_path(), &bytes).unwrap();
            prop_assert!(store.saved_appearance().is_err());
            prop_assert_eq!(store.load_active(), ActiveTheme::fallback());
            prop_assert!(store.lock_appearance().is_err());
            prop_assert_eq!(&fs::read(store.active_path()).unwrap(), &bytes);
            let loose: Option<serde_json::Value> = serde_json::from_slice(&bytes).ok();
            let field = |pointer| loose.as_ref().and_then(|value| value.pointer(pointer));
            let mut lock = store.reset_appearance(false).unwrap();
            prop_assert!(!lock.current().can_undo());
            let reduced = field("/desktop/preferences/reduced_motion").and_then(serde_json::Value::as_bool);
            prop_assert_eq!(lock.current().preferences().reduced_motion, reduced.unwrap_or(true));
            if let Some(revision) = field("/revision").and_then(serde_json::Value::as_u64).filter(|n| *n < (1 << 53) - 1) {
                prop_assert_eq!(lock.current().revision(), revision + 1);
            }
            assert_nullkeel(&store);
            prop_assert_eq!(fs::read(unreadable(&store)).unwrap(), bytes);
            lock.save_preferences(|choices| choices.reduced_motion = !choices.reduced_motion).unwrap();
        }
        watcher.drain().unwrap();
        prop_assert_eq!(watcher.revision(), Some(store.display_appearance().unwrap().revision()));
    }
}

#[test]
fn a_file_with_no_revision_left_still_reaches_programs_that_are_running() {
    let root = tempfile::tempdir().unwrap();
    let store = store(&root);
    store.apply_theme("nullkeel-light", None).unwrap();
    store.apply_theme("nord", None).unwrap();
    store.apply_theme("warm-paper", None).unwrap();
    let mut running = ThemeSubscription::new(store.clone()).unwrap();
    fs::write(store.active_path(), b"").unwrap();
    assert_eq!(running.drain().unwrap(), Some(ActiveTheme::fallback()));
    store.reset_appearance(false).unwrap();
    store.apply_theme("nord", None).unwrap();
    assert_eq!(running.drain().unwrap().unwrap().theme_id, "nord");
}

#[test]
fn a_reset_replaces_a_link_a_folder_or_nothing_without_following_it() {
    for fault in ["symlink", "folder", "missing", "hard link"] {
        let root = tempfile::tempdir().unwrap();
        let store = store(&root);
        publish_personal(&store, &builtin::nord(), &personal(3));
        let active = store.active_path();
        let outside = root.path().join("outside");
        fs::write(&outside, b"theirs").unwrap();
        fs::remove_file(&active).unwrap();
        match fault {
            "symlink" => symlink(&outside, &active).unwrap(),
            "folder" => fs::create_dir(&active).unwrap(),
            "hard link" => fs::hard_link(&outside, &active).unwrap(),
            _ => (),
        }
        assert!(store.saved_appearance().is_err(), "{fault}");
        store.reset_appearance(false).unwrap();
        assert_nullkeel(&store);
        assert_eq!(fs::read(&outside).unwrap(), b"theirs");
        assert!(active.symlink_metadata().unwrap().is_file());
        assert_eq!(
            unreadable(&store).symlink_metadata().is_ok(),
            fault != "missing",
            "{fault}"
        );
    }
}

#[test]
fn every_reset_works_whatever_an_earlier_one_kept() {
    let root = tempfile::tempdir().unwrap();
    let store = store(&root);
    publish_personal(&store, &builtin::nord(), &personal(3));
    let active = store.active_path();
    for folder in [true, false, true, true, false, false] {
        fs::remove_file(&active).unwrap();
        if folder {
            fs::create_dir(&active).unwrap();
            fs::write(active.join("note"), b"theirs").unwrap();
        } else {
            fs::write(&active, b"{broken").unwrap();
        }
        store.reset_appearance(false).unwrap();
        assert_nullkeel(&store);
        assert!(active.symlink_metadata().unwrap().is_file());
        assert_eq!(unreadable(&store).is_dir(), folder);
    }
    let notes = fs::read_dir(store.appearance_directory())
        .unwrap()
        .filter(|entry| entry.as_ref().unwrap().path().join("note").exists())
        .count();
    assert_eq!(notes, 3);
}

#[test]
fn a_second_reset_still_offers_the_persons_own_desktop() {
    let root = tempfile::tempdir().unwrap();
    let store = store(&root);
    let picture = personal(3);
    publish_personal(&store, &builtin::nord(), &picture);
    for revision in 2..5 {
        store.reset_appearance(false).unwrap();
        assert_nullkeel(&store);
        let saved = store.display_appearance().unwrap();
        assert_eq!((saved.revision(), saved.last_reset()), (revision, revision));
    }
    let mut lock = store.lock_appearance().unwrap();
    lock.undo().unwrap();
    assert_eq!(lock.current().theme_id(), "nord");
    assert_eq!(lock.current().wallpaper_bytes(&store).unwrap(), Some(picture));
    drop(lock);
    fs::write(store.active_path(), b"broken").unwrap();
    for _ in 0..2 {
        assert!(!store.reset_appearance(false).unwrap().current().can_undo());
    }
}

#[test]
fn the_last_revision_there_is_can_still_be_reset() {
    let root = tempfile::tempdir().unwrap();
    let store = store(&root);
    store.apply_theme("nord", None).unwrap();
    fs::write(store.active_path(), with_revision((1 << 53) - 1)).unwrap();
    assert!(store.saved_appearance().is_ok());
    assert!(store.apply_theme("nord", None).is_err());
    store.reset_appearance(false).unwrap();
    assert_nullkeel(&store);
    store.apply_theme("nord", None).unwrap();
}

#[test]
fn a_reset_interrupted_before_the_new_record_leaves_a_readable_desktop_and_can_run_again() {
    let root = tempfile::tempdir().unwrap();
    let store = store(&root);
    store.apply_theme("nord", None).unwrap();
    fs::write(store.active_path(), b"broken").unwrap();
    fs::rename(store.active_path(), unreadable(&store)).unwrap();
    assert_eq!(store.load_active(), ActiveTheme::fallback());
    assert!(store.lock_appearance().is_err());
    store.reset_appearance(false).unwrap();
    assert_nullkeel(&store);
    assert_eq!(fs::read(unreadable(&store)).unwrap(), b"broken");
}

#[test]
fn a_reset_keeps_motion_and_ignores_a_broken_catalog() {
    let root = tempfile::tempdir().unwrap();
    let store = store(&root);
    store
        .lock_appearance()
        .unwrap()
        .save_preferences(|choices| {
            choices.reduced_motion = false;
            choices.cursor.size = 48.try_into().unwrap();
        })
        .unwrap();
    let folder = store.user_themes_dir().join("nullkeel-dark");
    fs::create_dir_all(&folder).unwrap();
    let fake = folder.join("theme.json");
    fs::write(&fake, b"broken personal theme").unwrap();
    fs::write(root.path().join("system"), b"broken system folder").unwrap();
    store.reset_appearance(false).unwrap();
    assert_nullkeel(&store);
    let saved = store.display_appearance().unwrap();
    assert_eq!(
        *saved.preferences(),
        AppearancePreferences {
            reduced_motion: false,
            ..Default::default()
        }
    );
    assert_eq!(saved.revision(), 2);
    assert_eq!(fs::read(&fake).unwrap(), b"broken personal theme");
    let mut lock = store.lock_appearance().unwrap();
    lock.undo().unwrap();
    assert_eq!(lock.current().last_reset(), 2);
    assert_eq!(lock.current().preferences().cursor.size.pixels(), 48);
}

#[test]
fn a_reset_on_a_fresh_account_leaves_a_marker_even_with_no_visual_difference() {
    let root = tempfile::tempdir().unwrap();
    let store = store(&root);
    for revision in [1, 2] {
        store.reset_appearance(false).unwrap();
        assert_nullkeel(&store);
        let saved = store.display_appearance().unwrap();
        assert_eq!((saved.revision(), saved.last_reset()), (revision, revision));
    }
}

#[test]
fn a_reset_leaves_a_damaged_picture_alone_and_undo_brings_back_the_rest() {
    for damage in ["missing", "header", "symlink"] {
        let root = tempfile::tempdir().unwrap();
        let store = store(&root);
        let bytes = personal(3);
        let external = root.path().join("unrelated");
        fs::write(&external, &bytes).unwrap();
        store
            .lock_appearance()
            .unwrap()
            .publish(DesktopChange {
                theme: Some(&builtin::nord()),
                wallpaper: WallpaperEdit::Personal(&bytes),
                preferences: None,
                ..DesktopChange::default()
            })
            .unwrap();
        let path = fs::read_dir(store.appearance_directory())
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .find(|path| path.extension().is_some_and(|ext| ext == "rgba"))
            .unwrap();
        fs::remove_file(&path).unwrap();
        match damage {
            "header" => fs::write(&path, b"damaged").unwrap(),
            "symlink" => symlink(&external, &path).unwrap(),
            _ => (),
        }
        let before = fs::read(&path).ok();
        assert!(store.lock_appearance().is_err(), "{damage}");
        let mut lock = store.reset_appearance(false).unwrap();
        assert_nullkeel(&store);
        assert_eq!(fs::read(&path).ok(), before);
        assert_eq!(path.is_symlink(), damage == "symlink");
        assert_eq!(fs::read(&external).unwrap(), bytes);
        lock.undo().unwrap();
        assert_eq!(lock.current().theme_id(), "nord");
        assert_eq!(lock.current().wallpaper_info(), None);
    }
}

#[test]
fn a_record_older_than_this_version_counts_as_nothing_saved() {
    let old = br#"{"schema_version":2,"revision":7,"record":"0000"}"#;
    for reset in [false, true] {
        let root = tempfile::tempdir().unwrap();
        let store = store(&root);
        fs::create_dir_all(store.appearance_directory()).unwrap();
        fs::write(store.active_path(), old).unwrap();
        assert_eq!(store.saved_appearance().unwrap(), None);
        let mut lock = store.lock_appearance().unwrap();
        assert_eq!(lock.current(), &SavedAppearance::default());
        assert!(lock.undo().is_err());
        assert!(!lock.publish(DesktopChange::default()).unwrap());
        assert_eq!(fs::read(store.active_path()).unwrap(), old);
        drop(lock);
        if reset {
            store.reset_appearance(false).unwrap();
            assert_nullkeel(&store);
        } else {
            publish_personal(&store, &builtin::nord(), &personal(3));
        }
        let saved = store.saved_appearance().unwrap().unwrap();
        assert_eq!((saved.revision(), saved.can_undo()), (1, !reset));
        assert!(!unreadable(&store).exists());
    }
}
