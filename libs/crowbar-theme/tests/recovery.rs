// SPDX-License-Identifier: MIT
#![cfg(test)]

use crowbar_theme::{
    ActiveTheme, ThemeStore, ThemeSubscription, builtin,
    preferences::AppearancePreferences,
    store::{DesktopChange, WallpaperEdit},
    wallpaper::Origin,
};
use proptest::prelude::*;
use serde_json::json;
use std::{collections::BTreeSet, fs, os::unix::fs::symlink, path::Path};

fn store(root: &tempfile::TempDir) -> ThemeStore {
    ThemeStore::new(root.path().join("crowbaros"), root.path().join("system"))
}

fn unreadable(dir: &Path) -> BTreeSet<Vec<u8>> {
    fs::read_dir(dir)
        .unwrap()
        .map(Result::unwrap)
        .filter(|entry| entry.file_name().to_str().unwrap().starts_with("active.unreadable"))
        .map(|entry| fs::read(entry.path()).unwrap())
        .collect()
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

fn junk() -> impl Strategy<Value = Vec<u8>> {
    let future = (4..200_u32, any::<u64>(), any::<bool>()).prop_map(|(version, revision, reduced)| {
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
        Just(b"{\"schema_version\":3,\"revision\":\"many\"}".to_vec()),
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
        let mut kept = Vec::new();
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
            if let Some(revision) = field("/revision").and_then(serde_json::Value::as_u64).filter(|n| *n < 1 << 53) {
                prop_assert_eq!(lock.current().revision(), revision + 1);
            }
            assert_nullkeel(&store);
            kept.push(bytes);
            let aside = unreadable(&store.appearance_directory());
            prop_assert!(aside.len() <= 3);
            prop_assert!(aside.contains(kept.last().unwrap()));
            prop_assert!(aside.contains(&kept[0]));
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
        let picture = personal(3);
        let mut lock = store.lock_appearance().unwrap();
        lock.publish(DesktopChange {
            wallpaper: WallpaperEdit::Personal(&picture),
            ..Default::default()
        })
        .unwrap();
        drop(lock);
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
        let aside = store.appearance_directory().join("active.unreadable.json");
        assert_eq!(aside.symlink_metadata().is_ok(), fault != "missing", "{fault}");
        let folder = store
            .appearance_directory()
            .join(crowbar_theme::store::EARLIER_DIRECTORY);
        let pictures: Vec<_> = fs::read_dir(folder).unwrap().map(Result::unwrap).collect();
        assert_eq!(pictures.len(), 1);
        assert_eq!(fs::read(pictures[0].path()).unwrap(), picture);
    }
}

#[test]
fn a_reset_works_even_where_the_earlier_files_have_no_place_to_go() {
    let root = tempfile::tempdir().unwrap();
    let store = store(&root);
    let bytes = personal(3);
    store
        .lock_appearance()
        .unwrap()
        .publish(DesktopChange {
            wallpaper: WallpaperEdit::Personal(&bytes),
            ..Default::default()
        })
        .unwrap();
    let place = store
        .appearance_directory()
        .join(crowbar_theme::store::EARLIER_DIRECTORY);
    fs::write(&place, b"mine").unwrap();
    fs::write(store.active_path(), b"broken").unwrap();
    store.reset_appearance(false).unwrap();
    assert_nullkeel(&store);
    assert_eq!(fs::read(place).unwrap(), b"mine");
}

#[test]
fn a_reset_interrupted_before_the_new_record_leaves_a_readable_desktop_and_can_run_again() {
    let root = tempfile::tempdir().unwrap();
    let store = store(&root);
    store.apply_theme("nord", None).unwrap();
    let dir = store.appearance_directory();
    fs::write(store.active_path(), b"broken").unwrap();
    fs::rename(store.active_path(), dir.join("active.unreadable.json")).unwrap();
    assert_eq!(store.load_active(), ActiveTheme::fallback());
    assert!(store.lock_appearance().is_err());
    store.reset_appearance(false).unwrap();
    assert_nullkeel(&store);
    assert_eq!(fs::read(dir.join("active.unreadable.json")).unwrap(), b"broken");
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
