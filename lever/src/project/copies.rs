mod files;
mod git;
mod stage;
#[cfg(test)]
mod tests;

use super::ProjectError;
use super::entries::{Ignores, excluded_name};
use crowbar_fs::open_dir_beneath_nofollow;
use crowbar_protocol::lever::{
    CopyExclusion, CopyExclusions, CopyFolder, CopyStart, CopyUser, CreateProjectCopy, DirectoryIdentity, LaunchCopy,
    ProjectCopy, ProjectCopyStatus, same_folder,
};
pub(super) use git::{info_exclude, starts};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime};

pub(crate) const TIME_LIMIT: Duration = Duration::from_secs(120);
pub(crate) const TIMEOUT: &str = "The copy took more than two minutes. Try again or choose another place to work.";
const NO_SPACE: &str =
    "There is not enough free space for this copy. Free some space and try again, or choose another place to work.";
const MAX_ENTRIES: usize = 150_000;
const MAX_DEPTH: usize = 64;
const MAX_BYTES: u64 = 4 * 1024 * 1024 * 1024;
const MAX_FILE: u64 = 1024 * 1024 * 1024;
const MAX_PATH: usize = 4096;
const MAX_PATH_BYTES: usize = 32 * 1024 * 1024;

type Result<T> = std::result::Result<T, ProjectError>;

pub(crate) enum CopyPlan {
    New { source: CopyFolder, state: PathBuf },
    Existing(Box<ProjectCopy>),
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct CopyPage {
    pub(crate) copies: Vec<ProjectCopy>,
    pub(crate) before: Option<String>,
}

#[derive(Clone)]
pub(crate) struct CopyLimits {
    revision: u64,
    allowed: Option<Vec<String>>,
}

impl CopyLimits {
    pub(crate) fn new(revision: u64, allowed: Option<Vec<String>>) -> Self {
        Self { revision, allowed }
    }

    pub(crate) fn unchecked() -> ProjectError {
        ProjectError::Filesystem(
            "Lever could not check which harnesses this copy allows. Check the project’s folders and try again.".into(),
        )
    }

    pub(crate) fn permits(&self, revision: u64, instance: &str) -> Result<bool> {
        if self.revision != revision {
            return Err(Self::unchecked());
        }
        let named = |ids: &Vec<String>| ids.iter().any(|id| id == instance);
        Ok(self.allowed.as_ref().is_none_or(named))
    }
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct CopyUse {
    pub(crate) used_by: Option<CopyUser>,
    pub(crate) held: bool,
}

fn invalid(message: &str) -> ProjectError {
    ProjectError::Invalid(message.into())
}

fn failure(message: &str) -> ProjectError {
    ProjectError::Filesystem(message.into())
}

impl From<io::Error> for ProjectError {
    fn from(error: io::Error) -> Self {
        Self::Filesystem(match error.kind() {
            io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => NO_SPACE.into(),
            _ => format!("Could not prepare the project copy. {error}"),
        })
    }
}

impl From<rustix::io::Errno> for ProjectError {
    fn from(error: rustix::io::Errno) -> Self {
        io::Error::from(error).into()
    }
}

fn text(value: &str, limit: usize) -> bool {
    !value.trim().is_empty() && value.len() <= limit && !value.contains(char::is_control)
}

fn relative(path: &str) -> bool {
    text(path, MAX_PATH) && path.split('/').all(|part| !matches!(part, "" | "." | ".."))
}

pub(crate) fn valid_id(value: &str) -> bool {
    text(value, 128)
}

pub(crate) fn launch_start(options: &LaunchCopy) -> Result<CopyStart> {
    match (&options.start, options.base_ref.as_deref(), options.start_from_origin) {
        (start, None, false) => Ok(start.clone().unwrap_or_default()),
        (None, None, true) => Ok(CopyStart::RemoteDefault),
        (None, Some(reference), false) => {
            if reference == "HEAD" || (reference.len() == 40 && reference.bytes().all(|b| b.is_ascii_hexdigit())) {
                Ok(CopyStart::Revision(reference.into()))
            } else {
                Ok(CopyStart::Branch(
                    reference.strip_prefix("refs/heads/").unwrap_or(reference).into(),
                ))
            }
        }
        _ => Err(invalid(
            "Choose one starting point with start, base_ref or start_from_origin.",
        )),
    }
}

pub(crate) fn validate(request: &CreateProjectCopy) -> Result<()> {
    if !valid_id(&request.project)
        || !valid_id(&request.key)
        || request
            .folder
            .as_deref()
            .is_some_and(|p| !text(p, MAX_PATH) || !Path::new(p).is_absolute())
    {
        return Err(invalid(
            "Choose a project, a registered folder and a request key of up to 128 bytes.",
        ));
    }
    if request.branch.as_deref().is_some_and(|b| !text(b, 200))
        || matches!(&request.start, CopyStart::Branch(b) | CopyStart::Revision(b) if !text(b,200))
    {
        return Err(invalid("Use a branch or revision name of up to 200 bytes."));
    }
    if request.exclude.len() > 32
        || request.exclude.iter().any(|p| !relative(p))
        || request.exclude.iter().map(String::len).sum::<usize>() > MAX_PATH
    {
        return Err(invalid(
            "Exclude up to 32 relative paths (4 KiB in total) without dot or parent components.",
        ));
    }
    Ok(())
}

fn identity(folder: &File) -> io::Result<String> {
    DirectoryIdentity::of(folder).map(|identity| identity.0)
}

fn open_folder(path: &Path) -> io::Result<File> {
    let relative = path.strip_prefix("/").map_err(io::Error::other)?;
    open_dir_beneath_nofollow(Path::new("/"), relative)
}

pub(crate) fn verify(folder: &CopyFolder) -> Result<File> {
    let check = || -> io::Result<File> {
        let file = open_folder(Path::new(&folder.path))?;
        if !same_folder(&folder.identity, &identity(&file)?) {
            return Err(io::Error::other("folder identity changed"));
        }
        Ok(file)
    };
    check().map_err(|_| {
        failure(&format!(
            "The folder is missing or was replaced. Check {}.",
            folder.path
        ))
    })
}

pub(crate) fn inspect(copy: ProjectCopy, taken: CopyUse) -> ProjectCopyStatus {
    ProjectCopyStatus {
        source_available: verify(&copy.source).is_ok(),
        working_available: verify(&copy.working).is_ok(),
        used_by: taken.used_by,
        held: taken.held,
        copy,
    }
}

pub(crate) fn used_through_alias(copy: &ProjectCopy, paths: &BTreeSet<String>) -> bool {
    paths.iter().any(|path| {
        Path::new(path)
            .canonicalize()
            .is_ok_and(|real| real.starts_with(&copy.working.path))
    })
}

fn publish_recorded(copy: &ProjectCopy) -> Result<()> {
    let mut stage = stage::Stage::reopen(copy)?;
    if let Some(git) = &copy.git {
        git::verify_branch(&stage.staging_path(), &git.branch)?;
    }
    verify(&copy.source)?;
    stage.publish()
}

pub(crate) fn recover(copy: &ProjectCopy) -> Result<()> {
    let path = Path::new(&copy.working.path);
    if path
        .symlink_metadata()
        .is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
        && let Err(error) = publish_recorded(copy)
        && verify(&copy.working).is_err()
    {
        return Err(error);
    }
    Ok(())
}

pub(crate) fn verify_launch(copy: &ProjectCopy) -> Result<()> {
    verify_destination(
        &copy.source,
        &copy.working,
        copy.git.as_ref().map(|git| git.branch.as_str()),
    )
}

pub(crate) fn verify_destination(source: &CopyFolder, working: &CopyFolder, branch: Option<&str>) -> Result<()> {
    verify(source)?;
    verify(working)?;
    if let Some(branch) = branch {
        git::verify_branch(Path::new(&working.path), branch)?;
    }
    Ok(())
}

pub(crate) fn create(
    request: &CreateProjectCopy,
    source: CopyFolder,
    state: &Path,
    cancel: &AtomicBool,
    deadline: Instant,
    save: impl FnOnce(Box<ProjectCopy>) -> Result<()>,
) -> Result<()> {
    let mut progress = Progress::new(request, cancel, deadline);
    progress.check()?;
    let root = verify(&source)?;
    let path = Path::new(&source.path);
    let state = std::path::absolute(state)?;
    if path.starts_with(&state)
        || state.starts_with(path)
        || std::env::home_dir().as_deref() == Some(path)
        || path.ancestors().any(|part| {
            matches!(
                progress.reason(part),
                Some(CopyExclusion::GitMetadata | CopyExclusion::Sensitive)
            )
        })
    {
        return Err(invalid(
            "Choose a folder separate from home, Git metadata, sensitive files and Lever's state.",
        ));
    }
    let id = format!("c-{}", crate::sys::random_hex(12));
    let mut stage = stage::Stage::new(&state, &id)?;
    let git = git::prepare(&root, path, &stage.directory, &id, &mut progress)?;
    if git.is_none() {
        files::copy_current(&root, &stage.directory, &mut progress)?;
    }
    progress.check()?;
    verify(&source)?;
    let copy = ProjectCopy {
        id,
        project: request.project.clone(),
        key: request.key.clone(),
        source: source.clone(),
        working: stage.working.clone(),
        start: request.start.clone(),
        git,
        created_at: SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs() as i64,
        files: progress.files,
        bytes: progress.bytes,
        requested_exclusions: request.exclude.clone(),
        exclusions: progress.exclusions(),
    };
    save(Box::new(copy))?;
    progress.check()?;
    verify(&source)?;
    stage.publish()
}

struct Progress<'a> {
    request: &'a CreateProjectCopy,
    cancel: &'a AtomicBool,
    deadline: Instant,
    entries: usize,
    path_bytes: usize,
    files: u64,
    bytes: u64,
    remaining: u64,
    excluded: BTreeMap<CopyExclusion, BTreeSet<PathBuf>>,
    tracked: BTreeSet<PathBuf>,
    submodules: BTreeSet<PathBuf>,
    ignores: Ignores,
    has_own_git: bool,
}

impl<'a> Progress<'a> {
    fn new(request: &'a CreateProjectCopy, cancel: &'a AtomicBool, deadline: Instant) -> Self {
        Self {
            request,
            cancel,
            deadline,
            entries: 0,
            path_bytes: 0,
            files: 0,
            bytes: 0,
            remaining: MAX_BYTES,
            excluded: BTreeMap::new(),
            tracked: BTreeSet::new(),
            submodules: BTreeSet::new(),
            ignores: Ignores::default(),
            has_own_git: false,
        }
    }

    fn check(&self) -> Result<()> {
        if self.cancel.load(Ordering::Relaxed) {
            return Err(ProjectError::Cancelled);
        }
        if Instant::now() >= self.deadline {
            return Err(failure(TIMEOUT));
        }
        Ok(())
    }

    fn visit(&mut self, path: &Path) -> Result<()> {
        self.check()?;
        self.entries += 1;
        self.path_bytes += path.as_os_str().len();
        if self.entries > MAX_ENTRIES
            || self.path_bytes > MAX_PATH_BYTES
            || path.components().count() > MAX_DEPTH
            || path.as_os_str().len() > MAX_PATH
        {
            return Err(failure(
                "This folder has too many entries or is too deep to copy. Choose another place to work.",
            ));
        }
        Ok(())
    }

    fn charge(&mut self, size: u64) -> Result<()> {
        if size > MAX_FILE || size > self.remaining {
            return Err(failure(
                "This copy exceeds the 1 GiB file or 4 GiB total limit. Choose another place to work.",
            ));
        }
        self.remaining -= size;
        Ok(())
    }

    fn skip(&mut self, path: &Path, why: CopyExclusion) {
        if self.has_own_git && path == Path::new(".git") {
            return;
        }
        self.excluded.entry(why).or_default().insert(path.to_owned());
    }

    fn excluded(&mut self, path: &Path) -> bool {
        if let Some(reason) = self.reason(path) {
            self.skip(path, reason);
            return true;
        }
        false
    }

    fn reason(&self, path: &Path) -> Option<CopyExclusion> {
        let exclusion = excluded_name(path);
        if exclusion == Some(CopyExclusion::GitMetadata) {
            exclusion
        } else if self.request.exclude.iter().any(|p| path == Path::new(p)) {
            Some(CopyExclusion::Requested)
        } else {
            exclusion.or_else(|| self.submodules.contains(path).then_some(CopyExclusion::Submodule))
        }
    }

    fn exclusions(&self) -> Vec<CopyExclusions> {
        self.excluded
            .iter()
            .map(|(&reason, paths)| CopyExclusions {
                reason,
                count: paths.len() as u64,
                examples: paths
                    .iter()
                    .filter_map(|p| p.to_str().filter(|s| text(s, 512)))
                    .take(3)
                    .map(str::to_owned)
                    .collect(),
            })
            .collect()
    }
}
