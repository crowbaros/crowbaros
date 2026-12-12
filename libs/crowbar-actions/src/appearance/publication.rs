// SPDX-License-Identifier: MIT

use super::{AppearancePaths, AppearancePreferences};
use crate::ActionError;
use crowbar_theme::ActiveTheme;
use rustix::fs::{CWD, RenameFlags, renameat_with};
use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

struct Staged {
    target: PathBuf,
    temp: PathBuf,
    replacing: bool,
    keep_backup: bool,
}

impl Staged {
    fn new(dir: &Path, target: PathBuf, bytes: &[u8]) -> io::Result<Self> {
        let replacing = match fs::symlink_metadata(&target) {
            Ok(meta) if meta.is_file() => true,
            Ok(_) => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "Expected a regular appearance file.",
                ));
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => false,
            Err(e) => return Err(e),
        };
        let (temp, mut file) = crowbar_fs::create_private_temp(dir, "appearance", 0o600)?;
        let staged = Self {
            target,
            temp,
            replacing,
            keep_backup: false,
        };
        file.write_all(bytes)?;
        file.sync_all()?;
        Ok(staged)
    }

    fn json(dir: &Path, target: PathBuf, value: &impl serde::Serialize) -> io::Result<Self> {
        let mut bytes = serde_json::to_vec_pretty(value)?;
        bytes.push(b'\n');
        Self::new(dir, target, &bytes)
    }

    fn install(mut self, next: impl FnOnce() -> io::Result<()>) -> io::Result<()> {
        let flags = if self.replacing {
            RenameFlags::EXCHANGE
        } else {
            RenameFlags::NOREPLACE
        };
        renameat_with(CWD, &self.temp, CWD, &self.target, flags)?;
        if let Err(error) = next() {
            let restore = if self.replacing {
                fs::rename(&self.temp, &self.target)
            } else {
                fs::remove_file(&self.target)
            };
            if let Err(restore) = restore {
                self.keep_backup = self.replacing;
                return Err(io::Error::other(format!(
                    "{error}. Could not restore the previous selection: {restore}"
                )));
            }
            return Err(error);
        }
        Ok(())
    }
}

impl Drop for Staged {
    fn drop(&mut self) {
        if !self.keep_backup {
            let _ = fs::remove_file(&self.temp);
        }
    }
}

#[test]
fn a_failed_restore_keeps_the_last_good_copy() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("appearance.json");
    fs::write(&target, b"saved").unwrap();
    let backup = {
        let staged = Staged::new(dir.path(), target.clone(), b"new").unwrap();
        let backup = staged.temp.clone();
        let failure = staged.install(|| {
            fs::remove_file(&target)?;
            fs::create_dir(&target)?;
            Err(io::Error::other("publication failed"))
        });
        assert!(failure.unwrap_err().to_string().contains("restore"));
        backup
    };
    assert_eq!(fs::read(backup).unwrap(), b"saved");
}

pub(super) fn publish(
    paths: &AppearancePaths,
    saved: &AppearancePreferences,
    active: &ActiveTheme,
    pixels: Option<&[u8]>,
) -> Result<(), ActionError> {
    let dir = paths.config_dir();
    let picture = paths.custom_wallpaper_path();
    let install = || -> io::Result<()> {
        let prefs = Staged::json(dir, paths.appearance_path(), saved)?;
        let theme = Staged::json(dir, paths.theme_store().current_theme_path(), active)?;
        let staged = pixels
            .map(|bytes| Staged::new(dir, picture.clone(), bytes))
            .transpose()?;
        prefs.install(|| {
            theme.install(|| match staged {
                Some(image) => image.install(|| Ok(())),
                None => match fs::remove_file(&picture) {
                    Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
                    result => result,
                },
            })
        })
    };
    install().map_err(|e| ActionError::io(format!("Could not apply the theme: {e}")))?;
    crowbar_fs::sync_parent_dir(&picture)
        .map_err(|e| ActionError::io(format!("Theme applied, but saving the folder to disk failed: {e}")))
}
