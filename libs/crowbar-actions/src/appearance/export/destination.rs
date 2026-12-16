// SPDX-License-Identifier: MIT

use super::ExportSource;
use crate::{ActionError, appearance::AppearancePaths};
use crowbar_theme::validation::PortableBundle;
use rustix::fs::{RenameFlags, renameat_with};
use std::{
    ffi::OsString,
    fs::{self, File},
    io,
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
};

pub(super) struct Destination {
    directory: PathBuf,
    parent: File,
    identity: (u64, u64),
    name: OsString,
}

fn local(path: &Path) -> Result<(), ActionError> {
    if !path.is_absolute() || path.as_os_str().as_encoded_bytes().contains(&0) || path.to_str().is_none() {
        return Err(ActionError::invalid_input("Choose an absolute local path."));
    }
    crowbar_fs::refuse_symlink_ancestors(path)
        .map_err(|_| ActionError::invalid_input("Choose a location without symbolic links."))
}

fn failure(error: io::Error) -> ActionError {
    match error.kind() {
        io::ErrorKind::AlreadyExists => ActionError::conflict("This name is taken. Choose a new folder name."),
        io::ErrorKind::PermissionDenied => ActionError::permission_denied("Choose a folder you can read and write."),
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory => {
            ActionError::invalid_input("Choose an existing folder for the export.")
        }
        _ => ActionError::io(format!("Could not export this design. {error}")),
    }
}

impl Destination {
    pub(super) fn inspect(paths: &AppearancePaths, path: &Path, source: &ExportSource) -> Result<Self, ActionError> {
        local(path)?;
        let name = path
            .file_name()
            .filter(|n| n.len() <= 255 && !n.to_string_lossy().contains(char::is_control))
            .ok_or_else(|| ActionError::invalid_input("Choose a new folder name."))?
            .to_owned();
        let directory = path
            .parent()
            .ok_or_else(|| ActionError::invalid_input("Choose a destination."))?
            .canonicalize()
            .map_err(failure)?;
        let target = directory.join(&name);
        match target.symlink_metadata() {
            Ok(_) => return Err(failure(io::ErrorKind::AlreadyExists.into())),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(failure(e)),
        }
        for managed in [paths.config_dir(), paths.system_themes_dir()] {
            if target.starts_with(managed) || managed.canonicalize().is_ok_and(|base| target.starts_with(&base)) {
                return Err(ActionError::invalid_input(
                    "Choose a location outside settings and installed themes.",
                ));
            }
        }
        let sources = source.sources();
        if sources.len() > 8 {
            return Err(ActionError::invalid_input("A theme can have at most seven parents."));
        }
        for source in sources {
            local(source)?;
            let mut root = source
                .canonicalize()
                .map_err(|_| ActionError::invalid_input("Check the local bundle and its parents."))?;
            if root.is_file() {
                root.pop();
            }
            if target.starts_with(root) {
                return Err(ActionError::invalid_input(
                    "Choose a location outside the original themes.",
                ));
            }
        }
        let parent = File::open(&directory).map_err(failure)?;
        let meta = parent.metadata().map_err(failure)?;
        if !meta.is_dir() {
            return Err(failure(io::ErrorKind::NotADirectory.into()));
        }
        Ok(Self {
            directory,
            parent,
            identity: (meta.dev(), meta.ino()),
            name,
        })
    }

    pub(super) fn identity(&self) -> (u64, u64) {
        self.identity
    }

    fn check(&self) -> Result<(), ActionError> {
        local(&self.directory)?;
        let meta = self.directory.metadata().map_err(failure)?;
        if (meta.dev(), meta.ino()) != self.identity {
            return Err(ActionError::conflict("The destination changed. Choose it again."));
        }
        Ok(())
    }

    pub(super) fn publish(self, copy: &PortableBundle) -> Result<(), ActionError> {
        self.check()?;
        let staging = tempfile::Builder::new()
            .prefix(".export-")
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir_in(&self.directory)
            .map_err(failure)?;
        let root = staging.path();
        let manifest = serde_json::to_vec_pretty(&copy.manifest).map_err(super::invalid_manifest)?;
        let write = |path: &Path, bytes: &[u8]| {
            crowbar_fs::write_atomic(
                path,
                bytes,
                crowbar_fs::WriteOptions::private().with_refuse_symlink_ancestors(true),
            )
            .map_err(failure)
        };
        write(&root.join("theme.json"), &manifest)?;
        for (name, text) in &copy.notices {
            write(&root.join(name), text.as_bytes())?;
        }
        for (name, bytes) in &copy.wallpapers {
            write(&root.join("wallpapers").join(name), bytes)?;
        }
        copy.verify(root)
            .map_err(|e| ActionError::io(format!("Could not verify the portable theme. {e}")))?;
        self.check()?;
        let staged = root
            .file_name()
            .ok_or_else(|| ActionError::internal("Missing export folder."))?;
        renameat_with(&self.parent, staged, &self.parent, &self.name, RenameFlags::NOREPLACE)
            .map_err(|e| failure(e.into()))?;
        let _ = staging.keep();
        let _ = self.parent.sync_all();
        Ok(())
    }
}
