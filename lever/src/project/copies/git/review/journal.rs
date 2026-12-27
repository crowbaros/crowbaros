use super::{COLLISION, File, OsStr, Path, PathBuf, Result, files, invalid, settings};
use crate::project::copies::identity;
use crate::project::copies::stage::{DIRECTORY, PRIVATE};
use crate::project::entries::{changed, unchanged};
use git2::{ObjectType, Oid};
use rustix::fs::{AtFlags, Mode, RenameFlags, mkdirat, openat, renameat_with, unlinkat};
use rustix::io::Errno;
use std::io::{Read, Write};
use std::os::unix::fs::MetadataExt;
use std::sync::mpsc;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Stamp {
    dev: u64,
    ino: u64,
    mode: u32,
    pub(super) id: Oid,
}

impl Stamp {
    pub(super) fn executable(self) -> bool {
        self.mode & 0o100 != 0
    }
}

pub(super) fn read(root: &File, path: &Path, limit: usize) -> Result<Option<(Stamp, Vec<u8>)>> {
    let (file, meta) = match settings::look(root, path)? {
        settings::Found::Missing => return Ok(None),
        settings::Found::File(file, meta) if meta.len() <= limit as u64 => (file, meta),
        _ => {
            return Err(invalid(
                "A file in the copy is too large, linked, or no longer a regular file.",
            ));
        }
    };
    let mut data = Vec::new();
    (&file).take(meta.len() + 1).read_to_end(&mut data)?;
    unchanged(&file, &meta)?;
    if data.len() as u64 != meta.len() {
        return Err(changed());
    }
    let stamp = Stamp {
        dev: meta.dev(),
        ino: meta.ino(),
        mode: meta.mode(),
        id: Oid::hash_object(ObjectType::Blob, &data)?,
    };
    Ok(Some((stamp, data)))
}

pub(super) fn stamp(root: &File, path: &Path) -> Result<Option<Stamp>> {
    Ok(read(root, path, super::MAX_BLOB)?.map(|(stamp, _)| stamp))
}

pub(super) fn folder(root: &File, path: &Path, create: bool) -> Result<File> {
    let mut dir = root.try_clone()?;
    let device = root.metadata()?.dev();
    for component in path.components() {
        let std::path::Component::Normal(name) = component else {
            return Err(changed());
        };
        if create
            && let Err(err) = mkdirat(&dir, name, PRIVATE)
            && err != Errno::EXIST
        {
            return Err(err.into());
        }
        dir = openat(&dir, name, DIRECTORY, Mode::empty())?.into();
        if dir.metadata()?.dev() != device {
            return Err(changed());
        }
    }
    Ok(dir)
}

fn apart<'a>(root: &File, path: &'a Path, create: bool) -> Result<(File, &'a OsStr)> {
    let name = path.file_name().ok_or_else(changed)?;
    let parent = folder(root, path.parent().ok_or_else(changed)?, create)?;
    Ok((parent, name))
}

fn move_file(from: &File, name: &OsStr, to: &File, target: &OsStr) -> Result<()> {
    renameat_with(from, name, to, target, RenameFlags::NOREPLACE)?;
    Ok(())
}

pub(super) struct Lock {
    dir: File,
    name: PathBuf,
    stamp: Stamp,
}

impl Lock {
    pub(super) fn take(root: &File, path: &Path) -> Result<Self> {
        let (dir, name) = apart(root, path, true)?;
        let name = PathBuf::from(name);
        files::new_file(&dir, name.as_os_str(), false)
            .map_err(|_| invalid("Git is busy in the child’s copy. Wait for it to finish."))?;
        let stamp = stamp(&dir, &name)?.ok_or_else(changed)?;
        Ok(Self { dir, name, stamp })
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        if stamp(&self.dir, &self.name) == Ok(Some(self.stamp)) {
            let _ = unlinkat(&self.dir, &self.name, AtFlags::empty());
        }
    }
}

enum Change {
    Folder(PathBuf, String),
    Pruned(PathBuf, Mode),
    File(Replacement),
}

struct Replacement {
    path: PathBuf,
    saved: PathBuf,
    before: Option<Stamp>,
    after: Option<Stamp>,
}

pub(crate) struct Journal {
    root: File,
    git: File,
    name: PathBuf,
    backup: File,
    locks: Vec<Lock>,
    changes: Vec<Change>,
    decision: mpsc::Receiver<()>,
    accepted: bool,
}

impl Journal {
    pub(super) fn new(root: File, decision: mpsc::Receiver<()>) -> Result<Self> {
        let git = folder(&root, Path::new(".git"), false)?;
        let name = PathBuf::from("lever-update");
        let backup = files::new_folder(&git, name.as_os_str())?;
        let journal = Self {
            root,
            git,
            name,
            backup,
            locks: Vec::new(),
            changes: Vec::new(),
            decision,
            accepted: false,
        };
        journal.backup.try_lock().map_err(|_| changed())?;
        Ok(journal)
    }

    pub(super) fn lock(&mut self, locks: Vec<Lock>) {
        self.locks = locks;
    }

    pub(super) fn prune(&mut self, path: &Path) -> Result<()> {
        let (dir, name) = apart(&self.root, path, false)?;
        let mode = Mode::from_raw_mode(folder(&self.root, path, false)?.metadata()?.mode());
        match unlinkat(&dir, name, AtFlags::REMOVEDIR) {
            Ok(()) => self.changes.push(Change::Pruned(path.to_owned(), mode)),
            Err(Errno::NOTEMPTY) => {}
            Err(err) => return Err(err.into()),
        }
        Ok(())
    }

    pub(super) fn put(&mut self, path: &Path, before: Option<Stamp>, data: &[u8]) -> Result<()> {
        let name = OsStr::new("incoming");
        files::new_file(&self.backup, name, false)?.write_all(data)?;
        let input = self.backup.try_clone()?;
        self.replace(path, before, Some((&input, Path::new(name))))
    }

    fn ensure_parent(&mut self, path: &Path) -> Result<()> {
        let parent = path.parent().ok_or_else(changed)?;
        if !parent.as_os_str().is_empty() && matches!(settings::look(&self.root, parent)?, settings::Found::Missing) {
            self.ensure_parent(parent)?;
            let (dir, name) = apart(&self.root, parent, false)?;
            let made = files::new_folder(&dir, name)?;
            self.changes.push(Change::Folder(parent.to_owned(), identity(&made)?));
        }
        Ok(())
    }

    pub(super) fn replace(&mut self, path: &Path, before: Option<Stamp>, from: Option<(&File, &Path)>) -> Result<()> {
        if before.is_none() {
            self.ensure_parent(path)?;
            if !matches!(settings::look(&self.root, path)?, settings::Found::Missing) {
                return Err(invalid(COLLISION));
            }
        }
        let (parent, name) = apart(&self.root, path, false)?;
        let saved = PathBuf::from(self.changes.len().to_string());
        let mut change = Replacement {
            path: path.to_owned(),
            saved,
            before: None,
            after: None,
        };
        if let Some(was) = before {
            if stamp(&parent, Path::new(name))? != Some(was) {
                return Err(invalid("A file in the child’s copy changed during the update."));
            }
            move_file(&parent, name, &self.backup, change.saved.as_os_str())?;
            change.before = Some(was);
        }
        self.changes.push(Change::File(change));
        let Some(Change::File(entry)) = self.changes.last_mut() else {
            return Err(changed());
        };
        if before.is_some() && stamp(&self.backup, &entry.saved)? != before {
            return Err(changed());
        }
        if let Some((input, file)) = from {
            let expected = stamp(input, file)?.ok_or_else(changed)?;
            let (dir, src) = apart(input, file, false)?;
            move_file(&dir, src, &parent, name)?;
            entry.after = Some(expected);
            if stamp(&parent, Path::new(name))? != Some(expected) {
                return Err(changed());
            }
        }
        Ok(())
    }

    pub(crate) fn finish(mut self) {
        self.accepted = self.decision.recv().is_ok();
        if self.accepted {
            self.locks.clear();
        }
    }

    fn undo_folder(&self, path: &Path, expected: &str) -> Result<()> {
        let (dir, name) = apart(&self.root, path, false)?;
        if identity(&folder(&dir, Path::new(name), false)?)? == expected {
            unlinkat(&dir, name, AtFlags::REMOVEDIR)?;
        }
        Ok(())
    }

    fn restore(&self, change: &Replacement) -> Result<()> {
        let (dir, name) = apart(&self.root, &change.path, false)?;
        if let Some(installed) = change.after {
            if stamp(&dir, Path::new(name))? != Some(installed) {
                return Err(changed());
            }
            let take = OsStr::new("restoring");
            move_file(&dir, name, &self.backup, take)?;
            if stamp(&self.backup, Path::new(take)) != Ok(Some(installed)) {
                move_file(&self.backup, take, &dir, name)?;
                return Err(changed());
            }
            unlinkat(&self.backup, take, AtFlags::empty())?;
        }
        if change.before.is_some() {
            move_file(&self.backup, change.saved.as_os_str(), &dir, name)?;
        }
        Ok(())
    }
}

impl Drop for Journal {
    fn drop(&mut self) {
        for change in self.changes.iter().rev() {
            match change {
                Change::Folder(path, id) if !self.accepted => {
                    let _ = self.undo_folder(path, id);
                }
                Change::Pruned(path, mode) if !self.accepted => {
                    if let Ok((dir, name)) = apart(&self.root, path, false) {
                        let _ = mkdirat(&dir, name, *mode);
                    }
                }
                Change::File(file) if !self.accepted => {
                    let _ = self.restore(file);
                }
                Change::File(file) if file.before.is_some() && stamp(&self.backup, &file.saved) == Ok(file.before) => {
                    let _ = unlinkat(&self.backup, &file.saved, AtFlags::empty());
                }
                _ => {}
            }
        }
        self.locks.clear();
        let _ = unlinkat(&self.git, &self.name, AtFlags::REMOVEDIR);
    }
}
