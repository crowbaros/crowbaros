//! The real files, reached one folder at a time and never through a link.
//!
//! Each folder on the way is opened from the one above it and must be root's,
//! open to everyone to read and to root alone to change, with no access list
//! that says otherwise. What is done to a
//! file is done through its opened folder, so a folder swapped meanwhile
//! leads nowhere else. A path that cannot be reached so, one that cannot be
//! read and one that holds something else all look the same from here: they
//! do not hold what was expected.

use super::edits::{Edit, Held};
use crate::sys;
use crowbar_ipc::root_helper::{applied_attributes, applied_owner};
use std::fs::{File, Metadata, OpenOptions, Permissions};
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt, fchown};
use std::path::{Path, PathBuf};

const ACCESS_LIST: &[u8] = b"system.posix_acl_";

/// The file system the changes are made in, and the account and group that
/// own all of it.
#[derive(Clone, Debug)]
pub(in crate::root_helper) struct Tree {
    pub(in crate::root_helper) root: PathBuf,
    pub(in crate::root_helper) owner: (u32, u32),
}

fn entry(folder: &File, name: &str) -> PathBuf {
    Path::new("/proc/self/fd")
        .join(folder.as_raw_fd().to_string())
        .join(name)
}

fn unsafe_folder() -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        "a folder on the way to it cannot be trusted",
    )
}

impl Tree {
    fn folder_at(&self, path: &Path) -> io::Result<File> {
        let folder = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
            .open(path)?;
        let meta = folder.metadata()?;
        let listed = sys::attributes(&folder)?
            .split(|byte| *byte == 0)
            .any(|name| name.starts_with(ACCESS_LIST));
        if meta.uid() == self.owner.0 && meta.mode() & 0o077 == 0o055 && !listed {
            Ok(folder)
        } else {
            Err(unsafe_folder())
        }
    }

    pub(in crate::root_helper) fn folder<'a>(&self, path: &'a str) -> io::Result<(File, &'a str)> {
        let (folders, name) = path.rsplit_once('/').ok_or_else(unsafe_folder)?;
        let mut folder = self.folder_at(&self.root)?;
        for part in folders.split('/').filter(|part| !part.is_empty()) {
            folder = self.folder_at(&entry(&folder, part))?;
        }
        Ok((folder, name))
    }

    pub(in crate::root_helper) fn file(&self, path: &str) -> io::Result<Metadata> {
        let (folder, name) = self.folder(path)?;
        let meta = std::fs::symlink_metadata(entry(&folder, name))?;
        if meta.is_file() && meta.uid() == self.owner.0 {
            Ok(meta)
        } else {
            Err(io::Error::other("it is not root's own file"))
        }
    }

    /// Whether the file at `path` is exactly `expected`: root's, with one
    /// name, no attributes, those permissions and those bytes. `None` expects
    /// no file in a folder that is there.
    pub(super) fn holds(&self, path: &str, expected: Option<&Held>) -> bool {
        self.folder(path)
            .is_ok_and(|(folder, name)| self.entry_holds(&folder, name, expected))
    }

    fn entry_holds(&self, folder: &File, name: &str, expected: Option<&Held>) -> bool {
        let at = entry(folder, name);
        let found = match std::fs::symlink_metadata(&at) {
            Err(error) => return error.kind() == io::ErrorKind::NotFound && expected.is_none(),
            Ok(found) => found,
        };
        expected.is_some_and(|held| found.is_file() && self.file_holds(&at, held).unwrap_or(false))
    }

    fn file_holds(&self, at: &Path, held: &Held) -> io::Result<bool> {
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(at)?;
        let meta = file.metadata()?;
        let size = held.text.len() as u64;
        let same = meta.is_file()
            && applied_owner((meta.uid(), meta.gid()), self.owner, meta.nlink()).is_ok()
            && meta.mode() & 0o7777 == held.mode
            && meta.len() == size
            && applied_attributes(&sys::attributes(&file)?).is_ok();
        if !same {
            return Ok(false);
        }
        let mut bytes = Vec::with_capacity(held.text.len() + 1);
        file.take(size + 1).read_to_end(&mut bytes)?;
        Ok(bytes == held.text.as_bytes())
    }

    /// Writes what the file becomes to `temporary` beside it.
    pub(super) fn write(&self, edit: &Edit, temporary: &str) -> io::Result<()> {
        let Some(held) = &edit.after else {
            return Ok(());
        };
        let (folder, _) = self.folder(&edit.path)?;
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(entry(&folder, temporary))?;
        file.write_all(held.text.as_bytes())?;
        fchown(&file, Some(self.owner.0), Some(self.owner.1))?;
        file.set_permissions(Permissions::from_mode(held.mode))?;
        file.sync_all()
    }

    /// Puts what was written to `temporary` in the file's place, or removes
    /// the file, if it is still what the change expects. A new file is linked
    /// into place, which fails where one appeared meanwhile.
    pub(super) fn place(&self, edit: &Edit, temporary: &str) -> io::Result<()> {
        let (folder, name) = self.folder(&edit.path)?;
        if edit.before.is_some() && !self.entry_holds(&folder, name, edit.before.as_ref()) {
            return Err(io::Error::other("something else changed it meanwhile"));
        }
        let (at, temporary) = (entry(&folder, name), entry(&folder, temporary));
        match (&edit.before, &edit.after) {
            (_, None) => std::fs::remove_file(at),
            (Some(_), Some(_)) => std::fs::rename(temporary, at),
            (None, Some(_)) => std::fs::hard_link(temporary, at),
        }
    }

    /// Removes `temporary` from beside the file at `path`, and has the
    /// folder reach the disk.
    pub(super) fn settle(&self, path: &str, temporary: &str) -> io::Result<()> {
        let (folder, _) = self.folder(path)?;
        match std::fs::remove_file(entry(&folder, temporary)) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
            _ => folder.sync_all(),
        }
    }
}
