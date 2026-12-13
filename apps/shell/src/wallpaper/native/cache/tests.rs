// SPDX-License-Identifier: MIT

use super::*;
use std::{
    fs,
    os::unix::fs::{MetadataExt, symlink},
};

fn study() -> Target {
    Target {
        family: "ember".into(),
        file: "open-vein.webp".into(),
        width: 64,
        height: 36,
    }
}

fn warm(dir: &Path, target: &Target) -> Option<Vec<u8>> {
    pixels(Some(dir), target, &|| false, || None)
}

fn paint(dir: &Path, target: &Target, color: u8) -> Vec<u8> {
    let bytes = vec![color; target.bytes()];
    let result = pixels(Some(dir), target, &|| false, || Some(bytes.clone()));
    assert_eq!(result.as_ref(), Some(&bytes));
    bytes
}

#[test]
fn a_second_session_reuses_exact_pixels_only_for_the_same_art_and_geometry() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = &tmp.path().join("cache");
    let original = study();
    let bytes = paint(dir, &original, 34);
    assert!(warm(dir, &original).is_some_and(|cached| cached == bytes));
    assert_eq!(fs::metadata(dir).unwrap().mode() & 0o777, 0o700);
    let entry = fs::read_dir(dir).unwrap().next().unwrap().unwrap();
    assert_eq!(entry.metadata().unwrap().mode() & 0o777, 0o600);
    for other in [
        Target {
            family: "other".into(),
            ..study()
        },
        Target {
            file: "caldera.webp".into(),
            ..study()
        },
        Target {
            width: 36,
            height: 64,
            ..study()
        },
        Target { width: 65, ..study() },
    ] {
        assert!(warm(dir, &other).is_none());
    }
    assert!(pixels(Some(dir), &original, &|| true, || panic!("cancelled")).is_none());
}

#[test]
fn a_frame_from_an_older_renderer_is_a_cache_miss() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = &tmp.path().join("cache");
    let target = study();
    let old = key(&target, RENDER_VERSION - 1);
    Cache::open(dir)
        .unwrap()
        .save(&old, &vec![3; target.bytes()], &|| false);
    assert!(warm(dir, &target).is_none());
    let expected = paint(dir, &target, 12);
    assert_eq!(warm(dir, &target), Some(expected));
}

#[test]
fn repairing_a_bad_checksum_reuses_the_matching_slot_when_an_earlier_one_is_empty() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = &tmp.path().join("cache");
    let target = study();
    paint(dir, &target, 5);
    fs::rename(dir.join(SLOTS[0]), dir.join(SLOTS[1])).unwrap();
    let mut bad = fs::read(dir.join(SLOTS[1])).unwrap();
    *bad.last_mut().unwrap() ^= 1;
    fs::write(dir.join(SLOTS[1]), bad).unwrap();
    let expected = paint(dir, &target, 7);
    assert_eq!(warm(dir, &target), Some(expected));
    assert_eq!(fs::read_dir(dir).unwrap().count(), 1);
}

#[test]
fn damaged_entries_are_misses_and_replaced_without_ever_decoding_a_file() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = &tmp.path().join("cache");
    let target = study();
    paint(dir, &target, 5);
    let entry = fs::read_dir(dir).unwrap().next().unwrap().unwrap().path();
    let mut bad = fs::read(&entry).unwrap();
    *bad.last_mut().unwrap() ^= 1;
    for altered in [bad, vec![1; 3], vec![2; target.bytes() + 256]] {
        fs::write(&entry, altered).unwrap();
        assert!(warm(dir, &target).is_none());
        let bytes = paint(dir, &target, 7);
        assert!(warm(dir, &target).is_some_and(|cached| cached == bytes));
    }
}

#[test]
fn fixed_slots_bound_storage_and_neither_a_failed_draw_nor_a_cancelled_draw_is_saved() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = &tmp.path().join("cache");
    for width in 1..=12 {
        let target = Target { width, ..study() };
        let expected = paint(dir, &target, width as u8);
        assert_eq!(warm(dir, &target), Some(expected));
    }
    assert_eq!(fs::read_dir(dir).unwrap().count(), 4);
    let cancelled = std::cell::Cell::new(false);
    assert!(
        pixels(Some(dir), &study(), &|| cancelled.get(), || {
            cancelled.set(true);
            Some(vec![0; study().bytes()])
        })
        .is_none()
    );
    assert!(warm(dir, &study()).is_none());
    assert!(pixels(Some(dir), &study(), &|| false, || Some(vec![0; 2])).is_none());
    assert!(warm(dir, &study()).is_none());
}

#[test]
fn a_link_or_unavailable_cache_never_blocks_the_renderer_or_writes_through_the_link() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = &tmp.path().join("cache");
    let other = tmp.path().join("private");
    fs::create_dir(&other).unwrap();
    symlink(&other, dir).unwrap();
    let target = study();
    paint(dir, &target, 1);
    assert_eq!(fs::read_dir(&other).unwrap().count(), 0);
    fs::remove_file(dir).unwrap();
    paint(dir, &target, 2);
    let entry = fs::read_dir(dir).unwrap().next().unwrap().unwrap().path();
    let saved = other.join("saved");
    fs::rename(&entry, &saved).unwrap();
    let original = fs::read(&saved).unwrap();
    symlink(&saved, &entry).unwrap();
    assert!(warm(dir, &target).is_none());
    paint(dir, &target, 3);
    assert_eq!(fs::read(&saved).unwrap(), original);
    assert_eq!(
        pixels(None, &target, &|| false, || Some(vec![4; target.bytes()])),
        Some(vec![4; target.bytes()])
    );
}

#[test]
fn a_busy_writer_and_a_cancelled_write_leave_the_previous_frame_available() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = &tmp.path().join("cache");
    let target = study();
    let bytes = paint(dir, &target, 42);
    let next = Target {
        width: 1024,
        height: 128,
        ..study()
    };
    let cache = Cache::open(dir).unwrap();
    cache.0.try_lock().unwrap();
    paint(dir, &next, 12);
    assert!(warm(dir, &next).is_none());
    assert_eq!(warm(dir, &target), Some(bytes.clone()));
    drop(cache);
    fs::write(dir.join(TEMP), b"interrupted").unwrap();
    let cache = Cache::open(dir).unwrap();
    let chunks = std::cell::Cell::new(0);
    cache.save(&key(&next, RENDER_VERSION), &vec![7; next.bytes()], &|| {
        chunks.set(chunks.get() + 1);
        chunks.get() > 1
    });
    assert_eq!(chunks.get(), 2);
    assert!(!dir.join(TEMP).exists());
    assert!(warm(dir, &next).is_none());
    assert_eq!(warm(dir, &target), Some(bytes));
}

#[test]
fn a_cache_entry_must_be_private_and_have_one_link() {
    use std::os::unix::fs::PermissionsExt;
    let temp = tempfile::tempdir().unwrap();
    let dir = &temp.path().join("cache");
    let target = study();
    let bytes = paint(dir, &target, 6);
    let slot = dir.join(SLOTS[0]);
    fs::set_permissions(&slot, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(warm(dir, &target).is_none());
    fs::set_permissions(&slot, fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(warm(dir, &target), Some(bytes));
    let linked = temp.path().join("linked");
    fs::hard_link(&slot, &linked).unwrap();
    assert!(warm(dir, &target).is_none());
    let contents = fs::read(&linked).unwrap();
    paint(dir, &target, 19);
    assert_eq!(fs::read(&linked).unwrap(), contents);
}
