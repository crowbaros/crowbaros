use super::copies::{self, CopyPage, CopyUse};
use super::{
    Folder, FolderFingerprint, ProjectError, ProjectMaker, SavedFolder, expand_tilde_candidate, list_subdirectories,
    open_unfollowed,
};
use crowbar_fs::new_folder::NewFolderParent;
use crowbar_protocol::lever::{
    ChooseForkCopy, CopyFolder, DirEntry, DirListing, DirectoryIdentity, EarlierLaunch, FolderRecovery, FolderWriter,
    MoveToProject, ProjectCopy, ProjectCopyStatus, RecoverProjectFolder, WorkFolder, same_folder,
};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct ProjectPaths {
    pub(crate) folders: Vec<Folder>,
    pub(crate) missing: bool,
    pub(crate) missing_paths: BTreeSet<String>,
    pub(crate) identities: BTreeMap<String, String>,
}

impl ProjectPaths {
    fn refresh(&mut self) -> bool {
        let mut changed = false;
        for folder in &self.folders {
            match folder.current_identity() {
                Ok(Some(identity)) => {
                    changed |= self.missing_paths.remove(&folder.path);
                    if identity != folder.identity {
                        self.identities.insert(folder.path.clone(), identity);
                        changed = true;
                    }
                }
                Err(error)
                    if !matches!(
                        error.kind(),
                        std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
                    ) =>
                {
                    continue;
                }
                _ => changed |= self.missing_paths.insert(folder.path.clone()),
            }
        }
        let missing = self.missing_paths.len() == self.folders.len();
        std::mem::replace(&mut self.missing, missing) != missing || changed
    }
}

pub(crate) struct RecoveredFolder {
    pub(crate) folder: Folder,
    pub(crate) refreshed: Vec<Folder>,
    pub(crate) enclosing: Vec<Folder>,
    pub(crate) working: BTreeMap<String, PathBuf>,
}

fn checked_text(path: &Path) -> Result<&str, ProjectError> {
    path.to_str()
        .filter(|s| !s.chars().any(char::is_control))
        .ok_or_else(|| ProjectError::Invalid("Choose a folder with a displayable path.".into()))
}

fn check_root(real: &Path, home: &Path) -> Result<(), ProjectError> {
    if real.parent().is_none() || real == home || home.canonicalize().is_ok_and(|path| real == path) {
        return Err(ProjectError::Filesystem(
            "Choose a project folder other than home or the filesystem root.".into(),
        ));
    }
    Ok(())
}

fn check_location(path: &Path, reserved: &[Folder]) -> Result<(), ProjectError> {
    if !reserved.is_empty() {
        resolve_location(path, reserved)?;
    }
    Ok(())
}

fn resolve_location(path: &Path, reserved: &[Folder]) -> Result<(PathBuf, bool), ProjectError> {
    let changed = || ProjectError::Filesystem("This project folder is missing or moved. Check its location.".into());
    let mut path = path.to_path_buf();
    'resolve: for _ in 0..=40 {
        let destination = crate::sys::normalize_lexical(&path);
        let mut overlaps = false;
        for saved in reserved.iter().filter(|saved| destination.starts_with(&saved.path)) {
            overlaps = true;
            let original = Path::new(&saved.path);
            let real = original.canonicalize().map_err(|error| match error.kind() {
                std::io::ErrorKind::NotFound => ProjectError::Filesystem(
                    "The project folder is missing. Restore it or choose Recover folder.".into(),
                ),
                _ => changed(),
            })?;
            if real != original
                || !Folder::inspect(original).is_ok_and(|current| saved.is(&current.path, &current.identity))
            {
                return Err(ProjectError::Filesystem(
                    "The project folder was replaced or redirected. Choose Recover folder to review it.".into(),
                ));
            }
        }
        let mut current = PathBuf::new();
        let mut parts = path.components();
        while let Some(part) = parts.next() {
            if part == Component::ParentDir {
                current.pop();
                continue;
            }
            current.push(part);
            match current.symlink_metadata() {
                Ok(metadata) if metadata.is_symlink() => {
                    let target = current.read_link().map_err(|_| changed())?;
                    current.pop();
                    path = current.join(target).join(parts.as_path());
                    continue 'resolve;
                }
                Ok(_) => {}
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                Err(_) => return Err(changed()),
            }
        }
        return Ok((destination, overlaps));
    }
    Err(changed())
}

fn check_creation(
    path: &Path,
    reserved: &[Folder],
    maker: &ProjectMaker,
    copies: &Path,
) -> Result<Option<PathBuf>, ProjectError> {
    let (destination, overlaps) = resolve_location(path, reserved)?;
    let (managed, _) = resolve_location(copies, &[])?;
    if destination.starts_with(&managed) {
        return Err(ProjectError::Filesystem(
            "Choose a project folder outside the managed copy.".into(),
        ));
    }
    let ProjectMaker::Agent { working_folders } = maker else {
        return Ok(None);
    };
    if overlaps {
        return Err(ProjectError::needs_choice());
    }
    for cwd in working_folders {
        let saved = Path::new(cwd);
        if !saved.is_absolute() || saved.exists() {
            continue;
        }
        if let Ok((working, _)) = resolve_location(saved, &[])
            && (working.starts_with(&destination) || (destination.starts_with(&working) && !working.exists()))
        {
            return Err(ProjectError::Invalid(
                "Ask the person to restore the folder or choose a new project location.".into(),
            ));
        }
    }
    Ok(Some(destination))
}

fn folder_access_error(path: &Path, error: &std::io::Error) -> ProjectError {
    let name = path.display();
    match error.kind() {
        std::io::ErrorKind::NotFound => {
            ProjectError::MissingFolder(format!("Could not find {name}. Check its location."))
        }
        _ => ProjectError::Filesystem(format!(
            "Could not open {name}. Check the folder and try again. {error}"
        )),
    }
}

impl Folder {
    fn current_identity(&self) -> std::io::Result<Option<String>> {
        let path = Path::new(&self.path);
        let current = DirectoryIdentity::at(path)?;
        let original = same_folder(&self.identity, &current.0) && path.canonicalize()? == path;
        Ok(original.then_some(current.0))
    }

    pub(crate) fn refreshed_lookalikes(&self, saved: &[Self]) -> Vec<Self> {
        saved
            .iter()
            .filter(|saved| {
                saved.path != self.path
                    && saved.identity != self.identity
                    && same_folder(&saved.identity, &self.identity)
            })
            .filter_map(|saved| {
                let identity = saved.current_identity().ok()??;
                (identity != saved.identity).then(|| Self {
                    path: saved.path.clone(),
                    identity,
                    device: None,
                })
            })
            .collect()
    }

    pub(crate) fn for_start(cwd: &str, home: &Path, reserved: &[Folder]) -> Result<Vec<Self>, ProjectError> {
        check_location(Path::new(cwd), reserved)?;
        let folders = Self::ancestors(cwd);
        let Some(folder) = folders.first() else {
            return Err(ProjectError::Filesystem(
                "The working folder is unavailable. Check its location and try again.".into(),
            ));
        };
        let path = Path::new(&folder.path);
        if check_root(path, home).is_err() {
            return Ok(Vec::new());
        }
        fs::read_dir(path)
            .map_err(|err| ProjectError::Filesystem(format!("Could not read the folder {cwd}. {err}")))?;
        Ok(folders)
    }

    fn inspect(path: &Path) -> Result<Self, ProjectError> {
        let name = checked_text(path)?;
        let (identity, device) = open_unfollowed(path)
            .and_then(|folder| Ok((DirectoryIdentity::of(&folder)?, folder.metadata()?.dev())))
            .map_err(|err| match err.kind() {
                std::io::ErrorKind::NotADirectory => ProjectError::Filesystem(format!("{name} is not a folder.")),
                _ => folder_access_error(path, &err),
            })?;
        Ok(Self {
            path: name.to_string(),
            identity: identity.0,
            device: Some(device),
        })
    }

    pub(crate) fn matches_saved(&self, request: &RecoverProjectFolder) -> bool {
        self.is(&request.path, &request.identity.0)
    }

    fn recover(
        request: &RecoverProjectFolder,
        home: &Path,
        mut reserved: Vec<Self>,
    ) -> Result<(Self, Vec<Self>), ProjectError> {
        let (path, identity) = match &request.action {
            FolderRecovery::TryAgain => (&request.path, &request.identity),
            FolderRecovery::Locate { path } => (path, &request.identity),
            FolderRecovery::Change { path, identity } => (path, identity),
        };
        reserved.retain(|saved| !saved.matches_saved(request));
        let (folder, refreshed) = Self::open(path, home, &reserved).map_err(|error| match error {
            ProjectError::MissingFolder(_) => {
                let message = match request.action {
                    FolderRecovery::TryAgain => "The original folder is missing. If it moved, choose Locate folder.",
                    FolderRecovery::Locate { .. } | FolderRecovery::Change { .. } => {
                        "The selected folder is missing. Go back and choose its current location."
                    }
                };
                ProjectError::MissingFolder(message.into())
            }
            other => other,
        })?;
        if !folder.is(path, &identity.0) {
            let message = match request.action {
                FolderRecovery::TryAgain => {
                    "The saved folder was replaced or redirected. Locate the original or choose Change folder."
                }
                FolderRecovery::Locate { .. } => {
                    "This is a different folder. Locate the original or choose Change folder."
                }
                FolderRecovery::Change { .. } => "This folder changed after you chose it. Check its location again.",
            };
            return Err(ProjectError::Filesystem(message.into()));
        }
        Ok((folder, refreshed))
    }

    fn create(raw: &str, home: &Path, reserved: &[Folder], copies: &Path) -> Result<Self, ProjectError> {
        let path = expand_tilde_candidate(raw, home, "Project folder")?;
        let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
            return Err(ProjectError::Invalid("Choose a name for the new folder.".into()));
        };
        let parent = NewFolderParent::check(parent, home)?;
        check_creation(&path, reserved, &ProjectMaker::Person, copies)?;
        let check = |target: &Path| {
            let path = checked_text(target)?;
            if reserved.iter().any(|saved| saved.path == path) {
                return Err(ProjectError::Filesystem(
                    "A project already uses this folder. Check its location before creating another.".into(),
                ));
            }
            Ok(())
        };
        let failed = |target: &Path, err: &std::io::Error| {
            ProjectError::Filesystem(format!("Could not create {}. {err}", target.display()))
        };
        if parent.is_missing() {
            check(parent.path())?;
        }
        check(&parent.path().join(name))?;
        let target = parent.vacant(name)?;
        parent.create_missing().map_err(|err| failed(parent.path(), &err))?;
        fs::create_dir(&target).map_err(|err| failed(&target, &err))?;
        Self::inspect(&target)
    }

    fn open(raw: &str, home: &Path, reserved: &[Self]) -> Result<(Self, Vec<Self>), ProjectError> {
        let path = expand_tilde_candidate(raw, home, "Project folder")?;
        check_location(&path, reserved)?;
        let real = path.canonicalize().map_err(|err| folder_access_error(&path, &err))?;
        check_root(&real, home)?;
        let folder = Self::inspect(&real)?;
        fs::read_dir(&real).map_err(|err| folder_access_error(&real, &err))?;
        let refreshed = folder.refreshed_lookalikes(reserved);
        Ok((folder, refreshed))
    }

    fn enclosing(&self) -> Result<Vec<Self>, ProjectError> {
        Path::new(&self.path).ancestors().skip(1).map(Self::inspect).collect()
    }

    pub(crate) fn ancestors(cwd: &str) -> Vec<Self> {
        let path = Path::new(cwd);
        if !path.is_absolute() {
            return Vec::new();
        }
        let Ok(real) = path.canonicalize() else {
            return Vec::new();
        };
        real.ancestors()
            .map(Self::inspect)
            .collect::<Result<Vec<_>, _>>()
            .unwrap_or_default()
    }

    pub(crate) fn for_match(cwd: &str, home: &Path) -> Option<Vec<Self>> {
        let folders = Self::ancestors(cwd);
        let root = Path::new(&folders.first()?.path);
        Some(if check_root(root, home).is_ok() {
            folders
        } else {
            Vec::new()
        })
    }
}

fn browse(path: Option<&str>, home: &Path, exact: bool) -> Result<DirListing, ProjectError> {
    let listing = if exact {
        let mut target = expand_tilde_candidate(path.unwrap_or_default(), home, "Folder")?;
        if target.components().any(|part| part == Component::ParentDir) {
            target = target.canonicalize().map_err(|_| {
                ProjectError::Filesystem(format!(
                    "Could not open {}. Check the folder and try again.",
                    target.display()
                ))
            })?;
        }
        super::read_subdirectories(target)?
    } else {
        list_subdirectories(path, home)?
    };
    let repository = listing.path.canonicalize().ok().and_then(|real| {
        real.ancestors().find_map(|dir| {
            let marker = dir.join(".git").symlink_metadata().ok()?;
            if !marker.is_dir() && !marker.is_file() {
                return None;
            }
            checked_text(dir).ok().map(str::to_owned)
        })
    });
    Ok(DirListing {
        identity: listing
            .path
            .canonicalize()
            .and_then(|real| DirectoryIdentity::at(&real))
            .ok(),
        path: checked_text(&listing.path)?.to_owned(),
        home: checked_text(home)?.to_owned(),
        parent: listing
            .parent
            .as_deref()
            .map(checked_text)
            .transpose()?
            .map(str::to_owned),
        repository,
        entries: listing
            .entries
            .into_iter()
            .filter_map(|(name, path)| {
                Some(DirEntry {
                    name,
                    path: checked_text(&path).ok()?.to_owned(),
                })
            })
            .collect(),
    })
}

#[derive(Clone)]
pub(crate) enum ProjectTarget {
    Exact(String),
    Named { name: String, place: Option<String> },
}

pub(crate) struct PreparedProject {
    pub(crate) maker: ProjectMaker,
    pub(crate) cwd: String,
    pub(crate) folder: Folder,
    pub(crate) refreshed: Vec<Folder>,
    pub(crate) enclosing: Vec<Folder>,
    pub(crate) created: bool,
}

impl ProjectTarget {
    pub(crate) fn prepare(
        self,
        home: &Path,
        reserved: &[Folder],
        maker: ProjectMaker,
        copies: &Path,
    ) -> Result<PreparedProject, ProjectError> {
        let (raw, name) = match &self {
            Self::Exact(path) => (Some(path.as_str()), None),
            Self::Named { name, place } => (place.as_deref(), Some(super::validate_name(name)?)),
        };
        if let Some(raw) = raw.filter(|s| Path::new(s).components().any(|part| part == Component::ParentDir)) {
            let mut requested = expand_tilde_candidate(raw.trim_start(), home, "Project folder")?;
            if let Some(name) = name {
                requested.push(name);
            }
            check_location(&requested, reserved)?;
        }
        let new_folder = name.is_some() && matches!(maker, ProjectMaker::Person);
        let path = match self {
            Self::Exact(path) => super::resolve_exact_path(&path, home)?,
            Self::Named { name, place } => super::resolve_project_path(&name, place.as_deref(), home)?,
        };
        let text = checked_text(&path)?;
        let (folder, refreshed, created) = if new_folder {
            (Folder::create(text, home, reserved, copies)?, Vec::new(), true)
        } else {
            let (created, expected) = match path.canonicalize() {
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    let expected = check_creation(&path, reserved, &maker, copies)?;
                    (super::ensure_project_dir(&path)?, expected)
                }
                _ => (false, None),
            };
            let (folder, refreshed) = Folder::open(text, home, reserved)?;
            if expected.is_some_and(|path| path != Path::new(&folder.path)) {
                return Err(ProjectError::needs_choice());
            }
            (folder, refreshed, created)
        };
        let enclosing = folder.enclosing()?;
        Ok(PreparedProject {
            maker,
            cwd: text.to_owned(),
            folder,
            refreshed,
            enclosing,
            created,
        })
    }
}

#[derive(Clone)]
pub(crate) struct MatchBatch {
    paths: Vec<String>,
    progress: Arc<AtomicUsize>,
    deferred: Option<String>,
}

impl From<Vec<String>> for MatchBatch {
    fn from(paths: Vec<String>) -> Self {
        Self {
            paths,
            progress: Arc::default(),
            deferred: None,
        }
    }
}

impl MatchBatch {
    pub(crate) fn defer(&mut self) {
        let index = self.progress.swap(usize::MAX, Ordering::Relaxed);
        self.deferred = self.paths.get(index).cloned();
    }

    pub(crate) fn deferred(&self) -> Option<&str> {
        self.deferred.as_deref()
    }

    fn run<T>(self, mut check: impl FnMut(&str) -> Option<T>) -> BTreeMap<String, T> {
        let mut matches = BTreeMap::new();
        for (index, path) in self.paths.into_iter().enumerate() {
            let result = check(&path);
            if self
                .progress
                .compare_exchange(index, index + 1, Ordering::Relaxed, Ordering::Relaxed)
                .is_err()
            {
                return result.into_iter().map(|value| (path.clone(), value)).collect();
            }
            if let Some(value) = result {
                matches.insert(path, value);
            }
        }
        matches
    }
}

pub(crate) struct CheckedMove {
    pub(crate) folders: Vec<Folder>,
    pub(crate) origin: Option<FolderFingerprint>,
}

#[derive(Clone)]
pub(crate) struct CopyReturn {
    pub(crate) copy: Box<ProjectCopy>,
    pub(crate) saved: SavedFolder,
    pub(crate) other_folders: BTreeSet<String>,
}

fn verify_copy(
    copy: &ProjectCopy,
    other_folders: &BTreeSet<String>,
    home: &Path,
    reserved: &[Folder],
) -> Result<Vec<Folder>, ProjectError> {
    copies::verify_launch(copy)?;
    let source = Folder::for_start(&copy.source.path, home, reserved)?;
    let working = Folder::for_start(&copy.working.path, home, reserved)?;
    if source.first().is_none_or(|f| !copy.source.is(&f.path, &f.identity))
        || working.first().is_none_or(|f| !copy.working.is(&f.path, &f.identity))
        || copies::used_through_alias(copy, other_folders)
    {
        return Err(ProjectError::Filesystem(
            "The copy changed or is already in use.".into(),
        ));
    }
    Ok(working)
}

#[derive(Clone)]
pub(crate) struct ForkChoice {
    pub(crate) choice: ChooseForkCopy,
    pub(crate) copy: Box<ProjectCopy>,
    pub(crate) cwd: String,
    pub(crate) previous: Option<String>,
    pub(crate) other_folders: BTreeSet<String>,
}

impl ForkChoice {
    fn verify(&self, home: &Path, reserved: &[Folder]) -> Result<Vec<Folder>, ProjectError> {
        let source = &self.copy.source;
        if self.choice.original {
            copies::verify(source)?;
            return Folder::for_start(&source.path, home, reserved);
        }
        if self.previous.is_none()
            && !Folder::for_start(&self.cwd, home, reserved)?
                .iter()
                .any(|folder| source.is(&folder.path, &folder.identity))
        {
            return Err(ProjectError::Filesystem(
                "Choose a copy of this fork’s project folder.".into(),
            ));
        }
        verify_copy(&self.copy, &self.other_folders, home, reserved)
    }
}

#[derive(Clone)]
pub(crate) struct ThreadAtWork {
    pub(crate) thread: String,
    pub(crate) title: String,
    pub(crate) cwd: String,
    pub(crate) mode: String,
    pub(crate) files: BTreeSet<String>,
}

struct RealPaths {
    lookups: usize,
    until: Instant,
}

impl RealPaths {
    fn new() -> Self {
        Self {
            lookups: 4096,
            until: Instant::now() + Duration::from_secs(2),
        }
    }

    fn find(&mut self, path: &Path) -> Option<PathBuf> {
        for known in path.ancestors() {
            self.lookups = self.lookups.checked_sub(1)?;
            if Instant::now() >= self.until {
                return None;
            }
            match known.canonicalize() {
                Ok(real) if known == path => return Some(real),
                Ok(real) => return Some(real.join(path.strip_prefix(known).ok()?)),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(_) => return None,
            }
        }
        None
    }
}

impl ThreadAtWork {
    fn in_folder(&self, folder: &Path, home: &Path, paths: &mut RealPaths) -> Option<FolderWriter> {
        let within = |path: &Path| {
            let file = path.strip_prefix(folder).ok()?;
            Some(if file.as_os_str().is_empty() {
                ".".to_owned()
            } else {
                file.to_string_lossy().into_owned()
            })
        };
        let files: BTreeSet<_> = self
            .files
            .iter()
            .filter_map(|file| within(Path::new(file)).or_else(|| within(&paths.find(Path::new(file))?)))
            .collect();
        let cwd = Path::new(&self.cwd).canonicalize().ok();
        let here = cwd.as_ref().is_some_and(|cwd| cwd.starts_with(folder));
        let around = !here && cwd.is_some_and(|cwd| folder.starts_with(&cwd) && cwd != home);
        if !here && !around && files.is_empty() {
            return None;
        }
        let count = files.len() as u32;
        Some(FolderWriter {
            thread: self.thread.clone(),
            title: self.title.clone(),
            files: files.into_iter().take(FolderWriter::NAMED).collect(),
            count,
            around,
        })
    }
}

#[derive(Clone)]
pub(crate) struct FolderVisit {
    pub(crate) project: String,
    pub(crate) folder: CopyFolder,
    pub(crate) copy_by_default: bool,
    pub(crate) earlier: Option<EarlierLaunch>,
    pub(crate) setup: Vec<String>,
    pub(crate) at_work: Vec<ThreadAtWork>,
}

impl FolderVisit {
    fn check(self, home: &Path) -> Result<WorkFolder, ProjectError> {
        copies::verify(&self.folder)?;
        let path = Path::new(&self.folder.path);
        let home = home.canonicalize().unwrap_or_else(|_| home.to_owned());
        let mut paths = RealPaths::new();
        Ok(WorkFolder {
            git: copies::starts(path).unwrap_or_default(),
            writers: self
                .at_work
                .iter()
                .filter_map(|thread| thread.in_folder(path, &home, &mut paths))
                .collect(),
            project: self.project,
            copy_by_default: self.copy_by_default,
            earlier: self.earlier,
            setup: self.setup,
            folder: self.folder.path,
        })
    }
}

#[derive(Clone)]
pub(crate) enum FolderJob {
    Availability(MatchBatch, BTreeMap<String, ProjectPaths>),
    Recover(Box<RecoverProjectFolder>, Vec<Folder>, BTreeSet<String>),
    Move(Box<MoveToProject>, Vec<Folder>, Option<Box<CopyReturn>>),
    InspectCopies(CopyPage, Vec<CopyUse>),
    Visit(Box<FolderVisit>),
    ReopenCopy(Box<ProjectCopy>),
    ForkCopy(Box<ForkChoice>, Vec<Folder>),
    Browse {
        path: Option<String>,
        exact: bool,
    },
    Create {
        path: String,
        reserved: Vec<Folder>,
        copies: PathBuf,
    },
    Open {
        path: String,
        expected_identity: Option<DirectoryIdentity>,
        project: Option<String>,
        reserved: Vec<Folder>,
    },
    Choose {
        thread: String,
        cwd: String,
        project: Option<String>,
    },
    Match(MatchBatch),
}

pub(crate) enum CheckedFolders {
    Availability(BTreeMap<String, ProjectPaths>),
    Recovered(Box<RecoverProjectFolder>, RecoveredFolder),
    Move(Box<MoveToProject>, CheckedMove, Option<Box<CopyReturn>>),
    Copies {
        copies: Vec<ProjectCopyStatus>,
        before: Option<String>,
    },
    ReopenedCopy(Box<ProjectCopy>),
    Visited(Box<WorkFolder>),
    ForkCopy(Box<ForkChoice>, Vec<Folder>),
    Listing(DirListing),
    Opened {
        folder: Folder,
        refreshed: Vec<Folder>,
        project: Option<String>,
    },
    Choice {
        thread: String,
        cwd: String,
        folders: Vec<Folder>,
        project: Option<String>,
    },
    Matches(BTreeMap<String, Option<Vec<Folder>>>),
}

impl FolderJob {
    pub(crate) fn availability(projects: BTreeMap<String, ProjectPaths>) -> Self {
        let ids = projects.keys().cloned().collect::<Vec<_>>();
        Self::Availability(ids.into(), projects)
    }

    pub(crate) fn run(self, home: &Path) -> Result<CheckedFolders, ProjectError> {
        Ok(match self {
            Self::Recover(request, reserved, paths) => {
                let (folder, refreshed) = Folder::recover(&request, home, reserved)?;
                let mut working = BTreeMap::new();
                if !folder.matches_saved(&request) {
                    for cwd in paths {
                        let path = Path::new(&cwd);
                        let resolved = if path.starts_with(&request.path)
                            && !path.components().any(|part| part == Component::ParentDir)
                        {
                            path.to_owned()
                        } else {
                            resolve_location(path, &[])?.0
                        };
                        checked_text(&resolved)?;
                        working.insert(cwd, resolved);
                    }
                }
                let enclosing = folder.enclosing()?;
                CheckedFolders::Recovered(
                    request,
                    RecoveredFolder {
                        folder,
                        refreshed,
                        enclosing,
                        working,
                    },
                )
            }
            Self::Move(request, reserved, returning) => {
                let folders = if let Some(target) = &returning {
                    let folders = verify_copy(&target.copy, &target.other_folders, home, &reserved)?;
                    if !target.saved.holds(&folders) {
                        return Err(ProjectError::Filesystem(
                            "The original copy changed. Check it again.".into(),
                        ));
                    }
                    folders
                } else {
                    Folder::for_start(&request.to.cwd, home, &reserved)?
                };
                if folders.is_empty() && Path::new(&request.to.cwd) != home {
                    return Err(ProjectError::Filesystem(
                        "Choose a working folder other than the filesystem root.".into(),
                    ));
                }
                let origin = request
                    .from
                    .project
                    .is_none()
                    .then(|| Folder::for_start(&request.from.cwd, home, &[]).ok())
                    .flatten()
                    .map(|folders| FolderFingerprint::checked(&folders));
                CheckedFolders::Move(request, CheckedMove { folders, origin }, returning)
            }
            Self::Visit(visit) => CheckedFolders::Visited(Box::new(visit.check(home)?)),
            Self::InspectCopies(page, uses) => CheckedFolders::Copies {
                copies: page
                    .copies
                    .into_iter()
                    .zip(uses)
                    .map(|(copy, taken)| copies::inspect(copy, taken))
                    .collect(),
                before: page.before,
            },
            Self::ForkCopy(choice, reserved) => {
                let folders = choice.verify(home, &reserved)?;
                CheckedFolders::ForkCopy(choice, folders)
            }
            Self::ReopenCopy(copy) => {
                copies::recover(&copy)?;
                copies::verify_launch(&copy)?;
                CheckedFolders::ReopenedCopy(copy)
            }
            Self::Browse { path, exact } => CheckedFolders::Listing(browse(path.as_deref(), home, exact)?),
            Self::Create { path, reserved, copies } => CheckedFolders::Opened {
                folder: Folder::create(&path, home, &reserved, &copies)?,
                refreshed: Vec::new(),
                project: None,
            },
            Self::Open {
                path,
                expected_identity,
                project,
                reserved,
            } => {
                let (folder, refreshed) = Folder::open(&path, home, &reserved)?;
                if let Some(expected) = expected_identity
                    && !folder.is(&path, &expected.0)
                {
                    return Err(ProjectError::Filesystem(
                        "The cloned folder moved or was replaced. Restore it here and try again, or go back to choose a folder.".into(),
                    ));
                }
                CheckedFolders::Opened {
                    folder,
                    refreshed,
                    project,
                }
            }
            Self::Choose { thread, cwd, project } => CheckedFolders::Choice {
                thread,
                folders: Folder::ancestors(&cwd),
                cwd,
                project,
            },
            Self::Availability(batch, mut projects) => CheckedFolders::Availability(batch.run(|id| {
                let mut project = projects.remove(id)?;
                project.refresh().then_some(project)
            })),
            Self::Match(batch) => CheckedFolders::Matches(batch.run(|path| Some(Folder::for_match(path, home)))),
        })
    }
}
