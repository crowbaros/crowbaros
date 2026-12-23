// SPDX-License-Identifier: MIT
//! Makes a copy of the system's root that shares its blocks.
//!
//! The folders in [`EMPTY`] are made with nothing in them: other people's
//! files, what lasts no longer than the machine is up, how it starts, its logs
//! and the packages it downloaded. Links are copied as they are and never
//! followed.

use super::index::{Entry, FileEntry, Identity, Index};
use super::isolation::COVERED;
use super::store::{KEPT, ROOT, failed};
use super::{Share, Watch, tree};
use crate::error::ActionError;
use crowbar_ipc::root_helper::{AppliedFileRule, applied_owner};
use rustix::fs::{
    AtFlags, FileType, Mode, OFlags, Stat, Timespec, Timestamps, fchmod, futimens, mkdirat, openat, readlinkat, statat,
    symlinkat, unlinkat, utimensat,
};
use rustix::io::Errno;
use serde::{Deserialize, Serialize};
use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::os::unix::ffi::OsStringExt;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

pub(super) const MAX_DEPTH: usize = 128;

pub(super) const EMPTY: [&str; 11] = [
    "boot",
    "dev",
    "home",
    "proc",
    "root",
    "run",
    "sys",
    "tmp",
    "var/cache/xbps",
    "var/log",
    "var/tmp",
];

/// What a new copy left out of the system it was made from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LeftOut {
    /// Files and folders this account cannot read.
    pub unreadable: u64,
    /// Files and folders another file system is mounted on.
    pub mounted: u64,
    /// Sockets, pipes, devices, the copies themselves and what is nested deeper
    /// than 128 folders.
    pub special: u64,
    /// Files whose blocks cannot be shared.
    pub not_shared: u64,
}

pub(super) struct Builder<'a> {
    share: Share,
    watch: Watch<'a>,
    owner: (u32, u32),
    store: (u64, u64),
    kept: File,
    copies: u64,
    shared: bool,
    pub(super) index: Index,
    pub(super) left_out: LeftOut,
}

fn place(file: &File) -> std::io::Result<(u64, u64)> {
    file.metadata().map(|meta| (meta.dev(), meta.ino()))
}

fn times(stat: &Stat) -> Timestamps {
    let at = |tv_sec, tv_nsec| Timespec {
        tv_sec,
        tv_nsec: tv_nsec as _,
    };
    Timestamps {
        last_access: at(stat.st_atime, stat.st_atime_nsec),
        last_modification: at(stat.st_mtime, stat.st_mtime_nsec),
    }
}

const fn unreadable(error: Errno) -> bool {
    matches!(error, Errno::ACCESS | Errno::PERM)
}

fn no_sharing() -> ActionError {
    ActionError::unavailable(
        "This disk cannot share a file's blocks between two copies, so a system copy would fill it. None was made.",
    )
}

fn new_folder(parent: &File, name: &OsStr) -> rustix::io::Result<File> {
    mkdirat(parent, name, Mode::RWXU)?;
    tree::open_folder(parent, name)
}

fn new_file(parent: &File, name: &OsStr) -> rustix::io::Result<File> {
    openat(
        parent,
        name,
        OFlags::RDWR | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::RUSR | Mode::WUSR,
    )
    .map(File::from)
}

impl<'a> Builder<'a> {
    pub(super) fn new(
        source: &File,
        store: &File,
        copy: &File,
        share: Share,
        watch: Watch<'a>,
    ) -> Result<Self, ActionError> {
        let io = |error| failed("start the system copy", error);
        let root = source.metadata().map_err(io)?;
        Ok(Self {
            share,
            watch,
            owner: (root.uid(), root.gid()),
            store: place(store).map_err(io)?,
            kept: new_folder(copy, OsStr::new(KEPT)).map_err(|error| io(error.into()))?,
            copies: 0,
            shared: false,
            index: Index::new(),
            left_out: LeftOut::default(),
        })
    }

    pub(super) fn build(&mut self, source: &File, copy: &File) -> Result<(), ActionError> {
        let io = |error: Errno| failed("make the system copy", error);
        let root = new_folder(copy, OsStr::new(ROOT)).map_err(io)?;
        let names = tree::names(source).map_err(io)?;
        self.folder((source, names), &root, Path::new(""), 0)?;
        for name in COVERED {
            if !self.index.contains_key(Path::new(name)) {
                let folder = new_folder(&root, OsStr::new(name)).map_err(io)?;
                self.folder_made(&folder, Path::new(name), 0o755)?;
            }
        }
        for name in ["etc", "usr"] {
            if !matches!(self.index.get(Path::new(name)), Some(Entry::Folder { .. })) {
                return Err(ActionError::unavailable(format!(
                    "This account cannot copy the system's /{name}, so no copy was made."
                )));
            }
        }
        if !self.shared {
            return Err(no_sharing());
        }
        self.folder_made(&root, Path::new(""), 0o755)
    }

    fn folder_made(&mut self, folder: &File, path: &Path, mode: u32) -> Result<(), ActionError> {
        fchmod(folder, Mode::from_raw_mode(mode)).map_err(|error| failed("make a folder in the system copy", error))?;
        self.index.insert(path.to_owned(), Entry::Folder { mode });
        Ok(())
    }

    fn leave_out(&mut self, path: &Path, count: fn(&mut LeftOut) -> &mut u64) {
        *count(&mut self.left_out) += 1;
        self.index.insert(path.to_owned(), Entry::LeftOut);
    }

    fn leave_out_for(&mut self, path: &Path, error: Errno) -> Result<(), ActionError> {
        match error {
            Errno::NOENT => {}
            Errno::XDEV => self.leave_out(path, |out| &mut out.mounted),
            error if unreadable(error) => self.leave_out(path, |out| &mut out.unreadable),
            error => return Err(failed(&format!("copy /{}", path.display()), error)),
        }
        Ok(())
    }

    fn folder(
        &mut self,
        (source, names): (&File, Vec<OsString>),
        copy: &File,
        path: &Path,
        depth: usize,
    ) -> Result<(), ActionError> {
        for name in names {
            self.watch.check("No system copy was made.")?;
            let path = path.join(&name);
            let stat = match statat(source, &name, AtFlags::SYMLINK_NOFOLLOW) {
                Err(error) => {
                    self.leave_out_for(&path, error)?;
                    continue;
                }
                Ok(stat) => stat,
            };
            self.entry(source, copy, &name, &path, &stat, depth)
                .map_err(|error| match error {
                    Failure::Io(error) => failed(&format!("copy /{}", path.display()), error),
                    Failure::Refused(error) => error,
                })?;
        }
        Ok(())
    }

    fn entry(
        &mut self,
        source: &File,
        copy: &File,
        name: &OsStr,
        path: &Path,
        stat: &Stat,
        depth: usize,
    ) -> Result<(), Failure> {
        let mode = stat.st_mode & 0o7777;
        if EMPTY.iter().any(|empty| path == Path::new(empty)) {
            let folder = new_folder(copy, name)?;
            let mode = match FileType::from_raw_mode(stat.st_mode) {
                FileType::Directory => mode,
                _ => 0o755,
            };
            return Ok(self.folder_made(&folder, path, mode)?);
        }
        match FileType::from_raw_mode(stat.st_mode) {
            FileType::Directory if depth >= MAX_DEPTH => self.leave_out(path, |out| &mut out.special),
            FileType::Directory => {
                let opened =
                    tree::open_folder(source, name).and_then(|from| tree::names(&from).map(|names| (from, names)));
                let (from, names) = match opened {
                    Err(error) => return Ok(self.leave_out_for(path, error)?),
                    Ok(opened) => opened,
                };
                if place(&from)? == self.store {
                    self.leave_out(path, |out| &mut out.special);
                    return Ok(());
                }
                let to = new_folder(copy, name)?;
                self.folder((&from, names), &to, path, depth + 1)?;
                self.folder_made(&to, path, mode)?;
                futimens(&to, &times(stat))?;
            }
            FileType::RegularFile => self.file(source, copy, name, path, stat)?,
            FileType::Symlink => {
                let target = match readlinkat(source, name, Vec::new()) {
                    Err(error) => return Ok(self.leave_out_for(path, error)?),
                    Ok(target) => OsString::from_vec(target.into_bytes()),
                };
                symlinkat(&target, copy, name)?;
                utimensat(copy, name, &times(stat), AtFlags::SYMLINK_NOFOLLOW)?;
                self.index.insert(path.to_owned(), Entry::Link { target });
            }
            _ => self.leave_out(path, |out| &mut out.special),
        }
        Ok(())
    }

    fn share(&mut self, to: &File, from: &File) -> Result<bool, Failure> {
        match (self.share)(to, from) {
            Ok(()) => {
                self.shared = true;
                Ok(true)
            }
            Err(Errno::OPNOTSUPP | Errno::XDEV | Errno::NOTTY | Errno::NOSYS) => Err(no_sharing().into()),
            Err(Errno::INVAL | Errno::PERM | Errno::TXTBSY) => Ok(false),
            Err(error) => Err(error.into()),
        }
    }

    fn file(&mut self, source: &File, copy: &File, name: &OsStr, path: &Path, stat: &Stat) -> Result<(), Failure> {
        let from = match tree::open_file(source, Path::new(name)) {
            Err(error) => return Ok(self.leave_out_for(path, error)?),
            Ok(from) => from,
        };
        let system = from.metadata()?;
        if (system.dev(), system.ino()) != (stat.st_dev, stat.st_ino) || !system.is_file() {
            return Err(ActionError::conflict("The system changed while it was copied. Try again.").into());
        }
        let to = new_file(copy, name)?;
        if system.len() > 0 && !self.share(&to, &from)? {
            unlinkat(copy, name, AtFlags::empty())?;
            self.leave_out(path, |out| &mut out.not_shared);
            return Ok(());
        }
        let (kept, fixed) = if path.starts_with("etc") {
            self.copies += 1;
            let kept = new_file(&self.kept, OsStr::new(&self.copies.to_string()))?;
            if to.metadata()?.len() > 0 && !self.share(&kept, &to)? {
                return Err(no_sharing().into());
            }
            (
                Some(self.copies),
                fixed(&from, (system.uid(), system.gid()), self.owner, system.nlink()),
            )
        } else {
            (None, None)
        };
        let mode = system.mode() & 0o7777;
        fchmod(&to, Mode::from_raw_mode(mode))?;
        futimens(&to, &times(stat))?;
        self.index.insert(
            path.to_owned(),
            Entry::File(FileEntry {
                mode,
                identity: identity(&to)?,
                kept,
                fixed,
            }),
        );
        Ok(())
    }
}

fn fixed(file: &File, owner: (u32, u32), root: (u32, u32), names: u64) -> Option<AppliedFileRule> {
    match applied_owner(owner, root, names) {
        Ok(()) => tree::has_attributes(file).then_some(AppliedFileRule::Attributes),
        Err(rule) => Some(rule),
    }
}

pub(super) fn identity(file: &File) -> std::io::Result<Identity> {
    let meta = file.metadata()?;
    Ok(Identity {
        inode: meta.ino(),
        size: meta.len(),
        changed: (meta.ctime(), meta.ctime_nsec()),
    })
}

enum Failure {
    Io(std::io::Error),
    Refused(ActionError),
}

impl From<std::io::Error> for Failure {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<Errno> for Failure {
    fn from(error: Errno) -> Self {
        Self::Io(error.into())
    }
}

impl From<ActionError> for Failure {
    fn from(error: ActionError) -> Self {
        Self::Refused(error)
    }
}
