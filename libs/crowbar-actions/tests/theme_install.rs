// SPDX-License-Identifier: MIT

use crowbar_actions::{
    ErrorKind,
    appearance::{
        AppearancePaths, get,
        install::{ThemeInstallArgs, ThemeUpdateArgs, install, update},
    },
};
use crowbar_theme::ThemeWatcher;
use serde_json::Value;
use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};

#[cfg(test)]
fn family(root: &Path) -> ThemeInstallArgs {
    let mut data: Value = serde_json::from_str(include_str!(
        "../../crowbar-theme/tests/fixtures/theme-v2/valid/harbor/theme.json"
    ))
    .unwrap();
    data["variants"]["day"] = data["variants"]["dark"].clone();
    let folder = root.join("author");
    fs::create_dir(&folder).unwrap();
    fs::write(folder.join("theme.json"), serde_json::to_vec(&data).unwrap()).unwrap();
    ThemeInstallArgs {
        source: folder.to_str().unwrap().to_owned(),
        alias: None,
        sha256: None,
        review: false,
    }
}

fn prepared(root: &Path, count: usize) -> Vec<PathBuf> {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let folders: Vec<_> = root
            .read_dir()
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.file_name().as_encoded_bytes().starts_with(b".release-"))
            .map(|e| e.path())
            .filter(|dir| dir.join("release.json").is_file() && dir.join("source/theme.json").is_file())
            .collect();
        if folders.len() == count {
            return folders;
        }
        assert!(Instant::now() < deadline, "waiting for {count} staged releases");
        thread::sleep(Duration::from_millis(2));
    }
}

#[test]
fn only_a_complete_family_reaches_catalog_subscribers_when_two_installs_claim_the_same_variant() {
    let temp = tempfile::tempdir().unwrap();
    let paths = AppearancePaths::in_dir(temp.path().join("config"), temp.path().join("system"));
    let store = paths.theme_store();
    let args = family(temp.path());
    let before = get(&paths).unwrap();
    let writer = store.lock_appearance().unwrap();
    let mut catalog = ThemeWatcher::with_catalog(store.clone()).unwrap();
    let mut desktop = ThemeWatcher::new(&store).unwrap();
    let second = ThemeInstallArgs {
        alias: Some("harbor-day".into()),
        source: args.source.clone(),
        sha256: None,
        review: false,
    };
    let accepted = thread::scope(|scope| {
        let workers = [&args, &second].map(|input| scope.spawn(|| install(&paths, input, None, &|| false)));
        prepared(&store.releases_dir(), 2);
        catalog.drain_changed().unwrap();
        assert!(store.installed_releases().is_empty());
        assert!(store.get_theme("harbor-day").is_none());
        drop(writer);
        let results = workers.map(|w| w.join().unwrap());
        assert_eq!(results.iter().filter(|v| v.is_ok()).count(), 1);
        assert_eq!(
            results.iter().find_map(|r| r.as_ref().err()).unwrap().kind,
            ErrorKind::Conflict
        );
        results.into_iter().find_map(Result::ok).unwrap()
    });
    assert!(catalog.drain_changed().unwrap());
    assert!(!desktop.drain_changed().unwrap());
    assert_eq!(store.installed_releases().len(), 1);
    assert_eq!(store.releases_dir().read_dir().unwrap().count(), 1);
    for id in accepted.variants.values() {
        assert_eq!(
            store.get_theme(id).unwrap().root_dir,
            Some(store.releases_dir().join(&accepted.id))
        );
    }
    assert_eq!(get(&paths).unwrap(), before);
    assert!(store.saved_appearance().unwrap().is_none());
}

#[test]
fn staged_bytes_permissions_and_directory_contents_are_checked_before_publication() {
    let temp = tempfile::tempdir().unwrap();
    let paths = AppearancePaths::in_dir(temp.path().join("config"), temp.path().join("system"));
    let store = paths.theme_store();
    let args = family(temp.path());
    let before = store.list_themes();
    let catalog = store.releases_dir();
    for change in [
        "index",
        "source",
        "extra",
        "symlink",
        "hardlink",
        "mode",
        "cancel",
        "collision",
        "directory",
        "root",
    ] {
        let writer = store.lock_appearance().unwrap();
        let result = thread::scope(|scope| {
            let worker = scope.spawn(|| install(&paths, &args, None, &|| change == "cancel"));
            let stage = prepared(&catalog, 1).pop().unwrap();
            let source = stage.join("source/theme.json");
            match change {
                "index" | "source" => {
                    let path = if change == "index" {
                        stage.join("release.json")
                    } else {
                        source
                    };
                    let mut data = fs::read(&path).unwrap();
                    data[1] ^= 1;
                    fs::write(path, data).unwrap();
                }
                "extra" => fs::write(stage.join("extra"), b"data").unwrap(),
                "symlink" => {
                    fs::remove_file(&source).unwrap();
                    symlink(Path::new(&args.source).join("theme.json"), source).unwrap();
                }
                "hardlink" => fs::hard_link(source, temp.path().join("other")).unwrap(),
                "mode" => fs::set_permissions(source, fs::Permissions::from_mode(0o700)).unwrap(),
                "directory" => fs::set_permissions(stage.join("source"), fs::Permissions::from_mode(0o755)).unwrap(),
                "root" => fs::set_permissions(stage, fs::Permissions::from_mode(0o755)).unwrap(),
                "collision" => fs::create_dir_all(store.user_themes_dir().join("harbor-day")).unwrap(),
                "cancel" => (),
                _ => unreachable!(),
            }
            assert_eq!(store.list_themes(), before);
            drop(writer);
            worker.join().unwrap()
        });
        assert_eq!(result.expect_err(change).kind, ErrorKind::Conflict, "{change}");
        if change == "collision" {
            fs::remove_dir(store.user_themes_dir().join("harbor-day")).unwrap();
        }
        assert_eq!(store.list_themes(), before);
        assert_eq!(catalog.read_dir().unwrap().count(), 0);
        assert!(store.saved_appearance().unwrap().is_none());
    }
}

#[test]
fn an_install_waiting_for_the_writer_must_still_have_its_reviewed_parent() {
    let temp = tempfile::tempdir().unwrap();
    let paths = AppearancePaths::in_dir(temp.path().join("config"), temp.path().join("system"));
    let store = paths.theme_store();
    let parent = family(temp.path());
    install(&paths, &parent, None, &|| false).unwrap();
    let child = temp.path().join("derived");
    fs::create_dir(&child).unwrap();
    fs::write(
        child.join("theme.json"),
        include_bytes!("../../crowbar-theme/tests/fixtures/theme-v2/valid/harbor-amber/theme.json"),
    )
    .unwrap();
    let args = ThemeInstallArgs {
        source: child.to_str().unwrap().into(),
        ..parent
    };
    let writer = store.lock_appearance().unwrap();
    let releases = store.releases_dir();
    let result = thread::scope(|scope| {
        let worker = scope.spawn(|| install(&paths, &args, None, &|| false));
        prepared(&releases, 1);
        fs::rename(releases.join("harbor"), temp.path().join("away")).unwrap();
        drop(writer);
        worker.join().unwrap()
    });
    assert_eq!(result.unwrap_err().kind, ErrorKind::Conflict);
    assert!(!releases.join("harbor-amber").exists());
    assert!(store.saved_appearance().unwrap().is_none());
}

#[cfg(test)]
fn reviewed_update(dir: &Path, paths: &AppearancePaths) -> ThemeUpdateArgs {
    let parent = family(dir);
    install(paths, &parent, None, &|| false).unwrap();
    let file = Path::new(&parent.source).join("theme.json");
    let mut manifest: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    manifest["version"] = "2.0.0".into();
    manifest["variants"]["dawn"] = manifest["variants"]["day"].clone();
    fs::write(file, serde_json::to_vec(&manifest).unwrap()).unwrap();
    let mut args = ThemeUpdateArgs {
        id: "harbor".into(),
        proposal: Some(parent.source),
        accept: None,
    };
    args.accept = Some(update(paths, &args, None, &|| false).unwrap().review.unwrap());
    args
}

#[test]
fn an_interrupted_release_can_be_retried_without_showing_incomplete_files() {
    use std::cell::Cell;
    let temp = tempfile::tempdir().unwrap();
    let paths = AppearancePaths::in_dir(temp.path().join("config"), temp.path().join("system"));
    let store = paths.theme_store();
    let args = reviewed_update(temp.path(), &paths);
    let root = store.releases_dir().join("harbor");
    let versions = root.join("versions");
    let before = store.list_themes();
    for change in ["stage", "name", "cancel", "published"] {
        let writer = store.lock_appearance().unwrap();
        let result = thread::scope(|scope| {
            let worker = scope.spawn(|| {
                let seen = Cell::new(0);
                update(&paths, &args, None, &|| {
                    seen.set(seen.get() + 1);
                    change == "cancel" || (change == "published" && seen.get() == 2)
                })
            });
            let stage = prepared(&versions, 1).pop().unwrap();
            assert_eq!(store.list_themes(), before);
            match change {
                "stage" => fs::write(stage.join("source/theme.json"), "changed").unwrap(),
                "name" => fs::create_dir_all(store.user_themes_dir().join("harbor-dawn")).unwrap(),
                _ => (),
            }
            drop(writer);
            worker.join().unwrap()
        });
        assert_eq!(result.unwrap_err().kind, ErrorKind::Conflict, "{change}");
        if change == "name" {
            fs::remove_dir(store.user_themes_dir().join("harbor-dawn")).unwrap();
        }
        assert_eq!(store.list_themes(), before);
        assert!(!root.join("selection.json").exists());
        assert_eq!(versions.read_dir().unwrap().count(), usize::from(change == "published"));
    }
    let staged = versions
        .read_dir()
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path()
        .join("source/theme.json");
    let valid = fs::read(&staged).unwrap();
    fs::write(&staged, "damaged").unwrap();
    assert_eq!(
        update(&paths, &args, None, &|| false).unwrap_err().kind,
        ErrorKind::Conflict
    );
    assert_eq!(store.list_themes(), before);
    assert_eq!(fs::read(&staged).unwrap(), b"damaged");
    fs::write(&staged, valid).unwrap();
    assert!(update(&paths, &args, None, &|| false).unwrap().accepted);
    assert!(store.get_theme("harbor-dawn").is_some());
    assert_eq!(versions.read_dir().unwrap().count(), 1);
    assert!(store.saved_appearance().unwrap().is_none());
}

#[test]
fn concurrent_accepts_must_agree_on_the_same_unmodified_selection() {
    let temp = tempfile::tempdir().unwrap();
    let paths = AppearancePaths::in_dir(temp.path().join("config"), temp.path().join("system"));
    let store = paths.theme_store();
    let args = reviewed_update(temp.path(), &paths);
    let root = store.releases_dir().join("harbor");
    let writer = store.lock_appearance().unwrap();
    let mut catalog = ThemeWatcher::with_catalog(store.clone()).unwrap();
    let mut desktop = ThemeWatcher::new(&store).unwrap();
    thread::scope(|scope| {
        let workers = [0, 1].map(|_| scope.spawn(|| update(&paths, &args, None, &|| false)));
        prepared(&root.join("versions"), 2);
        assert!(store.get_theme("harbor-dawn").is_none());
        assert!(!root.join("selection.json").exists());
        drop(writer);
        let results = workers.map(|w| w.join().unwrap());
        assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1);
        assert_eq!(
            results.into_iter().find_map(Result::err).unwrap().kind,
            ErrorKind::Conflict
        );
    });
    assert!(catalog.drain_changed().unwrap());
    assert!(!desktop.drain_changed().unwrap());
    assert_eq!(store.installation("harbor").unwrap().selection.generation, 1);
    assert!(store.get_theme("harbor-dawn").is_some());
    assert!(!store.active_path().exists());
}
