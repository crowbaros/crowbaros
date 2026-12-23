// SPDX-License-Identifier: MIT
//! Folders reached one name at a time, through no link and onto no other
//! mounted file system.
//!
//! [`remove`] lifts each nested folder up to the top before it empties it, so
//! no depth is too deep for it. It opens up a folder a command closed. It ends
//! with [`Errno::CANCELED`] when it is told to stop.

use rustix::fs::{
    AtFlags, Dir, Mode, OFlags, RenameFlags, ResolveFlags, flistxattr, openat, openat2, renameat_with, unlinkat,
};
use rustix::io::{Errno, Result};
use std::ffi::{OsStr, OsString};
use std::fs::{File, Permissions, set_permissions};
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

const FOLDER: OFlags = OFlags::RDONLY.union(OFlags::DIRECTORY).union(OFlags::CLOEXEC);

pub(super) fn open(folder: &File, path: &Path, flags: OFlags) -> Result<File> {
    openat2(
        folder,
        path,
        flags | OFlags::CLOEXEC | OFlags::NOFOLLOW,
        Mode::empty(),
        ResolveFlags::BENEATH | ResolveFlags::NO_SYMLINKS | ResolveFlags::NO_MAGICLINKS | ResolveFlags::NO_XDEV,
    )
    .map(File::from)
}

pub(super) fn open_folder(folder: &File, name: &OsStr) -> Result<File> {
    open(folder, Path::new(name), FOLDER)
}

pub(super) fn open_file(folder: &File, path: &Path) -> Result<File> {
    open(folder, path, OFlags::RDONLY | OFlags::NONBLOCK)
}

pub(super) fn names(folder: &File) -> Result<Vec<OsString>> {
    let mut names = Vec::new();
    for entry in Dir::read_from(folder)? {
        let entry = entry?;
        let name = entry.file_name().to_bytes();
        if name != b"." && name != b".." {
            names.push(OsStr::from_bytes(name).to_owned());
        }
    }
    names.sort_unstable();
    Ok(names)
}

fn open_to_empty(parent: &File, name: &OsStr) -> Result<File> {
    let held = open(parent, Path::new(name), OFlags::PATH | OFlags::DIRECTORY)?;
    let io = |error: std::io::Error| Errno::from_io_error(&error).unwrap_or(Errno::IO);
    let mode = held.metadata().map_err(io)?.permissions().mode();
    if mode & 0o700 != 0o700 {
        set_permissions(
            format!("/proc/self/fd/{}", held.as_raw_fd()),
            Permissions::from_mode(0o700),
        )
        .map_err(io)?;
    }
    openat(&held, ".", FOLDER, Mode::empty()).map(File::from)
}

pub(super) fn has_attributes(file: &File) -> bool {
    let mut names = [0; 4096];
    match flistxattr(file, &mut names) {
        Ok(length) => names[..length]
            .split(|byte| *byte == 0)
            .any(|name| !name.is_empty() && !name.starts_with(b"btrfs.")),
        Err(error) => error != Errno::OPNOTSUPP,
    }
}

pub(super) fn unless_gone(result: Result<()>) -> Result<()> {
    match result {
        Err(Errno::NOENT) => Ok(()),
        other => other,
    }
}

pub(super) fn remove(parent: &File, name: &OsStr, stop: &dyn Fn() -> bool) -> Result<()> {
    match unlinkat(parent, name, AtFlags::empty()) {
        Err(Errno::ISDIR) => {}
        other => return unless_gone(other),
    }
    let top = match open_to_empty(parent, name) {
        Err(Errno::NOENT) => return Ok(()),
        other => other?,
    };
    let mut lifted = 0_u64;
    let mut waiting = Vec::new();
    for name in names(&top)? {
        going_on(stop)?;
        match unlinkat(&top, &name, AtFlags::empty()) {
            Err(Errno::ISDIR) => waiting.push(name),
            other => unless_gone(other)?,
        }
    }
    while let Some(folder) = waiting.pop() {
        going_on(stop)?;
        let held = match open_to_empty(&top, &folder) {
            Err(Errno::NOENT) => continue,
            other => other?,
        };
        for name in names(&held)? {
            going_on(stop)?;
            match unlinkat(&held, &name, AtFlags::empty()) {
                Err(Errno::ISDIR) => waiting.extend(lift(&held, &name, &top, &mut lifted, stop)?),
                other => unless_gone(other)?,
            }
        }
        unless_gone(unlinkat(&top, &folder, AtFlags::REMOVEDIR))?;
    }
    unless_gone(unlinkat(parent, name, AtFlags::REMOVEDIR))
}

fn going_on(stop: &dyn Fn() -> bool) -> Result<()> {
    if stop() { Err(Errno::CANCELED) } else { Ok(()) }
}

fn lift(
    folder: &File,
    name: &OsStr,
    top: &File,
    lifted: &mut u64,
    stop: &dyn Fn() -> bool,
) -> Result<Option<OsString>> {
    if unlinkat(folder, name, AtFlags::REMOVEDIR).is_ok() {
        return Ok(None);
    }
    match open_to_empty(folder, name) {
        Err(Errno::NOENT) => return Ok(None),
        other => other?,
    };
    loop {
        *lifted += 1;
        let raised = OsString::from(format!(".lifted-{lifted}"));
        match renameat_with(folder, name, top, &raised, RenameFlags::NOREPLACE) {
            Ok(()) => return Ok(Some(raised)),
            Err(Errno::EXIST) => {}
            Err(Errno::NOENT) => return Ok(None),
            Err(Errno::XDEV) => return remove(folder, name, stop).map(|()| None),
            Err(error) => return Err(error),
        }
    }
}
