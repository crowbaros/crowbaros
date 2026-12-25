use super::super::entries::{READ_FILE, changed, open_entry};
use super::files::{copy_file, is_executable};
use super::limits::{Limits, PathRules};
use super::seen::{self, Seen};
use super::stage::{DIRECTORY, PRIVATE};
use super::{
    CopyFolder, CopySource, CopyStart, CopyTask, File, Path, PathBuf, Progress, ProjectError, Result, failure, shown,
};
use rustix::fs::{AtFlags, Dir, FileType, Mode, mkdirat, openat, statat};
use rustix::io::Errno;
use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::fs::Metadata;
use std::io::{BufRead, BufReader, ErrorKind};
use std::os::unix::ffi::OsStrExt;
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
#[derive(Clone, Copy, Debug)]
pub struct SettingsFiles {
    /// Paths from the working folder. A folder stands for every file in it.
    pub names: &'static [&'static str],
    /// Files and folders of the project that the kind follows by itself, with
    /// what they add as well as what they limit.
    pub loads: &'static [&'static str],
    pub above: SettingsAbove,
    /// Reads the rules in such a file that deny something or ask first, or
    /// none when it can't. Absent for a kind whose rules name no paths.
    pub limits: Option<Limits>,
}

/// Where the person keeps their own settings of a harness.
#[derive(Clone, Debug)]
pub struct PersonSettings {
    /// What `~` means in them.
    pub home: PathBuf,
    /// Files and folders of files. Some may be missing.
    pub files: Vec<PathBuf>,
}

impl SettingsFiles {
    pub const NONE: Self = Self {
        names: &[],
        loads: &[],
        above: SettingsAbove::Never,
        limits: None,
    };
}

enum Found {
    Missing,
    File(File, Metadata),
    Folder(File),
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
            (FileType::Directory, last) => {
                dir = open_entry(&dir, part, DIRECTORY, &stat)?.0;
                if last {
                    return Ok(Found::Folder(dir));
                }
            }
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

fn refused(file: &Path, task: &CopyTask) -> ProjectError {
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

fn collect(
    root: &File,
    path: &Path,
    task: &CopyTask,
    progress: &mut Progress<'_>,
    files: &mut Vec<PathBuf>,
) -> Result<()> {
    progress.visit(path)?;
    match look(root, path)? {
        Found::Missing => {}
        Found::File(..) => files.push(path.to_owned()),
        Found::Other => return Err(refused(path, task)),
        Found::Folder(dir) => {
            let mut names = BTreeSet::new();
            for entry in Dir::read_from(&dir)? {
                names.insert(OsStr::from_bytes(entry?.file_name().to_bytes()).to_owned());
            }
            for name in names.iter().filter(|name| *name != "." && *name != "..") {
                collect(root, &path.join(name), task, progress, files)?;
            }
        }
    }
    Ok(())
}

pub(super) fn found(
    root: &File,
    source: &CopySource,
    copies: &Path,
    progress: &mut Progress<'_>,
) -> Result<Vec<PathBuf>> {
    let Some(task) = &source.task else {
        return Ok(Vec::new());
    };
    let reads = task.settings.above;
    let copy = copies.join("copy");
    let around_copy: BTreeSet<_> = above(&copy, reads).collect();
    let (kept, lost): (Vec<_>, Vec<_>) =
        above(Path::new(&source.project.path), reads).partition(|folder| around_copy.contains(folder));
    let mut files = Vec::new();
    for name in task.settings.names.iter().map(Path::new) {
        for folder in between(source.read(), &task.from) {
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
        collect(root, name, task, progress, &mut files)?;
    }
    let left_out = |file: &&PathBuf| progress.request.exclude.iter().any(|path| file.starts_with(path));
    if let Some(file) = files.iter().find(left_out) {
        return Err(refused(file, task));
    }
    for left_out in progress.request.exclude.iter().map(Path::new) {
        let is_loaded = task.settings.loads.iter().any(|name| left_out.starts_with(name));
        if is_loaded && !matches!(look(root, left_out)?, Found::Missing) {
            return Err(refused(left_out, task));
        }
    }
    if let Some(limits) = task.settings.limits {
        check_rules(source, task, limits, (root, &files), &kept)?;
    }
    Ok(files)
}

fn check_rules(
    source: &CopySource,
    task: &CopyTask,
    limits: Limits,
    (root, files): (&File, &[PathBuf]),
    kept: &[&Path],
) -> Result<()> {
    let rules = PathRules::new(&source.read().path, &task.person.home, limits);
    for path in files {
        if let Found::File(file, _) = look(root, path)? {
            rules.check(path, &file)?;
        }
    }
    let around = kept
        .iter()
        .flat_map(|folder| task.settings.names.iter().map(|name| folder.join(name)));
    for path in around.chain(task.person.files.iter().cloned()) {
        rules.check_at(&path)?;
    }
    Ok(())
}

fn same(root: &File, dest: &File, path: &Path, progress: &Progress<'_>) -> Result<bool> {
    let (Found::File(ours, before), Found::File(copied, after)) = (look(root, path)?, look(dest, path)?) else {
        return Ok(false);
    };
    if before.len() != after.len() || !progress.ignores_modes && is_executable(&before) != is_executable(&after) {
        return Ok(false);
    }
    let (mut ours, mut copied) = (BufReader::new(ours), BufReader::new(copied));
    loop {
        progress.check()?;
        let (left, right) = (ours.fill_buf()?, copied.fill_buf()?);
        let len = left.len().min(right.len());
        if len == 0 || left[..len] != right[..len] {
            return Ok(left.is_empty() && right.is_empty());
        }
        ours.consume(len);
        copied.consume(len);
    }
}

fn cannot_start(file: &Path, folder: &CopyFolder, is_missing: bool, task: &CopyTask) -> ProjectError {
    let file = shown(file).unwrap_or("A settings file");
    let folder = shown(Path::new(&folder.path)).unwrap_or("this folder");
    let differs = if is_missing {
        "is not in"
    } else {
        "differs from the one in"
    };
    failure(&format!(
        "A copy can’t start there. {file} {differs} {folder}, and {} follows it. Leave out start.",
        task.harness
    ))
}

pub(super) fn confirm(
    settings: &[PathBuf],
    root: &File,
    source: &CopySource,
    copies: &Path,
    dest: &File,
    progress: &mut Progress<'_>,
) -> Result<()> {
    let Some(task) = &source.task else {
        return Ok(());
    };
    if found(root, source, copies, progress)? != settings {
        return Err(changed());
    }
    for path in settings {
        if !same(root, dest, path, progress)? {
            seen::confirm(root, progress)?;
            return Err(refused(path, task));
        }
    }
    if task.acts_freely {
        return Ok(());
    }
    let mut loaded = Vec::new();
    for name in task.settings.loads.iter().map(Path::new) {
        collect(dest, name, task, progress, &mut loaded)?;
    }
    for path in &loaded {
        if !same(root, dest, path, progress)? {
            seen::confirm(root, progress)?;
            if progress.request.start == CopyStart::Current {
                return Err(refused(path, task));
            }
            let is_missing = matches!(look(root, path)?, Found::Missing);
            return Err(cannot_start(path, source.read(), is_missing, task));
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

pub(super) fn copy(settings: &[PathBuf], root: &File, dest: &File, progress: &mut Progress<'_>) -> Result<()> {
    for path in settings {
        let Found::File(file, meta) = look(root, path)? else {
            return Err(changed());
        };
        let name = path.file_name().unwrap_or(OsStr::new(""));
        progress.seen.insert(path.clone(), Seen::file(&meta));
        copy_file(progress, path, file, &meta, &folder_for(dest, path)?, name)?;
    }
    Ok(())
}
