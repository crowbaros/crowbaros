// SPDX-License-Identifier: MIT
use crate::config::{WriteOptions, staged_write};
use rustix::fs::{CWD, RenameFlags, renameat_with};
use std::{
    fs::{self, Metadata, Permissions},
    io,
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, PartialEq, Eq)]
struct Version {
    identity: (u64, u64),
    mode: u32,
    size: u64,
    modified: (i64, i64),
    changed: (i64, i64),
}

impl Version {
    fn of(meta: &Metadata) -> Self {
        Self {
            identity: (meta.dev(), meta.ino()),
            mode: meta.mode(),
            size: meta.len(),
            modified: (meta.mtime(), meta.mtime_nsec()),
            changed: (meta.ctime(), meta.ctime_nsec()),
        }
    }
}

/// A save destination and the file and directory identities seen when choosing it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileTarget {
    path: PathBuf,
    directory: (u64, u64),
    version: Option<Version>,
}

impl FileTarget {
    /// Resolve the containing directory and refuse symbolic links or special files at the leaf.
    pub fn inspect(path: &Path) -> io::Result<Self> {
        let name = path.file_name().ok_or_else(|| io::Error::other("Choose a file name"))?;
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."))
            .canonicalize()?;
        let dir = fs::metadata(&parent)?;
        let path = parent.join(name);
        let version = match fs::symlink_metadata(&path) {
            Ok(meta) if meta.is_file() => Some(Version::of(&meta)),
            Ok(_) => return Err(io::Error::other("Choose a regular file, without a link")),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(error),
        };
        Ok(Self {
            path,
            directory: (dir.dev(), dir.ino()),
            version,
        })
    }

    /// Full path with its parent resolved.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Whether the file existed at inspection.
    pub fn exists(&self) -> bool {
        self.version.is_some()
    }

    /// Refuse an intervening change to the directory, file or absence of the file.
    pub fn verify(&self) -> io::Result<()> {
        if Self::inspect(&self.path).as_ref().is_ok_and(|current| current == self) {
            Ok(())
        } else {
            Err(io::Error::other("The destination changed."))
        }
    }

    /// Sync a private temporary file, recheck the destination, then publish by atomic rename.
    /// A new file never replaces an entry. For replacement the check precedes the rename.
    pub fn write(&self, bytes: &[u8]) -> io::Result<Self> {
        self.verify()?;
        let permissions = self.version.as_ref().map(|v| Permissions::from_mode(v.mode & 0o777));
        staged_write(
            &self.path,
            bytes,
            WriteOptions::private(),
            permissions,
            "save",
            |temp, file| {
                self.verify()?;
                if self.exists() {
                    fs::rename(temp, &self.path)?;
                } else {
                    renameat_with(CWD, temp, CWD, &self.path, RenameFlags::NOREPLACE)?;
                }
                Ok(Self {
                    version: Some(Version::of(&file.metadata()?)),
                    ..self.clone()
                })
            },
        )
    }
}
