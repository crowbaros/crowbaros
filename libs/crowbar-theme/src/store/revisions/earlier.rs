// SPDX-License-Identifier: MIT
//! Keeps what an earlier version saved. The folder is written once and never read again.

use super::{
    ACTIVE_FILE_NAME, SavedAppearance,
    backdrop::{PREFIX as PICTURE_PREFIX, Picture, SUFFIX as PICTURE_SUFFIX, saved_header},
    files, invalid,
};
use rustix::fs::{AtFlags, CWD, RenameFlags, renameat_with, unlinkat};
use std::{
    ffi::OsStr,
    fs, io,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};

/// Where the first save of this version puts the files of the one before.
pub const EARLIER_DIRECTORY: &str = "earlier-version";
const REVISION_PREFIX: &str = "revision-";
const REVISION_SUFFIX: &str = ".json";
const UNREADABLE: [&str; 3] = [
    "active.unreadable.json",
    "active.unreadable-2.json",
    "active.unreadable-3.json",
];

/// The files of the version 2 record that is still the saved desktop.
pub(super) struct Record {
    pub(super) head: Vec<u8>,
    pub(super) id: String,
    pub(super) bytes: Vec<u8>,
}

pub(super) fn revision_name(id: &str) -> String {
    format!("{REVISION_PREFIX}{id}{REVISION_SUFFIX}")
}

fn id<'a>(name: &'a OsStr, prefix: &str, suffix: &str) -> Option<&'a str> {
    let id = name.to_str()?.strip_prefix(prefix)?.strip_suffix(suffix)?;
    files::valid_digest(id).then_some(id)
}

fn is_revision(name: &OsStr) -> bool {
    id(name, REVISION_PREFIX, REVISION_SUFFIX).is_some()
}

fn is_picture(name: &OsStr) -> bool {
    id(name, PICTURE_PREFIX, PICTURE_SUFFIX).is_some()
}

fn objects(dir: &Path, wanted: fn(&OsStr) -> bool) -> io::Result<Vec<PathBuf>> {
    let mut found = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        if wanted(&entry.file_name()) && entry.file_type()?.is_file() {
            found.push(entry.path());
        }
    }
    Ok(found)
}

fn folder(dir: &Path) -> io::Result<PathBuf> {
    let folder = dir.join(EARLIER_DIRECTORY);
    crowbar_fs::ensure_dir(&folder, 0o700)?;
    if !folder.symlink_metadata()?.is_dir() {
        return Err(invalid("The folder for earlier appearance files is not a folder."));
    }
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o700))?;
    Ok(folder)
}

/// The name holds the digest of the contents, so a file of the same length is the same file.
fn is_kept(kept: &Path, source: &Path) -> io::Result<bool> {
    match kept.symlink_metadata() {
        Ok(meta) if meta.is_file() && meta.len() == source.symlink_metadata()?.len() => Ok(true),
        Ok(_) => Err(invalid(
            "The folder for earlier appearance files holds a different file.",
        )),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

fn move_into(folder: &Path, path: &Path) -> io::Result<()> {
    let Some(name) = path.file_name() else { return Ok(()) };
    let kept = folder.join(name);
    if is_kept(&kept, path)? {
        fs::remove_file(path)
    } else {
        fs::rename(path, kept)
    }
}

/// Copy the saved version 2 desktop and move the rest of its files, so that until the new
/// record is published the old one can still be read.
pub(super) fn keep(dir: &Path, record: &Record, saved: &SavedAppearance) -> io::Result<()> {
    let folder = folder(dir)?;
    let shown = saved.desktop.wallpaper.picture.as_ref().map(Picture::filename);
    for path in objects(dir, is_picture)? {
        if path.file_name().and_then(OsStr::to_str) != shown.as_deref() {
            move_into(&folder, &path)?;
        }
    }
    if let Some(name) = shown
        && dir.join(&name).symlink_metadata().is_ok_and(|meta| meta.is_file())
        && !is_kept(&folder.join(&name), &dir.join(&name))?
    {
        let copy = tempfile::NamedTempFile::new_in(&folder)?;
        fs::copy(dir.join(&name), copy.path())?;
        copy.as_file().sync_all()?;
        copy.persist(folder.join(&name))?;
    }
    let current = revision_name(&record.id);
    for path in objects(dir, is_revision)? {
        if path.file_name() != Some(OsStr::new(&current)) {
            move_into(&folder, &path)?;
        }
    }
    files::replace(&folder.join(&current), &record.bytes)?;
    files::replace(&folder.join(ACTIVE_FILE_NAME), &record.head)
}

/// Move everything that a record nobody can read may have named.
pub(super) fn set_aside(dir: &Path) -> io::Result<()> {
    let found = [objects(dir, is_picture)?, objects(dir, is_revision)?].concat();
    if found.is_empty() {
        return Ok(());
    }
    let folder = folder(dir)?;
    for path in found {
        move_into(&folder, &path)?;
    }
    fs::File::open(&folder)?.sync_all()
}

/// Keep an unreadable record beside the new one. Once every name is taken the newest gives way.
pub(super) fn rename_unreadable(dir: &Path) -> io::Result<()> {
    let active = dir.join(ACTIVE_FILE_NAME);
    for name in UNREADABLE {
        match renameat_with(CWD, &active, CWD, dir.join(name), RenameFlags::NOREPLACE) {
            Err(rustix::io::Errno::EXIST) => (),
            Err(rustix::io::Errno::NOENT) => return Ok(()),
            result => return Ok(result?),
        }
    }
    let newest = UNREADABLE
        .map(|name| dir.join(name))
        .into_iter()
        .filter(|path| path.symlink_metadata().is_ok_and(|meta| !meta.is_dir()))
        .max_by_key(|path| path.symlink_metadata().and_then(|meta| meta.modified()).ok())
        .ok_or_else(|| invalid("Move the unreadable appearance files aside and try again."))?;
    Ok(renameat_with(CWD, active, CWD, newest, RenameFlags::EXCHANGE)?)
}

/// Remove the pictures that neither the new record nor the one it replaced names, and finish
/// setting an earlier version aside if that was interrupted.
pub(super) fn prune(dir: &Path, saved: [&SavedAppearance; 2]) -> io::Result<()> {
    let left = objects(dir, is_revision)?;
    if !left.is_empty() {
        let folder = folder(dir)?;
        for path in left {
            move_into(&folder, &path)?;
        }
    }
    let named: Vec<String> = saved
        .into_iter()
        .flat_map(|record| [Some(&record.desktop), record.previous.as_ref()])
        .flatten()
        .filter_map(|desktop| Some(desktop.wallpaper.picture.as_ref()?.filename()))
        .collect();
    let handle = fs::File::open(dir)?;
    for path in objects(dir, is_picture)? {
        if let Some(name) = path.file_name()
            && !named.iter().any(|kept| OsStr::new(kept) == name)
            && saved_header(&path).is_ok()
        {
            unlinkat(&handle, name, AtFlags::empty())?;
        }
    }
    Ok(())
}
