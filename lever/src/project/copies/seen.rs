use super::super::entries::{Ignores, changed, vanished};
use super::stage::DIRECTORY;
use super::{File, Path, PathBuf, Progress, Result, below};
use rustix::fs::{AtFlags, Dir, FileType, Mode, Stat, openat, statat};
use rustix::io::Errno;
use std::ffi::OsStr;
use std::fs::Metadata;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;

const LISTINGS: usize = 5;

#[derive(Clone, Copy, PartialEq, Eq)]
struct Stamp {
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
    only_tracked: Option<bool>,
}

impl Seen {
    pub(super) fn file(meta: &Metadata) -> Self {
        Self {
            stamp: meta.into(),
            only_tracked: None,
        }
    }

    pub(super) fn folder(meta: &Metadata, only_tracked: bool) -> Self {
        Self {
            stamp: meta.into(),
            only_tracked: Some(only_tracked),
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
        if now == seen.stamp {
            continue;
        }
        let same_files = match seen.only_tracked {
            Some(only_tracked) if now.place == seen.stamp.place => !gained(root, path, only_tracked, progress)?,
            _ => false,
        };
        if !same_files {
            return Err(changed());
        }
    }
    Ok(())
}

fn gained(root: &File, folder: &Path, only_tracked: bool, progress: &Progress<'_>) -> Result<bool> {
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
        if gives_more(&dir, folder, &ignores, only_tracked, progress)? {
            return Ok(true);
        }
        if Stamp::from(&dir.metadata()?) == before {
            return Ok(false);
        }
    }
    Ok(true)
}

fn gives_more(
    dir: &File,
    folder: &Path,
    ignores: &Ignores,
    only_tracked: bool,
    progress: &Progress<'_>,
) -> Result<bool> {
    for entry in Dir::read_from(dir)? {
        progress.check()?;
        let entry = entry?;
        let name = OsStr::from_bytes(entry.file_name().to_bytes());
        let path = folder.join(name);
        if name == "."
            || name == ".."
            || progress.seen.contains_key(&path)
            || progress.excluded.values().any(|paths| paths.contains(&path))
        {
            continue;
        }
        let kind = match statat(dir, name, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(stat) => FileType::from_raw_mode(stat.st_mode),
            Err(Errno::NOENT) => continue,
            Err(error) => return Err(error.into()),
        };
        if below(&progress.tracked, &path, kind)
            || !only_tracked && progress.reason(&path).is_none() && !ignores.matched(&path, kind == FileType::Directory)
        {
            return Ok(true);
        }
    }
    Ok(false)
}
