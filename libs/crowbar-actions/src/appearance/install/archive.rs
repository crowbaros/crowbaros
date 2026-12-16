// SPDX-License-Identifier: MIT

use super::package::{self, Package};
use crate::ActionError;
use crowbar_theme::validate_filename;
use sha2::{Digest, Sha256};
use std::{collections::BTreeSet, io::Read, os::unix::fs::MetadataExt, path::Path};

pub const MAX_ARCHIVE_BYTES: u64 = 136 * 1024 * 1024;

/// Only installers link the archive reader. No entry is extracted to a filesystem path.
pub trait ThemePackagesPort {
    fn fetch(&self, origin: &super::ThemeDownloadArgs) -> Result<Box<dyn Read>, ActionError>;
    fn read_archive(&self, bytes: &[u8], into: &mut ThemeArchive<'_>) -> Result<(), ActionError>;
}

pub struct ThemeArchive<'a> {
    package: Package,
    directories: BTreeSet<String>,
    prefix: Option<String>,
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
            let wrapper = directory && !package::directory(path);
            if wrapper
                && path != "."
                && (validate_filename(path).is_err() || path.contains(':') || path.contains(char::is_control))
            {
                return Err(invalid());
            }
            self.prefix = Some(if wrapper { format!("{path}/") } else { String::new() });
            if wrapper {
                return Ok(());
            }
        }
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

pub(super) fn read_archive(path: &Path) -> Result<Vec<u8>, ActionError> {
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
    Ok(bytes)
}

pub(super) fn unpack(
    bytes: &[u8],
    expected: Option<&str>,
    remote: Option<&super::ThemeDownloadArgs>,
    port: Option<&dyn ThemePackagesPort>,
    cancelled: &dyn Fn() -> bool,
) -> Result<(Package, String), ActionError> {
    let digest = format!("{:x}", Sha256::digest(bytes));
    super::verify_digest(expected, &digest)?;
    let mut archive = ThemeArchive {
        package: Package::default(),
        directories: BTreeSet::new(),
        prefix: None,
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
    Ok((archive.package, digest))
}
