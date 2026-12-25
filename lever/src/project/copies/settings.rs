use super::super::entries::{READ_FILE, changed, open_entry};
use super::files::copy_file;
use super::seen::Seen;
use super::stage::{DIRECTORY, PRIVATE};
use super::{CopyFolder, CopySource, CopyTask, CreateProjectCopy, File, Path, Progress, Result, failure, shown};
use rustix::fs::{AtFlags, FileType, Mode, mkdirat, openat, statat};
use rustix::io::Errno;
use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::fs::Metadata;
use std::io::ErrorKind;
use std::os::unix::fs::MetadataExt;

/// How far above the working folder a harness kind reads a settings file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingsAbove {
    Never,
    /// Up to the top of the Git repository around the working folder.
    Repository,
    /// As `Repository`, and up to `/` outside a repository.
    RepositoryOrRoot,
}

/// The files of a project whose settings can limit what a harness kind does
/// there. It reads them by itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SettingsFiles {
    /// Paths from the working folder.
    pub names: &'static [&'static str],
    pub above: SettingsAbove,
}

impl SettingsFiles {
    pub const NONE: Self = Self {
        names: &[],
        above: SettingsAbove::Never,
    };
}

enum Found {
    Missing,
    File(File, Metadata),
    Other,
}

fn look(root: &File, path: &Path) -> Result<Found> {
    let device = root.metadata()?.dev();
    let mut dir = root.try_clone()?;
    let mut parts = path.iter().peekable();
    while let Some(part) = parts.next() {
        let stat = match statat(&dir, part, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(stat) => stat,
            Err(Errno::NOENT) => return Ok(Found::Missing),
            Err(error) => return Err(error.into()),
        };
        match (FileType::from_raw_mode(stat.st_mode), parts.peek().is_none()) {
            _ if stat.st_dev != device => return Ok(Found::Other),
            (FileType::Directory, false) => dir = open_entry(&dir, part, DIRECTORY, &stat)?.0,
            (FileType::RegularFile, true) if stat.st_nlink == 1 => {
                let (file, meta) = open_entry(&dir, part, READ_FILE, &stat)?;
                return Ok(Found::File(file, meta));
            }
            (FileType::RegularFile, true) if stat.st_nlink == 0 => return Err(changed()),
            (FileType::RegularFile, false) => return Ok(Found::Missing),
            _ => return Ok(Found::Other),
        }
    }
    Ok(Found::Other)
}

fn refused(file: &Path, task: &CopyTask) -> super::ProjectError {
    failure(&format!(
        "A copy can’t take {}, which can limit what {} may do here. Work in the folder, or ask the person.",
        shown(file).unwrap_or("a settings file"),
        task.harness
    ))
}

fn between<'a>(root: &'a CopyFolder, from: &'a CopyFolder) -> impl Iterator<Item = &'a Path> {
    Path::new(&from.path)
        .strip_prefix(&root.path)
        .into_iter()
        .flat_map(Path::ancestors)
        .filter(|path| !path.as_os_str().is_empty())
}

fn above(folder: &Path, reads: SettingsAbove) -> impl Iterator<Item = &Path> {
    let is_top = |folder: &&Path| folder.join(".git").symlink_metadata().is_ok();
    let top = match (reads, folder.ancestors().find(is_top)) {
        (SettingsAbove::Never, _) | (SettingsAbove::Repository, None) => folder,
        (SettingsAbove::RepositoryOrRoot, None) => Path::new("/"),
        (_, Some(top)) => top,
    };
    folder.ancestors().skip(1).take_while(move |at| at.starts_with(top))
}

fn is_missing(path: &Path) -> bool {
    path.symlink_metadata()
        .is_err_and(|error| matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory))
}

pub(super) fn found(
    root: &File,
    source: &CopySource,
    copies: &Path,
    request: &CreateProjectCopy,
) -> Result<Vec<&'static Path>> {
    let Some(task) = &source.task else {
        return Ok(Vec::new());
    };
    let reads = task.settings.above;
    let copy = copies.join("copy");
    let kept: BTreeSet<_> = above(&copy, reads).collect();
    let lost: Vec<_> = above(Path::new(&source.project.path), reads)
        .filter(|folder| !kept.contains(folder))
        .collect();
    let mut files = Vec::new();
    for name in task.settings.names.iter().map(Path::new) {
        for folder in task.from.iter().flat_map(|from| between(source.read(), from)) {
            let path = folder.join(name);
            if !matches!(look(root, &path)?, Found::Missing) {
                return Err(refused(&path, task));
            }
        }
        if let Some(path) = lost
            .iter()
            .map(|folder| folder.join(name))
            .find(|path| !is_missing(path))
        {
            return Err(refused(&path, task));
        }
        match look(root, name)? {
            Found::Missing => {}
            Found::File(..) if !request.exclude.iter().any(|left_out| name.starts_with(left_out)) => files.push(name),
            _ => return Err(refused(name, task)),
        }
    }
    Ok(files)
}

pub(super) fn confirm(
    settings: &[&'static Path],
    root: &File,
    source: &CopySource,
    copies: &Path,
    dest: &File,
    request: &CreateProjectCopy,
) -> Result<()> {
    if found(root, source, copies, request)? != settings {
        return Err(changed());
    }
    for name in settings {
        if let (Some(task), false) = (&source.task, matches!(look(dest, name)?, Found::File(..))) {
            return Err(refused(name, task));
        }
    }
    Ok(())
}

fn folder_for(dest: &File, path: &Path) -> Result<File> {
    let mut dir = dest.try_clone()?;
    for part in path.parent().into_iter().flatten() {
        if let Err(error) = mkdirat(&dir, part, PRIVATE)
            && error != Errno::EXIST
        {
            return Err(error.into());
        }
        dir = openat(&dir, part, DIRECTORY, Mode::empty())?.into();
    }
    Ok(dir)
}

pub(super) fn copy(settings: &[&'static Path], root: &File, dest: &File, progress: &mut Progress<'_>) -> Result<()> {
    for path in settings {
        let Found::File(file, meta) = look(root, path)? else {
            return Err(changed());
        };
        let name = path.file_name().unwrap_or(OsStr::new(""));
        progress.seen.insert(path.to_path_buf(), Seen::file(&meta));
        copy_file(progress, path, file, &meta, &folder_for(dest, path)?, name)?;
    }
    Ok(())
}
