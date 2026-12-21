// SPDX-License-Identifier: MIT

use crate::ActionError;
use crowbar_theme::{artwork, images, validate_filename};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    io::{ErrorKind, Read},
    os::unix::fs::MetadataExt,
    path::Path,
};

const MAX_FILES: usize = 64;
const MAX_BYTES: u64 = 134 * 1024 * 1024;
const JSON_LIMIT: u64 = 256 * 1024;
const NOTICE_LIMIT: u64 = 64 * 1024;
const ART_LIMIT: u64 = 128 * 1024 * 1024;

#[derive(Default)]
pub(super) struct Package {
    pub(super) files: BTreeMap<String, Vec<u8>>,
    pub(super) notices: BTreeMap<String, Vec<u8>>,
    bytes: u64,
    pub(super) artwork: u64,
}

fn invalid() -> ActionError {
    ActionError::invalid_input("Use only theme data and plain license notices, without links or executable files.")
}

fn omarchy(root: &Path) -> bool {
    root.join("colors.toml").symlink_metadata().is_ok_and(|m| m.is_file())
        && matches!(root.join("theme.json").symlink_metadata(), Err(e) if e.kind() == ErrorKind::NotFound)
}

pub(super) fn notice(name: &str) -> bool {
    matches!(
        name,
        "LICENSE" | "NOTICES" | "MIT.txt" | "LICENSES.txt" | "NOTICES.txt" | "LICENSE.txt" | "README.md"
    ) || (name.starts_with("LICENSE-") || name.starts_with("notices/")) && name.ends_with(".txt")
}

pub(super) fn directory(name: &str) -> bool {
    matches!(name, "variants" | "backgrounds" | "wallpapers" | "previews" | "notices")
}

fn limits(path: &str) -> Result<(u64, bool), ActionError> {
    let (dir, name) = path.split_once('/').unwrap_or(("", path));
    if validate_filename(name).is_err()
        || name.contains(':')
        || name.contains(char::is_control)
        || dir.is_empty() && path != name
    {
        return Err(invalid());
    }
    match dir {
        "" if name == "theme.json" => Ok((JSON_LIMIT, false)),
        "variants" if name.ends_with(".json") => Ok((JSON_LIMIT, false)),
        "wallpapers" | "backgrounds" if artwork::is_recipe(Path::new(name)) => Ok((artwork::MAX_RECIPE_BYTES, true)),
        "previews" | "wallpapers" | "backgrounds" => Ok((images::MAX_FILE, true)),
        "" | "notices" if notice(path) => Ok((NOTICE_LIMIT, false)),
        _ => Err(invalid()),
    }
}

impl Package {
    pub(super) fn folder(path: &Path) -> Result<Self, ActionError> {
        Self::with_artwork(path, 0)
    }

    pub(super) fn with_artwork(path: &Path, prior: u64) -> Result<Self, ActionError> {
        if !path.is_absolute()
            || path.as_os_str().as_encoded_bytes().contains(&0)
            || crowbar_fs::refuse_symlink_ancestors(path.components().as_path()).is_err()
        {
            return Err(ActionError::invalid_input(
                "Choose an absolute local path without symbolic links.",
            ));
        }
        let root = if path.ends_with("theme.json") && path.is_file() {
            path.parent().ok_or_else(invalid)?
        } else {
            path
        };
        let mut package = Self {
            artwork: prior,
            ..Self::default()
        };
        package.collect(root, "").map_err(|error| {
            if omarchy(root) {
                ActionError::invalid_input(
                    "This looks like an Omarchy theme. Use crowbar theme create NAME --import omarchy PATH, or theme_create with import.format set to omarchy and the folder in import.path.",
                )
            } else {
                error
            }
        })?;
        Ok(package)
    }

    fn collect(&mut self, root: &Path, dir: &str) -> Result<(), ActionError> {
        let path = root.join(dir);
        crowbar_fs::refuse_symlink_ancestors(&path).map_err(|_| invalid())?;
        for entry in fs::read_dir(path).map_err(|_| ActionError::invalid_input("Choose a readable theme folder."))? {
            let entry = entry.map_err(|_| invalid())?;
            let name = entry.file_name().into_string().map_err(|_| invalid())?;
            if entry.file_type().map_err(|_| invalid())?.is_dir() {
                if !dir.is_empty() || !directory(&name) {
                    return Err(invalid());
                }
                self.collect(root, &name)?;
                continue;
            }
            let path = if dir.is_empty() { name } else { format!("{dir}/{name}") };
            let (limit, _) = limits(&path)?;
            let (mut file, meta) = crowbar_fs::open_regular_beneath_nofollow(root, Path::new(&path), Some(limit))
                .map_err(|_| invalid())?;
            if meta.nlink() != 1 || meta.mode() & 0o7111 != 0 {
                return Err(invalid());
            }
            self.add(&path, meta.len(), &mut file)?;
            if !matches!(file.read(&mut [0]), Ok(0)) {
                return Err(invalid());
            }
        }
        Ok(())
    }

    pub(super) fn add(&mut self, path: &str, size: u64, reader: &mut dyn Read) -> Result<(), ActionError> {
        let (limit, art) = limits(path)?;
        if self.files.len() + self.notices.len() >= MAX_FILES
            || size > limit
            || size > MAX_BYTES - self.bytes
            || art && size > ART_LIMIT - self.artwork
        {
            return Err(ActionError::invalid_input(
                "The theme exceeds the file count or size limits.",
            ));
        }
        let text = notice(path);
        let target = if text { &mut self.notices } else { &mut self.files };
        if target.contains_key(path) {
            return Err(ActionError::invalid_input("Duplicate file in the theme."));
        }
        let mut data = vec![0; size as usize];
        reader
            .read_exact(&mut data)
            .map_err(|_| ActionError::invalid_input("Incomplete theme file."))?;
        if text
            && !std::str::from_utf8(&data).is_ok_and(|s| {
                !s.trim_start().starts_with("#!")
                    && s.chars().all(|c| !c.is_control() || matches!(c, '\r' | '\n' | '\t'))
            })
        {
            return Err(invalid());
        }
        self.bytes += size;
        if art {
            self.artwork += size;
        }
        target.insert(path.to_owned(), data);
        Ok(())
    }

    pub(super) fn digest(&self) -> String {
        let mut digest = Sha256::new();
        let sorted: BTreeMap<_, _> = self.files.iter().chain(&self.notices).collect();
        for (name, bytes) in sorted {
            digest.update((name.len() as u64).to_be_bytes());
            digest.update(name.as_bytes());
            digest.update((bytes.len() as u64).to_be_bytes());
            digest.update(bytes);
        }
        format!("{:x}", digest.finalize())
    }
}
