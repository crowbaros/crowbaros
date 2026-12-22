// SPDX-License-Identifier: MIT

use super::paths::validate_entry_name;
pub(crate) use crowbar_fs::placement::{Moves, copy_entry, duplicate_entry, item_identity, place_new};
use crowbar_fs::{
    placement::rename_noreplace,
    trash::{trash_root, trashinfo_name},
};
use std::{
    fs, io,
    path::{Path, PathBuf},
};

pub(crate) fn create_folder(dir: &Path, name: &str) -> Result<PathBuf, String> {
    let valid = validate_entry_name(name)?;
    let target = dir.join(&valid);
    match fs::create_dir(&target) {
        Ok(()) => Ok(target),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Err(format!("“{valid}” already exists.")),
        Err(e) => Err(format!("Could not create folder: {e}")),
    }
}

pub(crate) fn rename_entry(src: &Path, new_name: &str) -> Result<PathBuf, String> {
    let valid = validate_entry_name(new_name)?;
    let parent = src
        .parent()
        .ok_or_else(|| "Cannot rename the root directory.".to_string())?;
    let target = parent.join(&valid);
    if target == src {
        return Ok(target);
    }
    match rename_noreplace(src, &target) {
        Ok(()) => Ok(target),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Err(format!("“{valid}” already exists.")),
        Err(e) => Err(format!("Could not rename: {e}")),
    }
}

pub(crate) fn delete_permanently(target: &Path) -> Result<(), String> {
    let meta = fs::symlink_metadata(target).map_err(|e| format!("Cannot access {}: {e}", target.display()))?;
    if meta.is_dir() && !meta.file_type().is_symlink() {
        fs::remove_dir_all(target).map_err(|e| format!("Cannot remove folder: {e}"))?;
    } else {
        fs::remove_file(target).map_err(|e| format!("Cannot remove file: {e}"))?;
    }
    if let Ok(root) = trash_root()
        && target.parent() == Some(root.join("files").as_path())
        && let Some(name) = target.file_name()
    {
        let _ = fs::remove_file(root.join("info").join(trashinfo_name(name)));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fs_model::{
        browse::read_directory,
        entry::{SortField, SortOrder},
        preview::read_text_preview,
        test_support::{count_entries, mkfifo, second_filesystem, temp_dir},
        trash::{move_to_trash_in, restore_from_trash_in},
    };
    use std::{os::unix::fs::PermissionsExt, time::SystemTime};

    fn move_entry(src: &Path, dst_dir: &Path) -> Result<PathBuf, crowbar_fs::placement::MoveFailure> {
        let mut moves = Moves::default();
        let dst = moves.add(src, dst_dir)?;
        moves.finish().map(|()| dst)
    }

    #[test]
    fn reads_sorts_and_never_overwrites_on_copy_or_rename() {
        let dir = temp_dir("ops");
        fs::create_dir(dir.join("beta")).unwrap();
        fs::create_dir(dir.join("Alpha")).unwrap();
        fs::write(dir.join("note.txt"), "hello world\nline 2\n").unwrap();
        fs::write(dir.join(".hidden"), "secret").unwrap();

        let entries = read_directory(&dir, false, SortField::Name, SortOrder::Asc).unwrap();
        let names: Vec<_> = entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, vec!["Alpha", "beta", "note.txt"]);

        let with_hidden = read_directory(&dir, true, SortField::Name, SortOrder::Asc).unwrap();
        assert_eq!(with_hidden.len(), 4);

        let copy1 = copy_entry(&dir.join("note.txt"), &dir).unwrap();
        assert_eq!(copy1.file_name().unwrap(), "note (copy).txt");
        let copy2 = copy_entry(&dir.join("note.txt"), &dir).unwrap();
        assert_eq!(copy2.file_name().unwrap(), "note (copy 2).txt");

        assert!(rename_entry(&copy2, "note.txt").is_err());
        assert!(rename_entry(&copy2, "bad/name").is_err());
        let renamed = rename_entry(&copy2, "renamed.txt").unwrap();
        assert!(renamed.exists());

        assert!(copy_entry(&dir.join("Alpha"), &dir.join("Alpha")).is_err());
        assert!(move_entry(&dir.join("Alpha"), &dir.join("Alpha")).is_err());

        assert_eq!(
            read_text_preview(&dir.join("note.txt"), 1024, 10).as_deref(),
            Some("hello world\nline 2")
        );
        fs::write(dir.join("bin.dat"), b"\x00\x01\x02").unwrap();
        assert!(read_text_preview(&dir.join("bin.dat"), 1024, 10).is_none());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn read_only_folders_copy_whole_and_keep_their_permissions() {
        let root = temp_dir("readonly-copy");
        let src = root.join("pkg");
        fs::create_dir_all(src.join("inner")).unwrap();
        fs::write(src.join("a.txt"), "a").unwrap();
        fs::write(src.join("inner/b.txt"), "b").unwrap();
        fs::set_permissions(src.join("inner"), fs::Permissions::from_mode(0o555)).unwrap();
        fs::set_permissions(&src, fs::Permissions::from_mode(0o555)).unwrap();
        let dst_dir = root.join("dst");
        fs::create_dir(&dst_dir).unwrap();

        let copy = copy_entry(&src, &dst_dir).unwrap();
        assert_eq!(fs::read_to_string(copy.join("a.txt")).unwrap(), "a");
        assert_eq!(fs::read_to_string(copy.join("inner/b.txt")).unwrap(), "b");
        assert_eq!(fs::metadata(&copy).unwrap().permissions().mode() & 0o777, 0o555);

        for dir in [&src, &src.join("inner"), &copy, &copy.join("inner")] {
            fs::set_permissions(dir, fs::Permissions::from_mode(0o755)).unwrap();
        }
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_failed_copy_leaves_nothing_behind() {
        let root = temp_dir("fifo-copy");
        let src = root.join("project");
        fs::create_dir(&src).unwrap();
        fs::write(src.join("a.txt"), "a").unwrap();
        mkfifo(&src.join("pipe"));
        let dst_dir = root.join("dst");
        fs::create_dir(&dst_dir).unwrap();

        assert!(copy_entry(&src, &dst_dir).is_err());
        assert_eq!(count_entries(&dst_dir), 0);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn rename_never_replaces_an_existing_target() {
        let root = temp_dir("noreplace");
        fs::write(root.join("a"), "a").unwrap();
        fs::write(root.join("b"), "b").unwrap();

        let err = rename_noreplace(&root.join("a"), &root.join("b")).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read_to_string(root.join("b")).unwrap(), "b");
        assert_eq!(fs::read_to_string(root.join("a")).unwrap(), "a");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn moves_between_filesystems_copy_then_remove_the_original() {
        let root = temp_dir("cross-device");
        let Some(other) = second_filesystem(&root) else {
            let _ = fs::remove_dir_all(&root);
            return;
        };
        let src = root.join("album");
        fs::create_dir(&src).unwrap();
        fs::write(src.join("song.flac"), "la").unwrap();

        let then = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000);
        fs::File::options()
            .write(true)
            .open(src.join("song.flac"))
            .unwrap()
            .set_modified(then)
            .unwrap();

        let moved = move_entry(&src, &other).unwrap();
        assert!(!src.exists());
        assert_eq!(fs::read_to_string(moved.join("song.flac")).unwrap(), "la");
        assert_eq!(fs::metadata(moved.join("song.flac")).unwrap().modified().unwrap(), then);

        let trash = root.join("Trash");
        let trashed = move_to_trash_in(&moved, &trash).unwrap();
        assert!(!moved.exists());
        let restored = restore_from_trash_in(&trashed, &trash).unwrap();
        assert_eq!(restored, moved);
        assert_eq!(fs::read_to_string(restored.join("song.flac")).unwrap(), "la");

        let _ = fs::remove_dir_all(&other);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_copy_is_built_privately_then_published_whole_under_a_free_name() {
        let root = temp_dir("staging");
        let src = root.join("project");
        fs::create_dir_all(src.join("src")).unwrap();
        fs::write(src.join("src/main.rs"), "fn main() {}").unwrap();
        let dst_dir = root.join("dst");
        fs::create_dir_all(dst_dir.join("project")).unwrap();
        let taken = dst_dir.join(format!(".crowbaros-files-{}-0.partial", std::process::id()));
        fs::write(&taken, "someone else's").unwrap();

        let copy = copy_entry(&src, &dst_dir).unwrap();
        assert_eq!(copy, dst_dir.join("project (copy)"));
        assert_eq!(fs::read_to_string(copy.join("src/main.rs")).unwrap(), "fn main() {}");
        assert_eq!(fs::read_to_string(&taken).unwrap(), "someone else's");
        assert_eq!(count_entries(&dst_dir), 3);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn links_are_judged_as_links_not_as_their_folders() {
        let root = temp_dir("links");
        let home = root.join("home");
        let trash = home.join(".local/share/Trash");
        fs::create_dir_all(&trash).unwrap();
        fs::create_dir(home.join("docs")).unwrap();
        fs::write(home.join("docs/x.txt"), "x").unwrap();
        std::os::unix::fs::symlink(&home, root.join("shortcut")).unwrap();
        std::os::unix::fs::symlink(home.join("docs"), home.join("link")).unwrap();

        move_to_trash_in(&root.join("shortcut"), &trash).unwrap();
        assert!(home.join("docs/x.txt").exists());

        let same = move_entry(&home.join("link/x.txt"), &home.join("docs")).unwrap();
        assert_eq!(same, home.join("link/x.txt"));
        assert!(home.join("docs/x.txt").exists());
        assert!(!home.join("docs/x (copy).txt").exists());

        let copied = copy_entry(&home.join("link"), &home.join("docs")).unwrap();
        assert!(fs::symlink_metadata(&copied).unwrap().file_type().is_symlink());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_folder_with_a_dot_duplicates_whole_and_files_keep_their_times() {
        let root = temp_dir("dup");
        fs::create_dir(root.join("v1.0")).unwrap();
        let dup = duplicate_entry(&root.join("v1.0")).unwrap();
        assert_eq!(dup.file_name().unwrap(), "v1.0 (copy)");

        let file = root.join("old.txt");
        fs::write(&file, "x").unwrap();
        let then = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000);
        fs::File::options()
            .write(true)
            .open(&file)
            .unwrap()
            .set_modified(then)
            .unwrap();
        let copy = duplicate_entry(&file).unwrap();
        assert_eq!(fs::metadata(&copy).unwrap().modified().unwrap(), then);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn what_takes_a_cut_items_path_is_not_the_cut_item() {
        let root = temp_dir("cut-identity");
        let report = root.join("Report");
        fs::create_dir(&report).unwrap();
        let cut = item_identity(&report);
        fs::rename(&report, root.join("Report old")).unwrap();
        fs::create_dir(&report).unwrap();
        assert_ne!(item_identity(&report), cut);
        assert_eq!(item_identity(&root.join("Report old")), cut);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_copy_drops_setuid_and_setgid() {
        let root = temp_dir("setid");
        let tool = root.join("tool");
        fs::write(&tool, "#!/bin/sh").unwrap();
        fs::set_permissions(&tool, fs::Permissions::from_mode(0o6755)).unwrap();
        let copy = duplicate_entry(&tool).unwrap();
        assert_eq!(fs::metadata(&copy).unwrap().permissions().mode() & 0o7777, 0o755);

        let _ = fs::remove_dir_all(&root);
    }
}
