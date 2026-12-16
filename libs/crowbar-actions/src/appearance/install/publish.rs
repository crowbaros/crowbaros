// SPDX-License-Identifier: MIT

use crate::ActionError;
use rustix::fs::{RenameFlags, renameat_with};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::{self, Read},
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
};
use tempfile::TempDir;

fn failure(error: io::Error) -> ActionError {
    match error.kind() {
        io::ErrorKind::PermissionDenied => ActionError::permission_denied("Cannot write the theme folder."),
        _ => ActionError::io("Could not save the theme files."),
    }
}

pub(super) enum Publication {
    Saved,
    Taken,
}

pub(super) struct Staging {
    folder: TempDir,
    parent: File,
    identity: (u64, u64),
    files: BTreeMap<PathBuf, Vec<u8>>,
}

fn identity(file: &File) -> io::Result<(u64, u64)> {
    let meta = file.metadata()?;
    Ok((meta.dev(), meta.ino()))
}

impl Staging {
    pub(super) fn prepare(dir: &Path, files: BTreeMap<PathBuf, Vec<u8>>) -> Result<Self, ActionError> {
        crowbar_fs::refuse_symlink_ancestors(dir)
            .and_then(|()| crowbar_fs::ensure_dir(dir, 0o700))
            .map_err(failure)?;
        let parent = File::open(dir).map_err(failure)?;
        let folder = tempfile::Builder::new()
            .prefix(".release-")
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir_in(dir)
            .map_err(failure)?;
        let identity = File::open(folder.path()).and_then(|f| identity(&f)).map_err(failure)?;
        for (name, bytes) in &files {
            crowbar_fs::write_atomic(
                &folder.path().join(name),
                bytes,
                crowbar_fs::WriteOptions::private().with_refuse_symlink_ancestors(true),
            )
            .map_err(failure)?;
        }
        Ok(Self {
            folder,
            parent,
            identity,
            files,
        })
    }

    fn intact(&self) -> bool {
        let root = self.folder.path();
        let mut entries = BTreeSet::new();
        for name in self.files.keys() {
            entries.extend(name.ancestors().filter(|p| !p.as_os_str().is_empty()));
        }
        let mut dirs = vec![PathBuf::new()];
        let mut buffer = [0; 16384];
        while let Some(dir) = dirs.pop() {
            let directory = root.join(&dir);
            if !directory
                .symlink_metadata()
                .is_ok_and(|meta| meta.is_dir() && meta.mode() & 0o7777 == 0o700)
            {
                return false;
            }
            let Ok(list) = directory.read_dir() else {
                return false;
            };
            for entry in list {
                let Ok(entry) = entry else { return false };
                let name = dir.join(entry.file_name());
                if !entries.remove(name.as_path()) {
                    return false;
                }
                let Some(expected) = self.files.get(&name) else {
                    dirs.push(name);
                    continue;
                };
                let size = expected.len() as u64;
                let Ok((mut file, meta)) = crowbar_fs::open_regular_beneath_nofollow(root, &name, Some(size)) else {
                    return false;
                };
                if meta.nlink() != 1 || meta.len() != size || meta.mode() & 0o7777 != 0o600 {
                    return false;
                }
                for chunk in expected.chunks(buffer.len()) {
                    let actual = &mut buffer[..chunk.len()];
                    if file.read_exact(actual).is_err() || actual != chunk {
                        return false;
                    }
                }
                if !matches!(file.read(&mut buffer[..1]), Ok(0)) {
                    return false;
                }
            }
        }
        entries.is_empty()
    }

    pub(super) fn publish(self, name: &str, cancelled: &dyn Fn() -> bool) -> Result<Publication, ActionError> {
        let root = self.folder.path();
        let changed = || ActionError::conflict("The staged files changed. Check the release again.");
        let dir = root.parent().ok_or_else(changed)?;
        let staged = root.file_name().ok_or_else(changed)?;
        if crowbar_fs::refuse_symlink_ancestors(root).is_err()
            || !self.intact()
            || crowbar_fs::open_dir_beneath_nofollow(dir, Path::new(staged))
                .and_then(|f| identity(&f))
                .ok()
                != Some(self.identity)
            || File::open(dir).and_then(|f| identity(&f)).ok() != identity(&self.parent).ok()
        {
            return Err(changed());
        }
        if cancelled() {
            return Err(ActionError::conflict("Cancelled before saving the theme."));
        }
        match renameat_with(&self.parent, staged, &self.parent, name, RenameFlags::NOREPLACE) {
            Ok(()) => {}
            Err(rustix::io::Errno::EXIST) => return Ok(Publication::Taken),
            Err(error) => return Err(failure(error.into())),
        }
        let _ = self.folder.keep();
        let _ = self.parent.sync_all();
        Ok(Publication::Saved)
    }
}
