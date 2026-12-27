// SPDX-License-Identifier: MIT

use super::*;
use std::fs::{self, Permissions};
use std::io::Write;
use std::os::unix::fs::{PermissionsExt, symlink};

fn create(path: &Path) -> (Store, State) {
    let (store, saved) = Store::open(path).unwrap();
    assert!(saved.is_none());
    (store, State::new().unwrap())
}

#[test]
fn one_writer_holds_the_private_directory_across_replacements() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("remote");
    let (store, state) = create(&path);
    assert_eq!(path.metadata().unwrap().mode() & 0o777, 0o700);
    store.save(&state).unwrap();
    let first = File::open(path.join(FILE)).unwrap();
    store.save(&state).unwrap();
    let second = path.join(FILE).metadata().unwrap();
    assert_ne!(first.metadata().unwrap().ino(), second.ino());
    assert_eq!(second.mode() & 0o777, 0o600);
    assert!(matches!(Store::open(&path), Err(Error::Storage)));
    drop(store);
    assert!(Store::open(&path).unwrap().1.is_some());
}

#[test]
fn neither_the_directory_nor_the_file_may_be_shared() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("remote");
    let (store, state) = create(&path);
    store.save(&state).unwrap();
    fs::set_permissions(&path, Permissions::from_mode(0o755)).unwrap();
    assert!(matches!(store.save(&state), Err(Error::Storage)));
    drop(store);
    assert!(matches!(Store::open(&path), Err(Error::Storage)));
    fs::set_permissions(&path, Permissions::from_mode(0o700)).unwrap();
    fs::set_permissions(path.join(FILE), Permissions::from_mode(0o644)).unwrap();
    assert!(matches!(Store::open(&path), Err(Error::Storage)));
    fs::set_permissions(path.join(FILE), Permissions::from_mode(0o600)).unwrap();
    fs::hard_link(path.join(FILE), root.path().join("other")).unwrap();
    assert!(matches!(Store::open(&path), Err(Error::Storage)));
}

#[test]
fn links_cannot_redirect_a_load_or_a_save() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("remote");
    let held = root.path().join("held");
    let (store, state) = create(&path);
    fs::rename(&path, &held).unwrap();
    let other = root.path().join("other");
    crowbar_fs::ensure_dir(&other, 0o700).unwrap();
    symlink(&other, &path).unwrap();
    store.save(&state).unwrap();
    drop(store);
    assert!(!other.join(FILE).exists());
    assert!(matches!(Store::open(&path), Err(Error::Storage)));
    fs::rename(held.join(FILE), root.path().join(FILE)).unwrap();
    symlink(root.path().join(FILE), held.join(FILE)).unwrap();
    assert!(matches!(Store::open(&held), Err(Error::Storage)));
}

#[test]
fn damaged_or_oversized_state_never_starts_a_fresh_store() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("remote");
    let (store, state) = create(&path);
    store.save(&state).unwrap();
    drop(store);
    let file = path.join(FILE);
    fs::write(&file, b"{").unwrap();
    assert!(matches!(Store::open(&path), Err(Error::Storage)));
    let mut oversized = File::create(&file).unwrap();
    serde_json::to_writer(&mut oversized, &state).unwrap();
    oversized.write_all(&vec![b' '; MAX_BYTES]).unwrap();
    assert!(matches!(Store::open(&path), Err(Error::Storage)));
}
