use super::super::entries::{changed, git_metadata};
use super::settings::{Found, look};
use super::stage::pinned;
use super::{
    CopyExclusion, CopyFolder, CopySource, File, Ignores, Path, PathBuf, Progress, ProjectError, Result, below,
    failure, files, identity, open_folder,
};
use crowbar_fs::inotify::Inotify;
use crowbar_protocol::lever::ProjectCopy;
use git2::Repository;
use rustix::fs::{AtFlags, FileType, statat};
use rustix::io::Errno;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::io::{ErrorKind, Write};
use std::sync::Arc;

pub(crate) type ReadSaved = Arc<dyn Fn(&str, &CopyFolder) -> Result<SavedFiles> + Send + Sync>;

pub(in crate::project) trait SavedBook {
    fn bytes(&self, digest: &[u8; 32]) -> Result<Vec<u8>>;
    fn prepared(&self, copy: &ProjectCopy) -> Result<[u8; 32]>;
}

pub(in crate::project) struct SavedFile {
    pub(in crate::project) digest: [u8; 32],
    pub(in crate::project) executable: bool,
}

pub(crate) struct SavedFiles {
    pub(in crate::project) entries: BTreeMap<PathBuf, Option<SavedFile>>,
    pub(in crate::project) omissions: BTreeMap<CopyExclusion, u64>,
    pub(in crate::project) outside: BTreeSet<String>,
    pub(in crate::project) separate: Vec<PathBuf>,
    pub(in crate::project) book: Box<dyn SavedBook>,
}

impl SavedFiles {
    pub(in crate::project) fn paths(&self) -> impl Iterator<Item = (&Path, bool)> {
        self.entries.iter().map(|(path, file)| (path.as_path(), file.is_none()))
    }

    pub(in crate::project) fn file(&self, path: &Path) -> Result<(Vec<u8>, bool)> {
        let entry = self
            .entries
            .get(path)
            .and_then(Option::as_ref)
            .ok_or_else(unavailable)?;
        Ok((self.book.bytes(&entry.digest)?, entry.executable))
    }
}

pub(crate) fn unavailable() -> ProjectError {
    failure("That recovery point is unavailable for this folder. Choose another starting point.")
}

pub(super) struct RuleWatch {
    changes: Inotify,
    git: BTreeSet<i32>,
    delegated: bool,
}

impl RuleWatch {
    pub(super) fn new(delegated: bool) -> Result<Self> {
        Ok(Self {
            changes: Inotify::new()?,
            git: BTreeSet::new(),
            delegated,
        })
    }

    fn folder(&self, directory: &File) -> Result<i32> {
        let mask = libc::IN_ONLYDIR
            | libc::IN_CREATE
            | libc::IN_DELETE
            | libc::IN_MOVED_FROM
            | libc::IN_MOVED_TO
            | libc::IN_MODIFY
            | libc::IN_ATTRIB
            | libc::IN_DELETE_SELF
            | libc::IN_MOVE_SELF;
        Ok(self.changes.add_watch(&pinned(directory), mask)?)
    }

    pub(super) fn repository(&mut self, admin: &Path, common: &Path) -> Result<()> {
        self.git.insert(self.folder(&open_folder(admin)?)?);
        if admin != common {
            self.git.insert(self.folder(&open_folder(common)?)?);
        }
        match open_folder(&common.join("info")) {
            Ok(info) => {
                self.git.insert(self.folder(&info)?);
            }
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        if !matches!(admin.join("index.lock").symlink_metadata(), Err(error) if error.kind() == ErrorKind::NotFound) {
            return Err(changed());
        }
        Ok(())
    }

    pub(super) fn permit<T>(self, ask: impl FnOnce() -> Result<T>) -> Result<(T, Self)> {
        let guard = ask()?;
        let batch = self.changes.read(64 * 1024);
        if batch.more
            || batch.overflowed
            || batch.events.iter().any(|event| {
                let name = event.name.as_deref().and_then(|name| name.to_str());
                if event.watch_lost() || name.is_none() {
                    return true;
                }
                if self.git.contains(&event.wd) {
                    matches!(
                        name,
                        Some("index" | "index.lock" | "info" | "exclude" | "commondir" | "gitdir")
                    )
                } else {
                    self.delegated || event.mask & libc::IN_ISDIR != 0 || matches!(name, Some(".gitignore" | ".git"))
                }
            })
        {
            return Err(changed());
        }
        Ok((guard, self))
    }
}

struct Folder<'a> {
    path: &'a Path,
    current: Option<File>,
    levels: usize,
    ignored: bool,
}

fn current(parent: Option<&File>, name: &Path, outside: &BTreeSet<String>) -> Result<Option<File>> {
    let Some(parent) = parent else {
        return Ok(None);
    };
    let dir = match look(parent, name)? {
        Found::Folder(dir) => dir,
        Found::Missing | Found::File(..) => return Ok(None),
        Found::Other => return Err(unavailable()),
    };
    if outside.contains(&identity(&dir)?)
        || git_metadata(&dir)?
        || !matches!(statat(&dir, ".git", AtFlags::SYMLINK_NOFOLLOW), Err(Errno::NOENT))
    {
        return Err(unavailable());
    }
    Ok(Some(dir))
}

fn selected<'a>(
    root: &File,
    saved: &'a SavedFiles,
    progress: &mut Progress<'_>,
    watch: Option<&RuleWatch>,
) -> Result<Vec<(&'a Path, bool)>> {
    if let Some(watch) = watch {
        watch.folder(root)?;
    }
    if !progress.has_own_git && !matches!(statat(root, ".git", AtFlags::SYMLINK_NOFOLLOW), Err(Errno::NOENT)) {
        return Err(changed());
    }
    let mut ignores = Ignores::default();
    let here = Path::new("");
    if let Some(rules) = &progress.info_exclude {
        ignores.add(here, rules)?;
    }
    ignores.read(root, here)?;
    let mut stack = vec![Folder {
        path: here,
        current: Some(root.try_clone()?),
        levels: ignores.stack.len(),
        ignored: false,
    }];
    let mut selected = Vec::new();
    let mut skipped: Option<&Path> = None;
    for (path, folder) in saved.paths() {
        progress.check()?;
        if skipped.is_some_and(|dir| path.starts_with(dir)) {
            continue;
        }
        while stack.last().is_some_and(|dir| Some(dir.path) != path.parent()) {
            stack.pop();
        }
        let parent = stack.last().ok_or_else(unavailable)?;
        ignores.stack.truncate(parent.levels);
        let ignored = parent.ignored || ignores.matched(path, folder);
        let kind = if folder {
            FileType::Directory
        } else {
            FileType::RegularFile
        };
        if let Some(reason) = progress
            .reason(path)
            .or_else(|| (ignored && !below(&progress.tracked, path, kind)).then_some(CopyExclusion::Ignored))
        {
            progress.skip(path, reason);
            skipped = folder.then_some(path);
            continue;
        }
        if folder {
            let name = Path::new(path.file_name().ok_or_else(unavailable)?);
            let current = current(parent.current.as_ref(), name, &saved.outside)?;
            if let Some(dir) = &current {
                if let Some(watch) = watch {
                    watch.folder(dir)?;
                }
                ignores.read(dir, path)?;
            }
            stack.push(Folder {
                path,
                current,
                levels: ignores.stack.len(),
                ignored,
            });
        }
        selected.push((path, folder));
    }
    Ok(selected)
}

fn fingerprint(entries: &[(&Path, bool)]) -> [u8; 32] {
    let mut hash = Sha256::new();
    for &(path, folder) in entries {
        let bytes = path.as_os_str().as_encoded_bytes();
        hash.update([u8::from(folder)]);
        hash.update((bytes.len() as u64).to_le_bytes());
        hash.update(bytes);
    }
    hash.finalize().into()
}

pub(super) enum Selection<'a> {
    New { paths: [u8; 32], branch: Option<String> },
    Recorded(&'a ProjectCopy),
}

impl Selection<'_> {
    pub(super) fn branch(&self) -> Option<&str> {
        match self {
            Self::New { branch, .. } => branch.as_deref(),
            Self::Recorded(copy) => copy.git.as_ref().map(|git| git.branch.as_str()),
        }
    }

    pub(super) fn confirm(
        &self,
        root: &File,
        saved: &SavedFiles,
        stage: &File,
        progress: &mut Progress<'_>,
        watch: &RuleWatch,
    ) -> Result<()> {
        let (paths, message) = match self {
            Self::New { paths, .. } => (*paths, "The files allowed in this copy changed. Try again."),
            Self::Recorded(copy) => (
                saved.book.prepared(copy)?,
                "The files allowed in this copy changed. Start a new request. Review the unfinished copy before removing it.",
            ),
        };
        let changed = || failure(message);
        if git_metadata(root)? {
            return Err(changed());
        }
        let entries = selected(root, saved, progress, Some(watch))?;
        if paths != fingerprint(&entries) {
            return Err(changed());
        }
        for path in progress.excluded.values().flatten().chain(&saved.separate) {
            progress.check()?;
            if !matches!(look(stage, path)?, Found::Missing) {
                return Err(changed());
            }
        }
        Ok(())
    }
}

pub(super) fn write(
    source: &CopySource,
    root: &File,
    dest: &File,
    repository: Option<&Repository>,
    progress: &mut Progress<'_>,
) -> Result<()> {
    let read = source.saved.as_ref().ok_or_else(unavailable)?;
    if git_metadata(root)? {
        return Err(unavailable());
    }
    let saved = read(&progress.request.project, source.read())?;
    let entries = selected(root, &saved, progress, None)?;
    let mut stack = vec![(Path::new(""), dest.try_clone()?)];
    for &(path, folder) in &entries {
        progress.visit(path)?;
        while stack.last().is_some_and(|(dir, _)| Some(*dir) != path.parent()) {
            stack.pop();
        }
        let (_, parent) = stack.last().ok_or_else(unavailable)?;
        let name = path.file_name().ok_or_else(unavailable)?;
        if folder {
            stack.push((path, files::new_folder(parent, name)?));
        } else {
            let (bytes, executable) = saved.file(path)?;
            let size = bytes.len() as u64;
            progress.charge(size)?;
            files::new_file(parent, name, executable)?.write_all(&bytes)?;
            let id = repository.map(|git| git.blob(&bytes)).transpose()?;
            progress.wrote(path, executable, size, id);
        }
    }
    if selected(root, &saved, progress, None)? != entries {
        return Err(changed());
    }
    progress.prepared_paths = Some(fingerprint(&entries));
    progress.omissions = saved.omissions;
    Ok(())
}
