// SPDX-License-Identifier: MIT

use super::{browse::build_entry, entry::Entry};
use crowbar_fs::trash::{original_path, trash_root};
pub(crate) use crowbar_fs::{move_to_trash, move_to_trash_in, restore_from_trash, restore_from_trash_in};
use std::fs;

pub(crate) fn read_trash() -> Vec<Entry> {
    let Ok(root) = trash_root() else {
        return Vec::new();
    };
    let files_dir = root.join("files");

    let Ok(rd) = fs::read_dir(&files_dir) else {
        return Vec::new();
    };
    let mut entries = Vec::new();
    for item in rd.flatten() {
        let path = item.path();
        if let Some(mut entry) = build_entry(path, true) {
            entry.trash_original = original_path(&item.file_name(), &root);
            entries.push(entry);
        }
    }
    entries.sort_by_key(|a| std::cmp::Reverse(a.modified));
    entries
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fs_model::{
        ops::copy_entry,
        test_support::{count_entries, permissions_apply, temp_dir},
    };
    use std::{
        ffi::OsStr,
        os::unix::{ffi::OsStrExt, fs::PermissionsExt},
    };

    #[test]
    fn trash_and_restore_round_trip() {
        let root = temp_dir("trash");
        let work = root.join("work");
        let trash = root.join("Trash");
        fs::create_dir_all(&work).unwrap();
        let file = work.join("draft.md");
        fs::write(&file, "# Hello").unwrap();

        let trashed = move_to_trash_in(&file, &trash).unwrap();
        assert!(!file.exists());
        assert!(trashed.exists());

        let restored = restore_from_trash_in(&trashed, &trash).unwrap();
        assert_eq!(restored, file);
        assert_eq!(fs::read_to_string(&restored).unwrap(), "# Hello");
        assert!(!trashed.exists());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn trash_keeps_everything_when_the_move_is_refused() {
        if !permissions_apply() {
            return;
        }
        let root = temp_dir("trash-refused");
        let shared = root.join("shared");
        let mine = shared.join("mine");
        let trash = root.join("Trash");
        fs::create_dir_all(&mine).unwrap();
        for name in ["a", "b", "c"] {
            fs::write(mine.join(name), name).unwrap();
        }
        fs::set_permissions(&shared, fs::Permissions::from_mode(0o555)).unwrap();

        assert!(move_to_trash_in(&mine, &trash).is_err());
        assert_eq!(count_entries(&mine), 3, "the original must be untouched");
        assert_eq!(count_entries(&trash.join("files")), 0);
        assert_eq!(count_entries(&trash.join("info")), 0);

        fs::set_permissions(&shared, fs::Permissions::from_mode(0o755)).unwrap();
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_folder_that_holds_the_trash_is_refused() {
        let root = temp_dir("trash-holder");
        let home = root.join("home");
        let trash = home.join(".local/share/Trash");
        fs::create_dir_all(&trash).unwrap();
        fs::write(home.join("notes.txt"), "keep").unwrap();

        assert!(move_to_trash_in(&home, &trash).is_err());
        assert!(home.join("notes.txt").exists());
        assert_eq!(count_entries(&trash.join("files")), 0);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn trash_never_overwrites_an_existing_trashinfo() {
        let root = temp_dir("trashinfo");
        let trash = root.join("Trash");
        fs::create_dir_all(trash.join("info")).unwrap();
        fs::create_dir_all(trash.join("files")).unwrap();
        let stray = trash.join("info/draft.md.trashinfo");
        fs::write(&stray, "[Trash Info]\nPath=/elsewhere/draft.md\n").unwrap();
        let file = root.join("draft.md");
        fs::write(&file, "x").unwrap();

        let trashed = move_to_trash_in(&file, &trash).unwrap();
        assert_eq!(trashed.file_name().unwrap(), "draft (copy).md");
        assert_eq!(
            fs::read_to_string(&stray).unwrap(),
            "[Trash Info]\nPath=/elsewhere/draft.md\n"
        );
        assert!(trash.join("info/draft (copy).md.trashinfo").exists());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn names_that_are_not_utf8_copy_trash_and_restore_byte_for_byte() {
        let root = temp_dir("non-utf8");
        let trash = root.join("Trash");
        let name = OsStr::from_bytes(b"caf\xe9.txt");
        let file = root.join(name);
        fs::write(&file, "x").unwrap();

        let copy = copy_entry(&file, &root).unwrap();
        assert_eq!(copy.file_name().unwrap().as_bytes(), b"caf\xe9 (copy).txt");

        let trashed = move_to_trash_in(&file, &trash).unwrap();
        let restored = restore_from_trash_in(&trashed, &trash).unwrap();
        assert_eq!(restored, file);
        assert_eq!(fs::read_to_string(&restored).unwrap(), "x");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_relative_trash_path_is_relative_to_the_folder_holding_the_trash() {
        let root = temp_dir("relative-trash");
        let trash = root.join(".Trash-1000");
        fs::create_dir_all(trash.join("files")).unwrap();
        fs::create_dir_all(trash.join("info")).unwrap();
        fs::write(trash.join("files/photo.png"), "png").unwrap();
        fs::write(
            trash.join("info/photo.png.trashinfo"),
            "[Trash Info]\nPath=Pictures/photo.png\n",
        )
        .unwrap();

        let restored = restore_from_trash_in(&trash.join("files/photo.png"), &trash).unwrap();
        assert_eq!(restored, root.join("Pictures/photo.png"));

        let _ = fs::remove_dir_all(&root);
    }
}
