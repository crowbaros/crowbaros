mod files;
mod git;
mod stage;
#[cfg(test)]
mod tests;

use super::{ProjectError, directory_identity};
use crowbar_fs::open_dir_beneath_nofollow;
use crowbar_protocol::lever::{
    CopyExclusion, CopyExclusions, CopyFolder, CopyStart, CreateProjectCopy, ProjectCopy, ProjectCopyStatus,
};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{File, Metadata};
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime};

pub(crate) const TIME_LIMIT: Duration = Duration::from_secs(120);
pub(crate) const TIMEOUT: &str = "The copy took more than two minutes. Try a smaller folder or exclude large files.";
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

#[derive(Clone)]
pub(crate) struct CopyPage {
    pub(crate) copies: Vec<ProjectCopy>,
    pub(crate) before: Option<String>,
}

fn invalid(message: &str) -> ProjectError {
    ProjectError::Invalid(message.into())
}

fn failure(message: &str) -> ProjectError {
    ProjectError::Filesystem(message.into())
}

impl From<io::Error> for ProjectError {
    fn from(error: io::Error) -> Self {
        Self::Filesystem(format!("Could not prepare the project copy. {error}"))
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

pub(crate) fn validate(request: &CreateProjectCopy) -> Result<()> {
    if !text(&request.project, 128)
        || !text(&request.key, 128)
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

fn identity(meta: &Metadata) -> String {
    directory_identity(meta.dev(), meta.ino(), meta.created().ok())
}

fn open_folder(path: &Path) -> io::Result<File> {
    let relative = path.strip_prefix("/").map_err(io::Error::other)?;
    open_dir_beneath_nofollow(Path::new("/"), relative)
}

pub(crate) fn verify(folder: &CopyFolder) -> Result<File> {
    let check = || -> io::Result<File> {
        let file = open_folder(Path::new(&folder.path))?;
        if identity(&file.metadata()?) != folder.identity {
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

pub(crate) fn inspect(copy: ProjectCopy) -> ProjectCopyStatus {
    ProjectCopyStatus {
        source_available: verify(&copy.source).is_ok(),
        working_available: verify(&copy.working).is_ok(),
        copy,
    }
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
    ignore_bytes: usize,
    files: u64,
    bytes: u64,
    remaining: u64,
    excluded: BTreeMap<CopyExclusion, BTreeSet<PathBuf>>,
    tracked: BTreeSet<PathBuf>,
    submodules: BTreeSet<PathBuf>,
    ignores: Vec<ignore::gitignore::Gitignore>,
}

impl<'a> Progress<'a> {
    fn new(request: &'a CreateProjectCopy, cancel: &'a AtomicBool, deadline: Instant) -> Self {
        Self {
            request,
            cancel,
            deadline,
            entries: 0,
            path_bytes: 0,
            ignore_bytes: 0,
            files: 0,
            bytes: 0,
            remaining: MAX_BYTES,
            excluded: BTreeMap::new(),
            tracked: BTreeSet::new(),
            submodules: BTreeSet::new(),
            ignores: Vec::new(),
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
                "This folder has too many entries or is too deep. Exclude some folders and try again.",
            ));
        }
        Ok(())
    }

    fn charge(&mut self, size: u64) -> Result<()> {
        if size > MAX_FILE || size > self.remaining {
            return Err(failure(
                "This copy exceeds the 1 GiB file or 4 GiB total limit. Exclude large files and try again.",
            ));
        }
        self.remaining -= size;
        Ok(())
    }

    fn skip(&mut self, path: &Path, why: CopyExclusion) {
        self.excluded.entry(why).or_default().insert(path.to_owned());
    }

    fn excluded(&mut self, path: &Path) -> bool {
        for part in path.ancestors().take_while(|p| !p.as_os_str().is_empty()) {
            if let Some(reason) = self.reason(part) {
                self.skip(part, reason);
                return true;
            }
        }
        false
    }

    fn reason(&self, path: &Path) -> Option<CopyExclusion> {
        let name = path.file_name()?.as_encoded_bytes().to_ascii_lowercase();
        let name = name.as_slice();
        if name == b".git" {
            Some(CopyExclusion::GitMetadata)
        } else if self.request.exclude.iter().any(|p| path == Path::new(p)) {
            Some(CopyExclusion::Requested)
        } else if matches!(
            name,
            b".env"
                | b".envrc"
                | b".ssh"
                | b".aws"
                | b".gnupg"
                | b".netrc"
                | b".npmrc"
                | b".pypirc"
                | b".git-credentials"
                | b"id_rsa"
                | b"id_ed25519"
                | b"id_dsa"
                | b"id_ecdsa"
                | b"credentials"
                | b"credentials.json"
                | b"credentials.toml"
                | b".secret"
                | b"secrets"
                | b".secrets"
                | b"secrets.json"
                | b"secrets.toml"
                | b"secrets.yaml"
                | b"secrets.yml"
                | b".kube"
                | b".docker"
        ) || name.starts_with(b".env.")
            || name.ends_with(b".pem")
            || name.ends_with(b".key")
            || name.ends_with(b".p12")
            || name.ends_with(b".pfx")
            || name.ends_with(b".kdbx")
        {
            Some(CopyExclusion::Sensitive)
        } else if matches!(
            name,
            b"target"
                | b"node_modules"
                | b"dist"
                | b"build"
                | b".cache"
                | b"__pycache__"
                | b".venv"
                | b".tox"
                | b".pytest_cache"
                | b".next"
                | b".gradle"
                | b".terraform"
                | b".lab"
        ) || name.ends_with(b".pyc")
        {
            Some(CopyExclusion::Generated)
        } else if self.submodules.contains(path) {
            Some(CopyExclusion::Submodule)
        } else {
            None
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
