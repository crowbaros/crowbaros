use super::{DEFAULT_PROJECTS_DIR, ProjectError, expand_tilde_candidate, list_subdirectories};
use crowbar_protocol::lever::{DirEntry, DirListing};
use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::SystemTime;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Folder {
    pub(crate) path: String,
    pub(crate) identity: String,
}

pub(crate) fn directory_identity(device: u64, inode: u64, created: Option<SystemTime>) -> String {
    match created.and_then(|time| time.duration_since(SystemTime::UNIX_EPOCH).ok()) {
        Some(time) => format!("{device}:{inode}:{}", time.as_nanos()),
        None => format!("{device}:{inode}"),
    }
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

impl Folder {
    fn inspect(path: &Path) -> Result<Self, ProjectError> {
        let name = checked_text(path)?;
        let metadata = path.symlink_metadata().map_err(|err| {
            ProjectError::Filesystem(format!("Could not open {name}. Check the folder and try again. {err}"))
        })?;
        if !metadata.is_dir() {
            return Err(ProjectError::Filesystem(format!("{name} is not a folder.")));
        }
        Ok(Self {
            path: name.to_string(),
            identity: directory_identity(metadata.dev(), metadata.ino(), metadata.created().ok()),
        })
    }

    fn create(raw: &str, home: &Path, reserved: &[String]) -> Result<Self, ProjectError> {
        let path = expand_tilde_candidate(raw, home, "Project folder")?;
        let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
            return Err(ProjectError::Invalid("Choose a name for the new folder.".into()));
        };
        if name.len() > libc::NAME_MAX as usize {
            return Err(ProjectError::Invalid("Choose a shorter folder name.".into()));
        }
        let check = |target: &Path| {
            let path = checked_text(target)?;
            if reserved.iter().any(|saved| saved == path) {
                return Err(ProjectError::Filesystem(
                    "A project already uses this folder. Check its location before creating another.".into(),
                ));
            }
            Ok(())
        };
        let create = |target: &Path| {
            fs::create_dir(target)
                .map_err(|err| ProjectError::Filesystem(format!("Could not create {}. {err}", target.display())))
        };
        let parent = match parent.canonicalize() {
            Ok(real) => real,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound && parent == home.join(DEFAULT_PROJECTS_DIR) => {
                let real = home
                    .canonicalize()
                    .map_err(|err| ProjectError::Filesystem(format!("Could not open the home folder. {err}")))?
                    .join(DEFAULT_PROJECTS_DIR);
                check(&real)?;
                check(&real.join(name))?;
                create(&real)?;
                real
            }
            Err(err) => {
                return Err(ProjectError::Filesystem(format!(
                    "Could not open {}. Check the parent folder. {err}",
                    parent.display()
                )));
            }
        };
        let target = parent.join(name);
        check(&target)?;
        create(&target)?;
        Self::inspect(&target)
    }

    fn open(raw: &str, home: &Path) -> Result<Self, ProjectError> {
        let path = expand_tilde_candidate(raw, home, "Project folder")?;
        let real = path.canonicalize().map_err(|err| {
            ProjectError::Filesystem(format!(
                "Could not open {}. Check the folder and try again. {err}",
                path.display()
            ))
        })?;
        check_root(&real, home)?;
        let folder = Self::inspect(&real)?;
        fs::read_dir(&real)
            .map_err(|err| ProjectError::Filesystem(format!("Could not read {}. {err}", folder.path)))?;
        Ok(folder)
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
    pub(crate) cwd: String,
    pub(crate) folder: Folder,
    pub(crate) created: bool,
}

fn check_missing(path: &Path, reserved: &[String]) -> Result<(), ProjectError> {
    if reserved.is_empty() {
        return Ok(());
    }
    for ancestor in path.ancestors() {
        if let Ok(real) = ancestor.canonicalize() {
            let mut destination = real;
            if let Ok(relative) = path.strip_prefix(ancestor) {
                for part in relative {
                    destination.push(part);
                    let target = checked_text(&destination)?;
                    if reserved.iter().any(|saved| saved == target) {
                        return Err(ProjectError::Filesystem(
                            "This project folder is missing. Check its location before creating a new folder.".into(),
                        ));
                    }
                }
            }
            return Ok(());
        }
    }
    Err(ProjectError::Filesystem(
        "Check the project folder and its permissions.".into(),
    ))
}

impl ProjectTarget {
    pub(crate) fn prepare(self, home: &Path, reserved: &[String]) -> Result<PreparedProject, ProjectError> {
        let path = match self {
            Self::Exact(path) => super::resolve_exact_path(&path, home)?,
            Self::Named { name, place } => super::resolve_project_path(&name, place.as_deref(), home)?,
        };
        let text = checked_text(&path)?;
        match path.canonicalize() {
            Ok(real) => {
                check_root(&real, home)?;
                if path != real && reserved.iter().any(|saved| saved == text) {
                    return Err(ProjectError::Filesystem(
                        "This project folder moved or was replaced. Check its location.".into(),
                    ));
                }
            }
            Err(_) => check_missing(&path, reserved)?,
        }
        let created = super::ensure_project_dir(&path)?;
        let folder = Folder::open(text, home)?;
        Ok(PreparedProject {
            cwd: text.to_owned(),
            folder,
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

    fn run(self, home: &Path) -> BTreeMap<String, Vec<Folder>> {
        let mut matches = BTreeMap::new();
        for (index, path) in self.paths.into_iter().enumerate() {
            let mut folders = Folder::ancestors(&path);
            if folders
                .first()
                .is_some_and(|folder| check_root(Path::new(&folder.path), home).is_err())
            {
                folders.clear();
            }
            if self
                .progress
                .compare_exchange(index, index + 1, Ordering::Relaxed, Ordering::Relaxed)
                .is_err()
            {
                return BTreeMap::from([(path, folders)]);
            }
            matches.insert(path, folders);
        }
        matches
    }
}

#[derive(Clone)]
pub(crate) enum FolderJob {
    Browse {
        path: Option<String>,
        exact: bool,
    },
    Create {
        path: String,
        reserved: Vec<String>,
    },
    Open {
        path: String,
        project: Option<String>,
    },
    Choose {
        thread: String,
        cwd: String,
        project: Option<String>,
    },
    Match(MatchBatch),
}

pub(crate) enum CheckedFolders {
    Listing(DirListing),
    Opened(Folder, Option<String>),
    Choice {
        thread: String,
        cwd: String,
        folders: Vec<Folder>,
        project: Option<String>,
    },
    Matches(BTreeMap<String, Vec<Folder>>),
}

impl FolderJob {
    pub(crate) fn run(self, home: &Path) -> Result<CheckedFolders, ProjectError> {
        Ok(match self {
            Self::Browse { path, exact } => CheckedFolders::Listing(browse(path.as_deref(), home, exact)?),
            Self::Create { path, reserved } => CheckedFolders::Opened(Folder::create(&path, home, &reserved)?, None),
            Self::Open { path, project } => CheckedFolders::Opened(Folder::open(&path, home)?, project),
            Self::Choose { thread, cwd, project } => CheckedFolders::Choice {
                thread,
                folders: Folder::ancestors(&cwd),
                cwd,
                project,
            },
            Self::Match(batch) => CheckedFolders::Matches(batch.run(home)),
        })
    }
}
