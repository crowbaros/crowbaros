use super::super::store::Store;
use super::super::tree;
use super::fixture::{fingerprint, put, scratch, set_mode};
use proptest::prelude::*;
use rustix::fs::{Mode, OFlags};
use rustix::io::Errno;
use std::cell::Cell;
use std::ffi::OsStr;
use std::fs::{self, File};
use std::os::unix::fs::symlink;
use std::path::Path;

fn remove(parent: &Path, name: &str) {
    tree::remove(&File::open(parent).unwrap(), OsStr::new(name), &|| false).unwrap();
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(32))]
    #[test]
    fn removing_a_copy_removes_all_of_it_and_nothing_a_link_names(
        entries in prop::collection::vec(("[ab.]{1,3}(/[ab]{1,2}){0,4}", 0_u8..5, 0_u32..0o1000), 0..24),
    ) {
        let dir = scratch();
        put(dir.path(), "outside/folder/kept", "kept");
        fs::create_dir(dir.path().join("copy")).unwrap();
        let mut modes = Vec::new();
        for (path, kind, mode) in entries {
            let path = dir.path().join("copy").join(path);
            if path.components().any(|part| part.as_os_str() == "..")
                || path.ancestors().skip(1).any(Path::is_symlink)
                || fs::create_dir_all(path.parent().unwrap()).is_err()
            {
                continue;
            }
            let made = match kind {
                0 => fs::create_dir(&path),
                1 => symlink(dir.path().join("outside"), &path),
                2 => symlink("../../outside/folder", &path),
                _ => fs::write(&path, "text"),
            };
            if made.is_ok() && !path.is_symlink() {
                modes.push((path, mode));
            }
        }
        modes.sort();
        for (path, mode) in modes.iter().rev() {
            set_mode(path, *mode);
        }
        let outside = fingerprint(&dir.path().join("outside"));
        remove(dir.path(), "copy");
        prop_assert!(!dir.path().join("copy").exists());
        prop_assert_eq!(fingerprint(&dir.path().join("outside")), outside);
        remove(dir.path(), "copy");
    }
}

#[test]
fn removing_folders_that_hold_nothing_can_be_stopped_too() {
    let dir = scratch();
    for number in 0..5 {
        fs::create_dir_all(dir.path().join(format!("copy/{number}"))).unwrap();
    }
    let asked = Cell::new(0);
    let stop = || asked.replace(asked.get() + 1) == 6;
    let stopped = tree::remove(&File::open(dir.path()).unwrap(), OsStr::new("copy"), &stop);
    assert_eq!(stopped, Err(Errno::CANCELED));
    assert_eq!(fs::read_dir(dir.path().join("copy")).unwrap().count(), 4);
}

#[test]
fn clearing_what_was_left_unfinished_ends_at_the_folder_where_it_is_told_to_stop() {
    let dir = scratch();
    set_mode(dir.path(), 0o700);
    let store = Store::open(dir.path()).unwrap().unwrap();
    for cleared in 0..=4 {
        for number in 0..4 {
            fs::create_dir_all(dir.path().join(format!("c-0000000{number}.gone"))).unwrap();
        }
        let asked = Cell::new(0);
        let stop = || asked.replace(asked.get() + 1) >= cleared;
        drop(store.begin(&stop).unwrap());
        let left = fs::read_dir(dir.path()).unwrap().count() - 1;
        assert_eq!(left, 4 - cleared);
        assert_eq!(asked.get(), 4.min(cleared + 1));
    }
}

#[test]
fn a_folder_nested_past_any_path_length_is_removed() {
    let dir = scratch();
    let mut folder = File::open(dir.path()).unwrap();
    for _ in 0..3000 {
        rustix::fs::mkdirat(&folder, "deeper-and-deeper", Mode::RWXU).unwrap();
        folder = rustix::fs::openat(
            &folder,
            "deeper-and-deeper",
            OFlags::DIRECTORY | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .unwrap()
        .into();
    }
    drop(folder);
    remove(dir.path(), "deeper-and-deeper");
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
}
