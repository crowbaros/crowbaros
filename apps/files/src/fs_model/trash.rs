// SPDX-License-Identifier: MIT
//! FreeDesktop Trash listing, atomic `.trashinfo` reservation, move-to-Trash, and restore.

use super::browse::build_entry;
use super::entry::Entry;
use super::ops::{file_name_of, is_ancestor, is_real_folder, move_into, remove_original};
use super::paths::{decode_percent_path, encode_percent_path, trash_root};
use chrono::{DateTime, Local};
use std::{
    ffi::{OsStr, OsString},
    fs,
    io::{self, Write},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    time::SystemTime,
};

pub(super) fn trashinfo_name(name: &OsStr) -> OsString {
    let mut info = name.to_os_string();
    info.push(".trashinfo");
    info
}

/// Reads the original location from a `.trashinfo` file. A relative path is relative to the
/// folder that holds the Trash, as the FreeDesktop Trash specification says.
fn parse_trashinfo_path(info_path: &Path, trash: &Path) -> Option<PathBuf> {
    let text = fs::read(info_path).ok()?;
    for line in text.split(|b| *b == b'\n') {
        if let Some(rest) = line.strip_prefix(b"Path=") {
            let path = decode_percent_path(std::str::from_utf8(rest).ok()?.trim());
            if path.is_absolute() {
                return Some(path);
            }
            return Some(trash.parent().unwrap_or(Path::new("/")).join(path));
        }
    }
    None
}

pub fn read_trash() -> Vec<Entry> {
    let root = trash_root();
    let files_dir = root.join("files");
    let info_dir = root.join("info");
    let Ok(rd) = fs::read_dir(&files_dir) else {
        return Vec::new();
    };
    let mut entries = Vec::new();
    for item in rd.flatten() {
        let path = item.path();
        let info_path = info_dir.join(trashinfo_name(&item.file_name()));
        if let Some(mut entry) = build_entry(path, true) {
            entry.trash_original = parse_trashinfo_path(&info_path, &root);
            entries.push(entry);
        }
    }
    entries.sort_by_key(|a| std::cmp::Reverse(a.modified));
    entries
}

pub fn move_to_trash_in(src: &Path, trash: &Path) -> Result<PathBuf, String> {
    let files_dir = trash.join("files");
    let info_dir = trash.join("info");
    fs::create_dir_all(&files_dir).map_err(|e| format!("Cannot create Trash/files: {e}"))?;
    fs::create_dir_all(&info_dir).map_err(|e| format!("Cannot create Trash/info: {e}"))?;
    if is_real_folder(src) && is_ancestor(src, trash) {
        return Err("This folder holds the Trash, so it cannot go in the Trash.".into());
    }

    let name = file_name_of(src)?;
    let original = std::path::absolute(src).map_err(|e| format!("Cannot resolve {}: {e}", src.display()))?;
    let now: DateTime<Local> = SystemTime::now().into();
    let info_body = format!(
        "[Trash Info]\nPath={}\nDeletionDate={}\n",
        encode_percent_path(&original),
        now.format("%Y-%m-%dT%H:%M:%S")
    );
    let info_for = |dst: &Path| -> io::Result<PathBuf> {
        Ok(info_dir.join(trashinfo_name(file_name_of(dst).map_err(io::Error::other)?)))
    };

    let (dst, copied) = move_into(
        src,
        &files_dir,
        name,
        // Reserve each name with its .trashinfo first, atomically, as the Trash specification asks.
        |dst| write_new(&info_for(dst)?, info_body.as_bytes(), |file, body| file.write_all(body)),
        |dst| {
            if let Ok(info) = info_for(dst) {
                let _ = fs::remove_file(info);
            }
        },
    )
    .map_err(|e| format!("Could not move “{}” to Trash: {e}", name.to_string_lossy()))?;

    if let Some(was) = copied {
        // The Trash holds a full copy with its .trashinfo. Keep both, whatever the original does.
        remove_original(src, &was).map_err(|e| {
            format!(
                "A copy of “{}” is in the Trash, but the original was not removed: {e}",
                name.to_string_lossy()
            )
        })?;
    }
    Ok(dst)
}

/// Creates `path`, which must not exist, and fills it with `write`. If filling fails, the file is
/// removed again, so a half-written `.trashinfo` never holds a name.
fn write_new(path: &Path, body: &[u8], write: impl FnOnce(&mut fs::File, &[u8]) -> io::Result<()>) -> io::Result<()> {
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    write(&mut file, body).inspect_err(|_| {
        let _ = fs::remove_file(path);
    })
}

pub fn move_to_trash(src: &Path) -> Result<PathBuf, String> {
    move_to_trash_in(src, &trash_root())
}

pub fn restore_from_trash_in(trash_file: &Path, trash: &Path) -> Result<PathBuf, String> {
    let name = file_name_of(trash_file)?;
    let info_path = trash.join("info").join(trashinfo_name(name));
    let original = parse_trashinfo_path(&info_path, trash)
        .ok_or_else(|| "Original location is unknown for this Trash item.".to_string())?;
    let parent = original
        .parent()
        .ok_or_else(|| "Invalid original directory.".to_string())?;
    fs::create_dir_all(parent).map_err(|e| format!("Cannot recreate parent folder: {e}"))?;
    let orig_name = original.file_name().unwrap_or(name);
    let (dst, copied) = move_into(trash_file, parent, orig_name, |_| Ok(()), |_| {})
        .map_err(|e| format!("Could not restore “{}”: {e}", orig_name.to_string_lossy()))?;
    if let Some(was) = copied {
        remove_original(trash_file, &was).map_err(|e| {
            format!(
                "Restored a copy to {}, but did not remove it from the Trash: {e}",
                dst.display()
            )
        })?;
    }
    let _ = fs::remove_file(&info_path);
    Ok(dst)
}

pub fn restore_from_trash(trash_file: &Path) -> Result<PathBuf, String> {
    restore_from_trash_in(trash_file, &trash_root())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fs_model::{
        ops::copy_entry,
        test_support::{count_entries, permissions_apply, temp_dir},
    };
    use std::os::unix::{ffi::OsStrExt, fs::PermissionsExt};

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
        // A folder the person owns, inside a parent they cannot write: rename fails with EACCES.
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

    #[test]
    fn a_half_written_trashinfo_does_not_hold_its_name() {
        let root = temp_dir("write-new");
        let info = root.join("draft.md.trashinfo");
        let failed = write_new(&info, b"[Trash Info]", |file, body| {
            file.write_all(&body[..1])?;
            Err(io::Error::other("disk full"))
        });
        assert!(failed.is_err());
        assert!(!info.exists());
        write_new(&info, b"[Trash Info]", |file, body| file.write_all(body)).unwrap();
        assert_eq!(fs::read_to_string(&info).unwrap(), "[Trash Info]");

        let _ = fs::remove_dir_all(&root);
    }
}
