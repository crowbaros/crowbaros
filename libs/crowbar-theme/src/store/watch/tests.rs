// SPDX-License-Identifier: MIT

use super::*;
use crate::{ThemeColors, builtin, store::WallpaperEdit};
use std::fs;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::Duration;

const DEADLINE: Duration = Duration::from_secs(3);

fn temp_store() -> (tempfile::TempDir, ThemeStore) {
    let root = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(root.path().join("xdg/crowbaros"), root.path().join("system"));
    (root, store)
}

#[test]
fn changes_before_delivery_coalesce_to_the_newest_revision_and_survive_restart() {
    let (_root, store) = temp_store();
    let subscription = ThemeSubscription::new(store.clone()).unwrap();
    assert_eq!(subscription.revision(), Some(0));
    assert!(!store.config_dir().exists());
    for id in ["tokyo-night", "nord", "warm-paper"] {
        store.apply_theme(id, None, None).unwrap();
    }
    let (tx, rx) = mpsc::channel();
    let watch = subscription.spawn_with(move |theme| tx.send(theme).is_ok()).unwrap();
    assert_eq!(rx.recv_timeout(DEADLINE).unwrap().theme_id, "warm-paper");
    assert_eq!(
        rx.recv_timeout(Duration::from_millis(160)),
        Err(RecvTimeoutError::Timeout)
    );
    drop(watch);
    assert_eq!(rx.recv_timeout(DEADLINE), Err(RecvTimeoutError::Disconnected));
    let mut restarted = ThemeSubscription::new(store.clone()).unwrap();
    assert_eq!(restarted.revision(), Some(3));
    assert_eq!(restarted.current(), store.load_active());
    assert!(restarted.drain().unwrap().is_none());
}

#[test]
fn reduced_motion_only_saves_advance_the_revision_without_a_palette_generation() {
    let (_root, store) = temp_store();
    store.apply_theme("nord", None, None).unwrap();
    let mut watcher = ThemeSubscription::new(store.clone()).unwrap();
    let before = watcher.current();
    let mut lock = store.lock_appearance().unwrap();
    let mut prefs = lock.current().preferences();
    prefs.reduced_motion = !prefs.reduced_motion;
    lock.commit(&prefs, None, WallpaperEdit::Keep).unwrap();
    assert_eq!(watcher.drain().unwrap(), Some(before));
    assert_eq!(watcher.revision(), Some(2));
    assert!(watcher.drain().unwrap().is_none());
}

#[test]
fn a_personal_override_with_the_same_id_survives_studio_mode() {
    let (_root, store) = temp_store();
    store.apply_theme("nullkeel-dark", None, Some(true)).unwrap();
    let mut watcher = ThemeSubscription::new(store.clone()).unwrap();
    let mut theme = builtin::nullkeel_dark();
    theme.colors.accent = 0xffcc11;
    let dir = store.user_themes_dir().join(&theme.id);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("theme.json"), serde_json::to_vec(&theme).unwrap()).unwrap();
    assert!(watcher.drain().unwrap().is_none());
    store.apply_theme(&theme.id, None, Some(true)).unwrap();
    let masked = watcher.drain().unwrap().unwrap();
    assert_eq!(masked.colors, ThemeColors::studio_neutral());
    let choice = watcher.saved.as_ref().unwrap();
    assert!(choice.personal_theme());
    assert_eq!(choice.colors(), &theme.colors);
    store.apply_theme(&theme.id, None, Some(false)).unwrap();
    assert_eq!(watcher.drain().unwrap().unwrap().colors, theme.colors);
}

#[test]
fn damage_and_repair_of_the_same_revision_each_reach_the_display_once() {
    let (_root, store) = temp_store();
    store.apply_theme("nord", None, None).unwrap();
    let head = store.active_path();
    let old = fs::read(&head).unwrap();
    let saved = store.apply_theme("warm-paper", None, None).unwrap();
    let mut watcher = ThemeSubscription::new(store.clone()).unwrap();
    let original = fs::read(&head).unwrap();
    fs::write(&head, "broken").unwrap();
    assert_eq!(watcher.drain().unwrap(), Some(ActiveTheme::fallback()));
    assert_eq!(watcher.revision(), None);
    fs::write(&head, "broken").unwrap();
    assert!(watcher.drain().unwrap().is_none());
    fs::write(&head, old).unwrap();
    assert!(
        watcher.drain().unwrap().is_none(),
        "damage must not make an older revision current"
    );
    fs::write(&head, original).unwrap();
    assert_eq!(watcher.drain().unwrap(), Some(saved));
    assert_eq!(watcher.revision(), Some(2));
}

#[test]
fn overflow_during_first_publication_rereads_and_rearms_the_active_reference() {
    let (root, store) = temp_store();
    let mut watcher = ThemeSubscription::new(store.clone()).unwrap();
    let limit: usize = fs::read_to_string("/proc/sys/fs/inotify/max_queued_events")
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    for index in 0..=limit {
        fs::File::create(root.path().join(format!("noise-{index}"))).unwrap();
    }
    store.apply_theme("nord", None, None).unwrap();
    assert_eq!(watcher.drain().unwrap().unwrap().theme_id, "nord");
    store.apply_theme("tokyo-night", None, None).unwrap();
    assert_eq!(watcher.drain().unwrap().unwrap().theme_id, "tokyo-night");
    assert!(watcher.drain().unwrap().is_none());
}

#[test]
fn catalog_watches_follow_manifests_and_art_including_new_and_replaced_bundles() {
    let (_root, store) = temp_store();
    let mut watcher = ThemeWatcher::with_catalog(store.clone()).unwrap();
    assert!(!watcher.drain_changed().unwrap());
    for root in catalog_roots(&store) {
        let bundle = root.dir.join("fixture");
        let manifest = bundle.join(root.entries[0]);
        fs::create_dir_all(&bundle).unwrap();
        assert!(watcher.drain_changed().unwrap());
        fs::write(&manifest, "first").unwrap();
        assert!(watcher.drain_changed().unwrap());
        fs::write(&manifest, "second").unwrap();
        assert!(watcher.drain_changed().unwrap());
        for art in root.artwork {
            let pictures = bundle.join(art);
            fs::create_dir_all(&pictures).unwrap();
            assert!(watcher.drain_changed().unwrap());
            fs::write(pictures.join("one.png"), "pixels").unwrap();
            assert!(watcher.drain_changed().unwrap());
        }
        let moved = root.dir.join(".moved");
        fs::rename(&bundle, &moved).unwrap();
        fs::create_dir(&bundle).unwrap();
        assert!(watcher.drain_changed().unwrap());
        fs::write(moved.join(root.entries[0]), "ignored").unwrap();
        assert!(!watcher.drain_changed().unwrap());
        fs::write(&manifest, "replacement").unwrap();
        assert!(watcher.drain_changed().unwrap());
        fs::rename(&manifest, bundle.join("other.json")).unwrap();
        assert!(watcher.drain_changed().unwrap());
        assert!(!watcher.drain_changed().unwrap());
    }
}

#[test]
fn a_release_follows_its_index_and_each_art_folder_through_source_replacement() {
    let (_root, store) = temp_store();
    let bundle = store.releases_dir().join("fixture");
    let source = bundle.join("source");
    for folder in ["source/wallpapers", "source/backgrounds", "resolved"] {
        fs::create_dir_all(bundle.join(folder)).unwrap();
    }
    let mut watcher = ThemeWatcher::with_catalog(store).unwrap();
    for path in [
        "release.json",
        "selection.json",
        "source/wallpapers/one.png",
        "source/backgrounds/two.png",
        "resolved/three.png",
    ] {
        fs::write(bundle.join(path), "first").unwrap();
        assert!(watcher.drain_changed().unwrap(), "{path}");
    }
    let old = bundle.join("retired");
    fs::rename(&source, &old).unwrap();
    assert!(watcher.drain_changed().unwrap());
    fs::write(old.join("wallpapers/one.png"), "ignored").unwrap();
    assert!(!watcher.drain_changed().unwrap());
    fs::create_dir_all(source.join("wallpapers")).unwrap();
    assert!(watcher.drain_changed().unwrap());
    fs::write(source.join("wallpapers/one.png"), "second").unwrap();
    assert!(watcher.drain_changed().unwrap());
}

#[test]
fn an_unreadable_optional_catalog_cannot_silence_saved_appearance_changes() {
    let (_root, store) = temp_store();
    fs::create_dir_all(store.config_dir()).unwrap();
    let catalog = store.user_themes_dir();
    fs::write(&catalog, "not a directory").unwrap();
    let mut watcher = ThemeWatcher::with_catalog(store.clone()).unwrap();
    store.apply_theme("nord", None, None).unwrap();
    assert!(watcher.drain_changed().unwrap());
    assert!(watcher.observe(&store.display_appearance().unwrap()));
    fs::remove_file(&catalog).unwrap();
    let bundle = catalog.join("fixture");
    fs::create_dir_all(&bundle).unwrap();
    assert!(watcher.drain_changed().unwrap());
    fs::write(bundle.join("theme.json"), "repaired").unwrap();
    assert!(watcher.drain_changed().unwrap());
    fs::remove_dir_all(&catalog).unwrap();
    fs::write(&catalog, "broken again").unwrap();
    store.apply_theme("warm-paper", None, None).unwrap();
    assert!(watcher.drain_changed().unwrap());
    assert_eq!(store.display_appearance().unwrap().revision(), 2);
    assert!(!watcher.drain_changed().unwrap());
}

#[test]
fn a_refused_attempt_followed_by_a_complete_placement_keeps_delivering_saves() {
    let (_root, store) = temp_store();
    let mut subscription = ThemeSubscription::new(store.clone()).unwrap();
    let prior = Unplaced {
        path: store.appearance_directory(),
        error: io::ErrorKind::NotFound.into(),
    };
    check_placement(&subscription.watcher.files, vec![prior], &store).unwrap();
    store.apply_theme("nord", None, None).unwrap();
    assert_eq!(subscription.drain().unwrap().unwrap().theme_id, "nord");
    store.apply_theme("warm-paper", None, None).unwrap();
    assert_eq!(subscription.drain().unwrap().unwrap().theme_id, "warm-paper");
}

#[test]
fn an_interrupted_subscription_recovers_after_the_directory_is_readable_again() {
    use std::os::unix::fs::DirBuilderExt;

    let (root, store) = temp_store();
    store.apply_theme("nord", None, None).unwrap();
    let subscription = ThemeSubscription::new(store.clone()).unwrap();
    let original = root.path().join("original");
    let directory = store.appearance_directory();
    fs::rename(&directory, &original).unwrap();
    fs::DirBuilder::new().mode(0o000).create(&directory).unwrap();
    if fs::read_dir(&directory).is_ok() {
        return;
    }
    let (tx, rx) = mpsc::channel();
    let _handle = subscription.spawn_with(move |theme| tx.send(theme).is_ok()).unwrap();
    assert_eq!(
        rx.recv_timeout(Duration::from_millis(180)),
        Err(RecvTimeoutError::Timeout)
    );
    fs::rename(&original, &directory).unwrap();
    store.apply_theme("warm-paper", None, None).unwrap();
    assert_eq!(rx.recv_timeout(DEADLINE).unwrap().theme_id, "warm-paper");
    store.apply_theme("tokyo-night", None, None).unwrap();
    assert_eq!(rx.recv_timeout(DEADLINE).unwrap().theme_id, "tokyo-night");
}

#[test]
fn a_visible_entry_gets_a_watch_before_unused_catalog_folders() {
    let (_root, store) = temp_store();
    let catalog = store.user_themes_dir();
    for i in 0..CATALOG_LIMIT + 2 {
        fs::create_dir_all(catalog.join(format!("fixture-{i:03}"))).unwrap();
    }
    let mut theme = builtin::nord();
    theme.id = "zz-visible".into();
    theme.name = "A visible design".into();
    let visible = catalog.join(&theme.id);
    fs::create_dir(&visible).unwrap();
    let path = visible.join("theme.json");
    fs::write(&path, serde_json::to_vec(&theme).unwrap()).unwrap();
    assert!(
        store
            .list_themes()
            .iter()
            .take(CATALOG_LIMIT)
            .any(|entry| entry.id == theme.id)
    );
    let mut watcher = ThemeWatcher::with_catalog(store.clone()).unwrap();
    theme.name = "Edited design".into();
    fs::write(&path, serde_json::to_vec(&theme).unwrap()).unwrap();
    assert!(watcher.drain_changed().unwrap());
    assert!(!watcher.drain_changed().unwrap());
}

#[test]
fn the_launcher_serves_only_the_configuration_under_the_accounts_recorded_home() {
    use nix::unistd::{Uid, User};
    let (_root, other) = temp_store();
    assert!(!other.uses_account_config());
    if let Some(account) = User::from_uid(Uid::effective()).unwrap() {
        let config = crowbar_fs::person_config_dir(&account.dir);
        let account_store = ThemeStore::new(config, other.system_dir().to_owned());
        assert!(account_store.uses_account_config());
    }
}

#[test]
fn only_the_selected_edition_is_visible_and_its_artwork_is_watched() {
    use crate::store::releases::{INDEX, Release, ReleaseRef, SELECTION, Selection, VERSIONS};
    let (_root, store) = temp_store();
    let dir = store.releases_dir().join("fixture");
    let mut theme = store.get_theme("nord").unwrap();
    theme.id = "fixture".to_owned();
    theme.builtin = false;
    theme.root_dir = None;
    theme.backgrounds = vec!["sea.png".to_owned()];
    let mut release = Release {
        family: theme.id.clone(),
        version: Some("1.0.0".into()),
        sha256: "a".repeat(64),
        content_sha256: "b".repeat(64),
        remote: None,
        parents: Vec::new(),
        default_variant: "dark".into(),
        variants: [("dark".into(), theme)].into(),
    };
    let write = |folder: &Path, value: &Release| {
        fs::create_dir_all(folder.join("source/wallpapers")).unwrap();
        fs::write(folder.join(INDEX), value.index("fixture").unwrap()).unwrap();
        fs::write(
            folder.join("source/wallpapers/sea.png"),
            value.version.as_ref().unwrap(),
        )
        .unwrap();
    };
    write(&dir, &release);
    let old = store.installation("fixture").unwrap();
    let shown = store.get_theme("fixture").unwrap();
    let reference = |edition: &Release, original| ReleaseRef {
        original,
        index: edition.index_digest("fixture").unwrap(),
        files: "c".repeat(64),
        wallpapers: [ReleaseRef::wallpaper_digest("sea.png", &[0xdd; 32])].into(),
    };
    release.version = Some("2.0.0".into());
    let next = reference(&release, false);
    let folder = dir.join(VERSIONS).join(&next.index);
    write(&folder, &release);
    assert_eq!(store.installation("fixture").unwrap(), old);
    let writer = store.lock_appearance().unwrap();
    let mut watcher = ThemeWatcher::with_catalog(store.clone()).unwrap();
    let selection = Selection {
        generation: 1,
        current: Some(next),
        previous: Some(reference(&old.release, true)),
        ..Selection::default()
    };
    selection.publish(&writer, "fixture", &old).unwrap();
    assert!(watcher.drain_changed().unwrap());
    assert_eq!(store.installation("fixture").unwrap().release, release);
    let latest = store.get_theme("fixture").unwrap();
    for (design, value) in [(&shown, "1.0.0"), (&latest, "2.0.0")] {
        assert_eq!(
            fs::read_to_string(store.resolve_background_path(design, None).unwrap()).unwrap(),
            value
        );
    }
    assert!(selection.publish(&writer, "fixture", &old).is_err());
    fs::write(folder.join("source/wallpapers/sea.png"), "replacement").unwrap();
    assert!(watcher.drain_changed().unwrap());
    assert!(!watcher.drain_changed().unwrap());
    let file = dir.join(SELECTION);
    let good = fs::read(&file).unwrap();
    for bad in ["null", "{}", "[]", "{\"generation\":0}"] {
        fs::write(&file, bad).unwrap();
        assert!(store.get_theme("fixture").is_none());
    }
    fs::write(&file, good).unwrap();
    fs::write(folder.join(INDEX), old.release.index("fixture").unwrap()).unwrap();
    assert!(store.installation("fixture").is_none());
    assert!(store.saved_appearance().unwrap().is_none());
}
