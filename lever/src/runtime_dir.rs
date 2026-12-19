// SPDX-License-Identifier: MIT
//! Verified runtime directory opening, exclusive `0600` file creation, and
//! startup orphan sweeps using directory descriptors and `O_NOFOLLOW`.

use crate::sys;
use rustix::fs::{AtFlags, Dir, FileType, Mode, OFlags, fchmod, fstat, mkdirat, open, openat, statat, unlinkat};
use std::ffi::{CString, OsStr};
use std::fs::File;
use std::io::{self, Write};
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::path::{Component, Path, PathBuf};

/// Normalizes an absolute directory path by stripping `.` and trailing `/`
/// components (rejecting relative paths, `..`, and prefixes) so `O_NOFOLLOW`
/// on Linux never follows a symlinked directory ending with `/` or `/.`.
pub(crate) fn normalize_abs_dir(path: &Path) -> Option<PathBuf> {
    if !path.is_absolute() {
        return None;
    }
    let mut normalized = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::RootDir => normalized.push(comp.as_os_str()),
            Component::Normal(part) => normalized.push(part),
            Component::CurDir => {}
            Component::ParentDir | Component::Prefix(_) => return None,
        }
    }
    let bytes = normalized.as_os_str().as_bytes();
    let mut end = bytes.len();
    while end > 1 && bytes[end - 1] == b'/' {
        end -= 1;
    }
    Some(PathBuf::from(OsStr::from_bytes(&bytes[..end])))
}

/// Resolves a verified runtime root from `XDG_RUNTIME_DIR`.
/// Returns `None` when unset, empty, relative, or containing `..`.
pub(crate) fn volatile_runtime_root(xdg_runtime: Option<&OsStr>) -> Option<PathBuf> {
    let rt = xdg_runtime.filter(|v| !v.is_empty())?;
    normalize_abs_dir(Path::new(rt))
}

pub(crate) fn open_verified_root_dir(root: &Path, expected_uid: Option<u32>) -> Option<OwnedFd> {
    let clean = normalize_abs_dir(root)?;
    let meta = std::fs::symlink_metadata(&clean).ok()?;
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return None;
    }
    let owned = open(
        &clean,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .ok()?;
    verify_dir_fd(owned.as_fd(), expected_uid).then_some(owned)
}

fn verify_dir_fd(fd: BorrowedFd<'_>, expected_uid: Option<u32>) -> bool {
    let Ok(stat) = fstat(fd) else {
        return false;
    };
    if FileType::from_raw_mode(stat.st_mode as _) != FileType::Directory {
        return false;
    }
    expected_uid.is_none_or(|uid| stat.st_uid == uid)
}

pub(crate) fn open_verified_subdir(
    parent: BorrowedFd<'_>,
    name: &str,
    uid: u32,
    create_mode: Option<u32>,
) -> Option<OwnedFd> {
    if let Some(mode) = create_mode
        && let Err(err) = mkdirat(parent, name, Mode::from_raw_mode(mode as _))
        && err != rustix::io::Errno::EXIST
    {
        return None;
    }
    let owned = openat(
        parent,
        name,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .ok()?;
    if !verify_dir_fd(owned.as_fd(), Some(uid)) {
        return None;
    }
    if let Some(mode) = create_mode
        && fchmod(owned.as_fd(), Mode::from_raw_mode(mode as _)).is_err()
    {
        return None;
    }
    Some(owned)
}

/// Opens (and optionally creates with `0700`) `<runtime_root>/crowbar-lever/<subdir>`
/// under strict ownership/symlink verification.
pub(crate) fn open_verified_lever_subdir(runtime_root: &Path, uid: u32, subdir: &str, create: bool) -> Option<OwnedFd> {
    let mode = create.then_some(0o700);
    let root_fd = open_verified_root_dir(runtime_root, Some(uid))?;
    let lever_fd = open_verified_subdir(root_fd.as_fd(), "crowbar-lever", uid, mode)?;
    open_verified_subdir(lever_fd.as_fd(), subdir, uid, mode)
}

/// Opens (and optionally creates with `0700`) a Lever runtime subdir from
/// `XDG_RUNTIME_DIR`, or falls back to `<temp_dir>/crowbar-lever-<uid>/<subdir>`
/// when `XDG_RUNTIME_DIR` is unset/empty and `allow_temp_fallback` is true.
pub(crate) fn open_lever_runtime_subdir(
    xdg_runtime: Option<&OsStr>,
    uid: u32,
    subdir: &str,
    create: bool,
    allow_temp_fallback: bool,
) -> Result<(OwnedFd, PathBuf), String> {
    let mode = create.then_some(0o700);
    if let Some(rt) = xdg_runtime.filter(|s| !s.is_empty()) {
        let root_path = normalize_abs_dir(Path::new(rt))
            .ok_or_else(|| "XDG_RUNTIME_DIR is not a clean absolute directory".to_string())?;
        let root_fd = open_verified_root_dir(&root_path, Some(uid))
            .ok_or_else(|| "XDG_RUNTIME_DIR failed UID/symlink directory verification".to_string())?;
        let lever_fd = open_verified_subdir(root_fd.as_fd(), "crowbar-lever", uid, mode)
            .ok_or_else(|| "could not open verified crowbar-lever runtime dir".to_string())?;
        let sub_fd = open_verified_subdir(lever_fd.as_fd(), subdir, uid, mode)
            .ok_or_else(|| format!("could not open verified {subdir} runtime dir"))?;
        return Ok((sub_fd, root_path.join("crowbar-lever").join(subdir)));
    }

    if !allow_temp_fallback {
        return Err("XDG_RUNTIME_DIR is unset or empty".to_string());
    }

    let tmp_raw = std::env::temp_dir();
    let tmp_path =
        normalize_abs_dir(&tmp_raw).ok_or_else(|| "temp dir is not a valid absolute directory".to_string())?;
    let tmp_fd = open_verified_root_dir(&tmp_path, None)
        .ok_or_else(|| "temp dir failed directory/symlink verification".to_string())?;
    let user_dir_name = format!("crowbar-lever-{uid}");
    let parent_fd = open_verified_subdir(tmp_fd.as_fd(), &user_dir_name, uid, mode)
        .ok_or_else(|| "private runtime fallback directory failed ownership/symlink verification".to_string())?;
    let sub_fd = open_verified_subdir(parent_fd.as_fd(), subdir, uid, mode)
        .ok_or_else(|| format!("could not open verified {subdir} fallback dir"))?;
    Ok((sub_fd, tmp_path.join(user_dir_name).join(subdir)))
}

pub(crate) fn open_private_file_at(dir_fd: BorrowedFd<'_>, filename: &str) -> io::Result<File> {
    let fd = openat(
        dir_fd,
        filename,
        OFlags::CREATE | OFlags::EXCL | OFlags::WRONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::from_raw_mode(0o600),
    )
    .map_err(io::Error::from)?;
    let file = File::from(fd);
    if let Err(err) = sys::fchmod(&file, 0o600) {
        unlink_at(dir_fd, filename);
        return Err(err);
    }
    Ok(file)
}

/// Atomically creates a `0600` regular file inside `dir_fd` using `O_CREAT | O_EXCL | O_NOFOLLOW`.
/// Unlinks the partial entry on write error.
pub(crate) fn create_private_file_at(
    dir_fd: BorrowedFd<'_>,
    filename: &str,
    bytes: &[u8],
    flush_file: bool,
) -> io::Result<()> {
    let mut file = open_private_file_at(dir_fd, filename)?;
    let write_res = file
        .write_all(bytes)
        .and_then(|()| if flush_file { file.flush() } else { Ok(()) });
    if let Err(err) = write_res {
        let _ = unlinkat(dir_fd, filename, AtFlags::empty());
        return Err(err);
    }
    Ok(())
}

pub(crate) fn unlink_at(dir_fd: BorrowedFd<'_>, filename: &str) {
    let _ = unlinkat(dir_fd, filename, AtFlags::empty());
}

/// Sweeps regular files owned by `uid` in `dir_fd` matching `should_sweep`
/// without following symlinks.
pub(crate) fn sweep_regular_files_at(dir_fd: BorrowedFd<'_>, uid: u32, mut should_sweep: impl FnMut(&[u8]) -> bool) {
    let Ok(dir) = Dir::read_from(dir_fd) else {
        return;
    };
    let mut names: Vec<CString> = Vec::new();
    for entry in dir {
        let Ok(entry) = entry else {
            continue;
        };
        let name = entry.file_name();
        if should_sweep(name.to_bytes()) {
            names.push(name.to_owned());
        }
    }
    for name in names {
        if let Ok(stat) = statat(dir_fd, &name, AtFlags::SYMLINK_NOFOLLOW)
            && FileType::from_raw_mode(stat.st_mode as _) == FileType::RegularFile
            && stat.st_uid == uid
        {
            let _ = unlinkat(dir_fd, &name, AtFlags::empty());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_abs_dir_strips_dot_and_trailing_slashes_and_rejects_parent_or_relative() {
        assert_eq!(
            normalize_abs_dir(Path::new("/run/user/1000/")),
            Some(PathBuf::from("/run/user/1000"))
        );
        assert_eq!(
            normalize_abs_dir(Path::new("/run/user/1000/.")),
            Some(PathBuf::from("/run/user/1000"))
        );
        assert_eq!(normalize_abs_dir(Path::new("/")), Some(PathBuf::from("/")));
        assert!(normalize_abs_dir(Path::new("relative/dir")).is_none());
        assert!(normalize_abs_dir(Path::new("/run/user/../etc")).is_none());
        assert!(volatile_runtime_root(None).is_none());
        assert!(volatile_runtime_root(Some(OsStr::new(""))).is_none());
    }
}
