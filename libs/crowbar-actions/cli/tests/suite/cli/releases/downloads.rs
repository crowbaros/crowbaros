// SPDX-License-Identifier: MIT

use super::*;
use crowbar_actions::{
    ActionError,
    appearance::install::{ThemeArchive, ThemeDownloadArgs, ThemePackagesPort, download},
};
use sha2::{Digest, Sha256};
use std::{
    cell::Cell,
    io::{Cursor, Read},
    os::unix::fs::{MetadataExt, symlink},
};

struct Repository(Vec<u8>);

impl ThemePackagesPort for Repository {
    fn fetch(&self, pin: &ThemeDownloadArgs) -> Result<Box<dyn Read>, ActionError> {
        assert_eq!(
            pin.archive_url()?,
            format!("https://codeload.github.com/example/harbor/tar.gz/{}", pin.revision)
        );
        Ok(Box::new(Cursor::new(self.0.clone())))
    }

    fn read_archive(&self, _: &[u8], _: &mut ThemeArchive<'_>) -> Result<(), ActionError> {
        panic!("A download must not unpack its contents.")
    }
}

fn pinned(revision: &str, bytes: &[u8]) -> ThemeDownloadArgs {
    ThemeDownloadArgs {
        repository: "https://github.com/example/harbor".into(),
        revision: revision.into(),
        sha256: format!("{:x}", Sha256::digest(bytes)),
    }
}

#[test]
fn verified_downloads_are_private_reusable_offline_and_distinct_from_install_and_apply() {
    let home = TempHome::new("offline-release");
    let paths = home.appearance_paths();
    let store = paths.theme_store();
    let before = success(&home, &["theme", "list", "--json"]);
    let revision = "1".repeat(40);
    let bytes = release_tar(&revision, &format!("52 comment={revision}\n"));
    let pin = pinned(&revision, &bytes);
    let remote = Repository(bytes.clone());
    let reply = download(&paths, &pin, Some(&remote), &|| false).unwrap();
    let key = &reply.download;
    assert_eq!(reply.bytes, bytes.len());
    assert_eq!(download(&paths, &pin, None, &|| false).unwrap().download, *key);
    assert_eq!(success(&home, &["theme", "list", "--json"]), before);
    assert!(!store.releases_dir().exists());
    let root = paths.config_dir().join("theme-downloads").join(key);
    let receipt = root.join("source.json");
    let payload = root.join("theme.tar.gz");
    assert_eq!(fs::read(&payload).unwrap(), bytes);
    assert_eq!(fs::metadata(&root).unwrap().mode() & 0o777, 0o700);
    for file in [&receipt, &payload] {
        assert_eq!(fs::metadata(file).unwrap().mode() & 0o777, 0o600);
    }
    let meta = fs::read(&receipt).unwrap();
    assert_eq!(format!("{:x}", Sha256::digest(&meta)), *key);
    let review = success(&home, &["theme", "install", "--download", key, "--review", "--json"]);
    assert_eq!(review["sha256"], pin.sha256);
    assert_eq!(review["installed"], false);
    assert!(!store.releases_dir().exists());
    let run = ["theme", "install", "--download", key, "--json"];
    fs::write(&receipt, [meta.as_slice(), b"\n"].concat()).unwrap();
    refuse(&home, &run, "conflict");
    fs::write(&receipt, &meta).unwrap();
    fs::write(&payload, b"changed").unwrap();
    refuse(&home, &run, "conflict");
    fs::remove_file(&payload).unwrap();
    symlink(&receipt, &payload).unwrap();
    refuse(&home, &run, "conflict");
    fs::remove_file(&payload).unwrap();
    fs::write(&payload, &bytes).unwrap();
    for value in ["bad", payload.to_str().unwrap()] {
        refuse(
            &home,
            &["theme", "install", "--download", value, "--json"],
            "invalid-input",
        );
    }
    for extra in [vec!["--download", key], vec![payload.to_str().unwrap()]] {
        refuse(&home, &[run.as_slice(), &extra].concat(), "invalid-input");
    }
    refuse(
        &home,
        &[
            "theme",
            "install",
            "--download",
            key,
            "--sha256",
            &"b".repeat(64),
            "--json",
        ],
        "conflict",
    );
    assert_eq!(success(&home, &["theme", "list", "--json"]), before);
    assert_eq!(success(&home, &run)["installed"], true);
    fs::remove_dir_all(root).unwrap();
    let releases = store.installed_releases();
    let installed = &releases[&store.releases_dir().join("harbor")];
    assert_eq!(installed.sha256, pin.sha256);
    let remote = installed.remote.as_ref().unwrap();
    assert_eq!(remote.repository, pin.repository);
    assert_eq!(remote.revision, pin.revision);
    assert_eq!(success(&home, &["appearance", "get", "--json"]), before["active"]);
    assert_eq!(
        success(&home, &["theme", "apply", "harbor", "--json"])["theme_id"],
        "harbor"
    );
}

#[test]
fn simultaneous_downloads_of_one_pin_share_the_verified_copy() {
    let home = TempHome::new("same-download");
    let paths = home.appearance_paths();
    let revision = "3".repeat(40);
    let bytes = release_tar(&revision, &format!("52 comment={revision}\n"));
    let pin = pinned(&revision, &bytes);
    let remote = Repository(bytes.clone());
    let ready = std::sync::Barrier::new(2);
    let run = || {
        let first = Cell::new(true);
        download(&paths, &pin, Some(&remote), &|| {
            if first.replace(false) {
                ready.wait();
            }
            false
        })
    };
    let [left, right] = std::thread::scope(|scope| {
        let other = scope.spawn(run);
        [run().unwrap(), other.join().unwrap().unwrap()]
    });
    assert_eq!(left.download, right.download);
    assert_eq!((left.bytes, right.bytes), (bytes.len(), bytes.len()));
    let cache = paths.config_dir().join("theme-downloads");
    assert_eq!(cache.read_dir().unwrap().count(), 1);
    let data = cache.join(&left.download).join("theme.tar.gz");
    assert_eq!(fs::read(&data).unwrap(), bytes);
    fs::write(&data, b"changed").unwrap();
    let err = download(&paths, &pin, Some(&remote), &|| false).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Conflict);
    assert_eq!(fs::read(&data).unwrap(), b"changed");
    assert!(!paths.theme_store().releases_dir().exists());
    assert!(!paths.theme_store().active_path().exists());
}

#[test]
fn a_changed_digest_or_cancelled_transfer_never_leaves_a_cached_download() {
    let home = TempHome::new("cancel-download");
    let paths = home.appearance_paths();
    let revision = "2".repeat(40);
    let bytes = release_tar(&revision, &format!("52 comment={revision}\n"));
    let pin = pinned(&revision, &bytes);
    let remote = Repository(bytes.clone());
    for n in [0, 1, bytes.len() - 1] {
        let error = download(&paths, &pin, Some(&Repository(bytes[..n].to_vec())), &|| false).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Conflict);
    }
    for step in 0..=3 {
        let polls = Cell::new(0);
        let error = download(&paths, &pin, Some(&remote), &|| polls.replace(polls.get() + 1) == step).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Conflict);
    }
    let cache = paths.config_dir().join("theme-downloads");
    assert!(!cache.exists() || fs::read_dir(cache).unwrap().next().is_none());
    assert!(!paths.theme_store().releases_dir().exists());
    assert!(!paths.theme_store().active_path().exists());
}

#[test]
fn the_download_id_binds_both_the_repository_root_and_the_git_commit() {
    let home = TempHome::new("wrong-commit");
    let paths = home.appearance_paths();
    let before = success(&home, &["theme", "list", "--json"]);
    let requested = "a".repeat(40);
    let other = "b".repeat(40);
    for (wrapper, stamp) in [(&requested, &other), (&other, &requested), (&other, &other)] {
        let data = release_tar(wrapper, &format!("52 comment={stamp}\n"));
        let pin = pinned(&requested, &data);
        let key = download(&paths, &pin, Some(&Repository(data)), &|| false)
            .unwrap()
            .download;
        let input = json!({"source":key}).to_string();
        let error = refuse(&home, &["theme", "install", "--input", &input, "--json"], "conflict");
        assert!(error.contains("revision"));
    }
    assert_eq!(success(&home, &["theme", "list", "--json"]), before);
    assert!(!paths.theme_store().releases_dir().exists());
}

#[test]
fn a_release_with_an_invalid_source_record_does_not_claim_a_catalog_id() {
    let home = TempHome::new("invalid-source");
    let paths = home.appearance_paths();
    let revision = "a".repeat(40);
    let data = release_tar(&revision, &format!("52 comment={revision}\n"));
    let pin = pinned(&revision, &data);
    let key = download(&paths, &pin, Some(&Repository(data)), &|| false)
        .unwrap()
        .download;
    success(&home, &["theme", "install", "--download", &key, "--json"]);
    let store = paths.theme_store();
    let index = store.releases_dir().join("harbor/release.json");
    let mut entry: Value = serde_json::from_slice(&fs::read(&index).unwrap()).unwrap();
    assert!(store.get_theme("harbor").is_some());
    for (url, commit) in [
        ("https://example.org/bay", &revision[..]),
        (&pin.repository[..], "main"),
        ("https://github.com/example/repo/other", &revision[..]),
    ] {
        entry["remote"] = json!({"repository":url,"revision":commit});
        fs::write(&index, serde_json::to_vec(&entry).unwrap()).unwrap();
        assert!(store.get_theme("harbor").is_none());
    }
}
