// SPDX-License-Identifier: MIT

use crate::FileTarget;
use crate::placement::{file_name_of, is_ancestor, is_real_folder, move_into, replace_original, sync_disk};
use chrono::{DateTime, Local};
use std::{
    env,
    ffi::{OsStr, OsString},
    fs,
    io::{self, Read},
    os::unix::{ffi::OsStringExt, fs::OpenOptionsExt},
    path::{Path, PathBuf},
    time::SystemTime,
};

pub fn trash_root() -> Result<PathBuf, String> {
    let folder = |name| env::var_os(name).map(PathBuf::from).filter(|p| p.is_absolute());
    folder("XDG_DATA_HOME")
        .map(|data| data.join("Trash"))
        .or_else(|| folder("HOME").map(|home| home_trash(&home)))
        .ok_or_else(|| "Cannot locate the home Trash.".into())
}

/// The Trash of the person whose home directory is `home`, when nothing moves their data folder.
pub fn home_trash(home: &Path) -> PathBuf {
    home.join(".local/share/Trash")
}

pub fn trashinfo_name(name: &OsStr) -> OsString {
    let mut info = name.to_os_string();
    info.push(".trashinfo");
    info
}

fn valid_destination(bytes: &[u8]) -> bool {
    let mut parts = bytes.rsplit(|b| *b == b'/');
    matches!(parts.next(), Some(name) if !name.is_empty() && name != b"." && name != b"..")
        && parts.all(|part| part != b"..")
}

pub fn original_path(name: &OsStr, trash: &Path) -> Option<PathBuf> {
    if Path::new(name).file_name() != Some(name) {
        return None;
    }
    let relative = Path::new("info").join(trashinfo_name(name));
    let (file, _) = crate::open_regular_beneath_nofollow(trash, &relative, Some(65536)).ok()?;
    let mut text = Vec::new();
    file.take(65537).read_to_end(&mut text).ok()?;
    if text.len() > 65536 {
        return None;
    }
    let mut lines = text
        .split(|b| *b == b'\n')
        .map(|line| line.strip_suffix(b"\r").unwrap_or(line));
    if lines.next()? != b"[Trash Info]" {
        return None;
    }
    let encoded = lines
        .take_while(|l| !l.starts_with(b"["))
        .find_map(|line| line.strip_prefix(b"Path="))?;
    let bytes = crate::percent_decode_strict(encoded).ok()?;
    if !valid_destination(&bytes) {
        return None;
    }
    let path = PathBuf::from(OsString::from_vec(bytes));
    if path.is_absolute() {
        Some(path)
    } else {
        Some(trash.parent()?.join(path))
    }
}

pub fn move_to_trash_in(src: &Path, trash: &Path) -> Result<PathBuf, String> {
    move_in(src, trash, None, sync_disk)
}

/// Recheck the chosen regular file after reserving each candidate name in the Trash.
pub fn move_file_to_trash_in(file: &FileTarget, trash: &Path) -> Result<PathBuf, String> {
    move_in(file.path(), trash, Some(file), sync_disk)
}

fn move_in(
    src: &Path,
    trash: &Path,
    expected: Option<&FileTarget>,
    sync: impl FnOnce(&Path) -> io::Result<()>,
) -> Result<PathBuf, String> {
    let data = trash
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    crate::ensure_dir(data, 0o700).map_err(|e| format!("Cannot create the data folder: {e}"))?;
    let trash = &data
        .canonicalize()
        .map_err(|e| e.to_string())?
        .join(file_name_of(trash)?);
    let files_dir = trash.join("files");
    let info_dir = trash.join("info");
    for dir in [&files_dir, &info_dir] {
        crate::refuse_symlink_ancestors(dir).map_err(|e| e.to_string())?;
    }
    crate::ensure_dir(&files_dir, 0o700).map_err(|e| format!("Cannot create Trash/files: {e}"))?;
    crate::ensure_dir(&info_dir, 0o700).map_err(|e| format!("Cannot create Trash/info: {e}"))?;
    if is_real_folder(src) && is_ancestor(src, trash) {
        return Err("This folder holds the Trash, so it cannot go in the Trash.".into());
    }

    let name = file_name_of(src)?;
    let original = std::path::absolute(src).map_err(|e| format!("Cannot resolve {}: {e}", src.display()))?;
    let parent = fs::canonicalize(original.parent().ok_or("Missing parent folder.")?).map_err(|e| e.to_string())?;
    if is_ancestor(trash, &parent) {
        return Err("This item is already in the Trash.".into());
    }
    let original = parent.join(name);
    let now: DateTime<Local> = SystemTime::now().into();
    let info_body = format!(
        "[Trash Info]\nPath={}\nDeletionDate={}\n",
        crate::percent_encode_path(&original),
        now.format("%Y-%m-%dT%H:%M:%S")
    );
    let info_for = |dst: &Path| -> io::Result<PathBuf> {
        Ok(info_dir.join(trashinfo_name(file_name_of(dst).map_err(io::Error::other)?)))
    };

    let (dst, copied) = move_into(
        src,
        expected,
        &files_dir,
        name,
        |dst| write_new(&info_for(dst)?, info_body.as_bytes(), std::io::Write::write_all),
        |dst| {
            if let Ok(info) = info_for(dst) {
                let _ = fs::remove_file(info);
            }
        },
    )
    .map_err(|e| format!("Could not move “{}” to Trash: {e}", name.to_string_lossy()))?;

    if let Some(was) = copied {
        replace_original(src, &was, &files_dir, sync).map_err(|e| {
            format!(
                "A copy of “{}” is in the Trash, but the original was not removed: {e}",
                name.to_string_lossy()
            )
        })?;
    }
    Ok(dst)
}

fn write_new(path: &Path, body: &[u8], write: impl FnOnce(&mut fs::File, &[u8]) -> io::Result<()>) -> io::Result<()> {
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    write(&mut file, body).and_then(|()| file.sync_all()).inspect_err(|_| {
        let _ = fs::remove_file(path);
    })
}

pub fn move_to_trash(src: &Path) -> Result<PathBuf, String> {
    move_to_trash_in(src, &trash_root()?)
}

pub fn restore_from_trash_in(trash_file: &Path, trash: &Path) -> Result<PathBuf, String> {
    restore(trash_file, trash, None)
}

/// Restore a move only if the recorded location still matches the file the caller moved.
pub fn undo_move_in(entry: &FileTarget, trash: &Path, original: &Path) -> Result<PathBuf, String> {
    restore(entry.path(), trash, Some((entry, original)))
}

fn restore_parent(parent: &Path) -> io::Result<PathBuf> {
    for ancestor in parent.ancestors() {
        match ancestor.canonicalize() {
            Ok(resolved) => {
                let missing = parent.strip_prefix(ancestor).map_err(io::Error::other)?;
                return Ok(resolved.join(missing));
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::other("Cannot locate the original folder."))
}

fn restore(trash_file: &Path, trash: &Path, expected: Option<(&FileTarget, &Path)>) -> Result<PathBuf, String> {
    crate::open_dir_beneath_nofollow(trash, Path::new("files")).map_err(|e| e.to_string())?;
    let files = trash.join("files");
    if trash_file.parent() != Some(&files)
        && trash_file.parent() != Some(&files.canonicalize().map_err(|e| e.to_string())?)
    {
        return Err("Choose an item in the Trash.".into());
    }
    let name = file_name_of(trash_file)?;
    let info_path = trash.join("info").join(trashinfo_name(name));
    let original =
        original_path(name, trash).ok_or_else(|| "Original location is unknown for this Trash item.".to_string())?;
    if expected.is_some_and(|(_, path)| path != original) {
        return Err("The recorded location changed. Check Trash in Files.".into());
    }
    let parent = original
        .parent()
        .ok_or_else(|| "Invalid original directory.".to_string())?;
    let resolved = restore_parent(parent).map_err(|e| e.to_string())?;
    if expected.is_some() && resolved != parent {
        return Err("The original folder changed. Check Trash in Files.".into());
    }
    if parent.starts_with(trash) || is_ancestor(trash, &resolved) {
        return Err("Cannot restore into the Trash.".into());
    }
    let parent = resolved.as_path();
    crate::refuse_symlink_ancestors(parent).map_err(|e| e.to_string())?;
    fs::create_dir_all(parent).map_err(|e| format!("Cannot recreate parent folder: {e}"))?;
    if is_ancestor(trash, parent) || (is_real_folder(trash_file) && is_ancestor(trash_file, parent)) {
        return Err("Cannot restore into the Trash.".into());
    }
    let orig_name = file_name_of(&original)?;
    let (dst, copied) = move_into(
        trash_file,
        expected.map(|(entry, _)| entry),
        parent,
        orig_name,
        |_| Ok(()),
        |_| {},
    )
    .map_err(|e| format!("Could not restore “{}”: {e}", orig_name.to_string_lossy()))?;
    if let Some(was) = copied {
        replace_original(trash_file, &was, parent, sync_disk).map_err(|e| {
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
    restore_from_trash_in(trash_file, &trash_root()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::os::unix::fs::symlink;

    #[test]
    fn a_file_from_another_disk_stays_until_its_copy_and_record_are_written_out() {
        use std::os::unix::fs::MetadataExt;
        let home = tempfile::tempdir().unwrap();
        let Some(other) = tempfile::tempdir_in("/dev/shm")
            .ok()
            .filter(|dir| dir.path().metadata().unwrap().dev() != home.path().metadata().unwrap().dev())
        else {
            return;
        };
        let trash = home.path().join("Trash");
        let clip = other.path().join("clip.mp4");
        for works in [false, true] {
            fs::write(&clip, b"original").unwrap();
            let name = if works { "clip (copy).mp4" } else { "clip.mp4" };
            let moved = move_in(&clip, &trash, None, |folder| {
                assert_eq!(fs::read(&clip).unwrap(), b"original");
                assert_eq!(fs::read(folder.join(name)).unwrap(), b"original");
                assert!(trash.join("info").join(trashinfo_name(OsStr::new(name))).exists());
                if works {
                    sync_disk(folder)
                } else {
                    Err(io::Error::other("no power"))
                }
            });
            assert_eq!(moved.is_ok(), works);
            assert_eq!(clip.exists(), !works);
        }
    }

    #[test]
    fn a_half_written_trashinfo_does_not_hold_its_name() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let info = root.join("draft.md.trashinfo");
        let failed = write_new(&info, b"[Trash Info]", |file, body| {
            file.write_all(&body[..1])?;
            Err(io::Error::other("disk full"))
        });
        assert!(failed.is_err());
        assert!(!info.exists());
        write_new(&info, b"[Trash Info]", std::io::Write::write_all).unwrap();
        assert_eq!(fs::read_to_string(&info).unwrap(), "[Trash Info]");
    }

    #[test]
    fn restore_preserves_an_occupied_destination_and_reservations() {
        let dir = tempfile::tempdir().unwrap();
        let trash = dir.path().join("Trash");
        let original = dir.path().join("x % #.png");
        fs::write(&original, b"old").unwrap();
        let entry = move_to_trash_in(&original, &trash).unwrap();
        assert!(move_to_trash_in(&entry, &trash).is_err());
        let info = trash.join("info/x % #.png.trashinfo");
        let body = fs::read_to_string(&info).unwrap();
        assert!(body.contains("x%20%25%20%23.png"));
        chrono::NaiveDateTime::parse_from_str(body.lines().last().unwrap(), "DeletionDate=%Y-%m-%dT%H:%M:%S").unwrap();
        fs::write(&original, b"new").unwrap();
        assert!(restore_from_trash_in(&original, &trash).is_err());
        let copy = restore_from_trash_in(&entry, &trash).unwrap();
        assert_eq!(fs::read(copy).unwrap(), b"old");
        assert_eq!(fs::read(original).unwrap(), b"new");
        assert!(!info.exists());
    }

    #[test]
    fn an_undo_accepts_a_canonical_item_under_a_noncanonical_trash_root() {
        let dir = tempfile::tempdir().unwrap();
        let original = dir.path().join("photo");
        let data = dir.path().join("data");
        fs::create_dir(&data).unwrap();
        let trash = data.join("../data/Trash");
        fs::write(&original, b"picture").unwrap();
        let entry = move_to_trash_in(&original, &trash).unwrap().canonicalize().unwrap();
        let restored = undo_move_in(&FileTarget::inspect(&entry).unwrap(), &trash, &original).unwrap();
        assert_eq!(fs::read(restored).unwrap(), b"picture");
    }

    #[test]
    fn a_linked_data_home_supports_move_and_undo() {
        let dir = tempfile::tempdir().unwrap();
        let original = dir.path().join("photo");
        let real = dir.path().join("data");
        fs::create_dir(&real).unwrap();
        let link = dir.path().join("local");
        symlink(&real, &link).unwrap();
        let trash = link.join("share/Trash");
        fs::write(&original, b"photo").unwrap();
        let target = FileTarget::inspect(&original).unwrap();
        let entry = move_file_to_trash_in(&target, &trash).unwrap();
        assert!(real.join("share/Trash/files/photo").exists());
        let entry = FileTarget::inspect(&entry).unwrap();
        assert_eq!(undo_move_in(&entry, &trash, &original).unwrap(), original);
        assert_eq!(fs::read(original).unwrap(), b"photo");
    }

    #[test]
    fn linked_trash_directories_cannot_redirect_a_move() {
        for part in ["Trash", "Trash/files", "Trash/info"] {
            let dir = tempfile::tempdir().unwrap();
            let original = dir.path().join("photo");
            fs::write(&original, b"photo").unwrap();
            let link = dir.path().join(part);
            fs::create_dir_all(link.parent().unwrap()).unwrap();
            let other = dir.path().join("other");
            fs::create_dir(&other).unwrap();
            symlink(&other, link).unwrap();
            assert!(
                move_to_trash_in(&original, &dir.path().join("Trash")).is_err(),
                "{part}"
            );
            assert_eq!(fs::read(original).unwrap(), b"photo");
            assert_eq!(fs::read_dir(other).unwrap().count(), 0);
        }
    }

    #[test]
    fn another_apps_original_location_can_use_a_link_but_cannot_point_back_into_trash() {
        let dir = tempfile::tempdir().unwrap();
        let original = dir.path().join("photo");
        let trash = dir.path().join("Trash");
        fs::write(&original, b"photo").unwrap();
        let entry = move_to_trash_in(&original, &trash).unwrap();
        let link = dir.path().join("photos");
        let destination = link.join("album/photo");
        let info = trash.join("info/photo.trashinfo");
        fs::write(
            &info,
            format!("[Trash Info]\nPath={}\n", crate::percent_encode_path(&destination)),
        )
        .unwrap();
        symlink(&trash, &link).unwrap();
        assert!(restore_from_trash_in(&entry, &trash).is_err());
        assert!(entry.exists() && info.exists() && !trash.join("album").exists());
        fs::remove_file(&link).unwrap();
        let actual = dir.path().join("pictures");
        fs::create_dir(&actual).unwrap();
        symlink(&actual, &link).unwrap();
        let restored = restore_from_trash_in(&entry, &trash).unwrap();
        assert_eq!(fs::read(restored).unwrap(), b"photo");
        assert_eq!(fs::read(destination).unwrap(), b"photo");
    }

    #[test]
    fn undo_refuses_a_redirected_original_directory() {
        let dir = tempfile::tempdir().unwrap();
        let parent = dir.path().join("photos");
        fs::create_dir(&parent).unwrap();
        let original = parent.join("photo");
        let trash = dir.path().join("Trash");
        fs::write(&original, b"photo").unwrap();
        let entry = move_to_trash_in(&original, &trash).unwrap();
        let target = FileTarget::inspect(&entry).unwrap();
        fs::remove_dir(&parent).unwrap();
        symlink(dir.path(), &parent).unwrap();
        assert!(undo_move_in(&target, &trash, &original).is_err());
        assert!(entry.exists() && !original.exists());
    }

    #[test]
    fn malformed_or_redirected_metadata_keeps_the_item_in_trash() {
        let dir = tempfile::tempdir().unwrap();
        let trash = dir.path().join("Trash");
        let original = dir.path().join("photo");
        fs::write(&original, b"photo").unwrap();
        let entry = move_to_trash_in(&original, &trash).unwrap();
        let info = trash.join("info/photo.trashinfo");
        for path in ["%2e%2e/here", "dir/../here", "%00", "abc%xx", "dir/", "dir/.", ""] {
            fs::write(&info, format!("[Trash Info]\nPath={path}\n")).unwrap();
            assert!(restore_from_trash_in(&entry, &trash).is_err());
            assert!(info.exists() && entry.exists());
        }
        let different = dir.path().join("elsewhere");
        fs::write(
            &info,
            format!("[Trash Info]\nPath={}\n", crate::percent_encode_path(&different)),
        )
        .unwrap();
        assert!(undo_move_in(&FileTarget::inspect(&entry).unwrap(), &trash, &original).is_err());
        assert!(entry.exists() && !different.exists());
        fs::rename(&info, dir.path().join("redirect")).unwrap();
        std::os::unix::fs::symlink(dir.path().join("redirect"), &info).unwrap();
        assert!(restore_from_trash_in(&entry, &trash).is_err());
        assert!(entry.exists());
    }
}

#[cfg(kani)]
mod proofs {
    /// Every decoded five-byte destination with a parent segment or no leaf is refused.
    /// All byte values, no assumptions or stubs. Six splits at most, unwind eight.
    #[kani::proof]
    #[kani::unwind(8)]
    fn rejects_parent_traversal_and_missing_leaf() {
        let path: [u8; 5] = kani::any();
        if super::valid_destination(&path) {
            assert!(path[4] != b'/');
            assert!(path[0..3] != *b"../");
            assert!(path[0..4] != *b"/../");
            assert!(path[1..5] != *b"/../");
            assert!(path[2..5] != *b"/..");
            assert!(path[3..5] != *b"/.");
        }
    }
}
