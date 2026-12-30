use super::super::entries::{Ignores, changed, vanished};
use super::rules::{Found, Within, find};
use super::stage::DIRECTORY;
use super::{File, Path, PathBuf, Progress, Result};
use rustix::fs::{AtFlags, Dir, Mode, Stat, openat, statat};
use std::ffi::OsStr;
use std::fs::Metadata;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;

const LISTINGS: usize = 5;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Stamp {
    place: (u64, u64, u32),
    size: u64,
    changed: (i64, i64),
}

impl From<&Metadata> for Stamp {
    fn from(meta: &Metadata) -> Self {
        Self {
            place: (meta.dev(), meta.ino(), meta.mode()),
            size: meta.len(),
            changed: (meta.ctime(), meta.ctime_nsec()),
        }
    }
}

impl From<&Stat> for Stamp {
    fn from(stat: &Stat) -> Self {
        Self {
            place: (stat.st_dev, stat.st_ino, stat.st_mode),
            size: stat.st_size as u64,
            changed: (stat.st_ctime, stat.st_ctime_nsec as i64),
        }
    }
}

pub(super) struct Seen {
    stamp: Stamp,
    listed: Option<Listed>,
}

#[derive(Clone, Copy)]
pub(super) struct Listed {
    pub(super) within: Within,
    pub(super) again: bool,
}

impl Seen {
    pub(super) fn file(meta: &Metadata) -> Self {
        Self {
            stamp: meta.into(),
            listed: None,
        }
    }

    pub(super) fn folder(meta: &Metadata, listed: Listed) -> Self {
        Self {
            stamp: meta.into(),
            listed: Some(listed),
        }
    }
}

pub(super) fn confirm(root: &File, progress: &Progress<'_>) -> Result<()> {
    for (path, seen) in &progress.seen {
        progress.check()?;
        let name = if path.as_os_str().is_empty() {
            Path::new(".")
        } else {
            path
        };
        let now = Stamp::from(&statat(root, name, AtFlags::SYMLINK_NOFOLLOW).map_err(vanished)?);
        if now == seen.stamp && !seen.listed.is_some_and(|listed| listed.again) {
            continue;
        }
        let same_files = match seen.listed {
            Some(listed) if now.place == seen.stamp.place => !gained(root, path, listed.within, progress)?,
            _ => false,
        };
        if !same_files {
            return Err(changed());
        }
    }
    Ok(())
}

fn gained(root: &File, folder: &Path, within: Within, progress: &Progress<'_>) -> Result<bool> {
    let mut ignores = Ignores::default();
    if let Some(rules) = &progress.info_exclude {
        ignores.add(Path::new(""), rules)?;
    }
    let mut dir = root.try_clone()?;
    let mut at = PathBuf::new();
    ignores.read(&dir, &at)?;
    for part in folder {
        dir = openat(&dir, part, DIRECTORY, Mode::empty()).map_err(vanished)?.into();
        at.push(part);
        ignores.read(&dir, &at)?;
    }
    for _ in 0..LISTINGS {
        let before = Stamp::from(&dir.metadata()?);
        if gives_more(&dir, folder, &ignores, within, progress)? {
            return Ok(true);
        }
        if Stamp::from(&dir.metadata()?) == before {
            return Ok(false);
        }
    }
    Ok(true)
}

fn gives_more(dir: &File, folder: &Path, ignores: &Ignores, within: Within, progress: &Progress<'_>) -> Result<bool> {
    for entry in Dir::read_from(dir)? {
        progress.check()?;
        let entry = entry?;
        let name = OsStr::from_bytes(entry.file_name().to_bytes());
        let path = folder.join(name);
        if name == "." || name == ".." || progress.seen.contains_key(&path) {
            continue;
        }
        if matches!(
            find(progress, ignores, dir, &path, within)?,
            Found::Folder(..) | Found::File(..)
        ) {
            return Ok(true);
        }
    }
    Ok(false)
}
