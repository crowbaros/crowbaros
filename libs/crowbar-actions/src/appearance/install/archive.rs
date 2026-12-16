// SPDX-License-Identifier: MIT

use super::{
    ThemePackagesPort,
    package::{self, Package},
};
use crate::ActionError;
use crowbar_theme::validate_filename;
use sha2::{Digest, Sha256};
use std::{collections::BTreeSet, io::Read, os::unix::fs::MetadataExt, path::Path};

pub const MAX_ARCHIVE_BYTES: u64 = 136 * 1024 * 1024;

pub struct ThemeArchive<'a> {
    package: Package,
    directories: BTreeSet<String>,
    prefix: Option<String>,
    ambiguous: bool,
    commit: Option<String>,
    cancelled: &'a dyn Fn() -> bool,
}

fn invalid() -> ActionError {
    ActionError::invalid_input("Expected one theme with plain local paths in the archive.")
}

impl ThemeArchive<'_> {
    /// Accept one leading Git archive comment, with no other extended metadata.
    pub fn git_commit(&mut self, revision: &str) -> Result<(), ActionError> {
        if self.prefix.is_some() || self.commit.is_some() || !super::super::hex(revision, 40) {
            return Err(invalid());
        }
        self.commit = Some(revision.to_owned());
        Ok(())
    }

    fn resolve_root(&mut self, path: &str, directory: bool) -> Result<(), ActionError> {
        let Some(prefix) = self.prefix.as_deref().filter(|_| self.ambiguous) else {
            return Ok(());
        };
        if let Some(child) = path.strip_prefix(prefix) {
            if directory || child.contains('/') {
                self.ambiguous = false;
                return Ok(());
            }
            if child == "theme.json" || package::notice(child) {
                return Ok(());
            }
        }
        self.directories.insert(prefix.trim_end_matches('/').to_owned());
        let pending = std::mem::take(&mut self.package);
        for (name, bytes) in pending.files.into_iter().chain(pending.notices) {
            self.package
                .add(&format!("{prefix}{name}"), bytes.len() as u64, &mut bytes.as_slice())?;
        }
        self.prefix = Some(String::new());
        self.ambiguous = false;
        Ok(())
    }

    /// Check a directory or consume exactly one regular file's declared bytes.
    pub fn entry(&mut self, name: &str, directory: bool, size: u64, reader: &mut dyn Read) -> Result<(), ActionError> {
        if (self.cancelled)() {
            return Err(ActionError::conflict("Cancelled before installing the theme."));
        }
        let path = if directory {
            name.strip_suffix('/').unwrap_or(name)
        } else {
            name
        };
        if self.prefix.is_none() {
            if directory {
                if path != "."
                    && (validate_filename(path).is_err() || path.contains(':') || path.contains(char::is_control))
                {
                    return Err(invalid());
                }
                self.ambiguous = package::directory(path);
                self.prefix = Some(format!("{path}/"));
                return Ok(());
            }
            self.prefix = Some(String::new());
        }
        self.resolve_root(path, directory)?;
        let path = path
            .strip_prefix(self.prefix.as_deref().unwrap_or_default())
            .ok_or_else(invalid)?;
        if directory {
            if !package::directory(path) || !self.directories.insert(path.into()) {
                return Err(invalid());
            }
            Ok(())
        } else {
            self.package.add(path, size, reader)
        }
    }
}

pub(super) fn read_archive(path: &Path, expected: Option<&str>) -> Result<(Vec<u8>, String), ActionError> {
    let invalid =
        || ActionError::invalid_input("Choose a regular tar or tar.gz file of at most 136 MiB without links.");
    crowbar_fs::refuse_symlink_ancestors(path).map_err(|_| invalid())?;
    let parent = path.parent().ok_or_else(invalid)?;
    let name = path.file_name().ok_or_else(invalid)?;
    let (mut file, meta) = crowbar_fs::open_regular_beneath_nofollow(parent, Path::new(name), Some(MAX_ARCHIVE_BYTES))
        .map_err(|_| invalid())?;
    if meta.nlink() != 1 || meta.mode() & 0o7111 != 0 {
        return Err(invalid());
    }
    let mut bytes = vec![0; meta.len() as usize];
    file.read_exact(&mut bytes).map_err(|_| invalid())?;
    if !matches!(file.read(&mut [0]), Ok(0)) {
        return Err(invalid());
    }
    let digest = format!("{:x}", Sha256::digest(&bytes));
    super::verify_digest(expected, &digest)?;
    Ok((bytes, digest))
}

pub(super) fn unpack(
    bytes: &[u8],
    remote: Option<&super::Remote>,
    port: Option<&dyn ThemePackagesPort>,
    cancelled: &dyn Fn() -> bool,
) -> Result<Package, ActionError> {
    let mut archive = ThemeArchive {
        package: Package::default(),
        directories: BTreeSet::new(),
        prefix: None,
        ambiguous: false,
        commit: None,
        cancelled,
    };
    let port = port
        .ok_or_else(|| ActionError::unavailable("Choose a theme folder or use crowbar theme install for archives."))?;
    port.read_archive(bytes, &mut archive)?;
    if let Some(pin) = remote {
        let name = pin.repository.rsplit('/').next().ok_or_else(invalid)?;
        let expected = format!("{name}-{}/", pin.revision);
        if !archive
            .prefix
            .as_deref()
            .is_some_and(|root| root.eq_ignore_ascii_case(&expected))
            || archive.commit.as_ref().is_some_and(|id| id != &pin.revision)
        {
            return Err(ActionError::conflict(
                "The archive does not match the pinned repository revision.",
            ));
        }
    }
    Ok(archive.package)
}
