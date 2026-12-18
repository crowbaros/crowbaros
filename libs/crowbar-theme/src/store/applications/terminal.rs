// SPDX-License-Identifier: MIT

use super::{AppSupport, FileStatus, MAX_JSON_BYTES, create, read, stage};
use crate::store::{SavedAppearance, ThemeStore, revisions::files};
use crate::{ActiveTheme, generators::render_ghostty, render_foot_ini};
use std::{
    io,
    path::{Path, PathBuf},
};

pub(super) struct Terminal<'a> {
    store: &'a ThemeStore,
    palette: PathBuf,
    receipt: PathBuf,
    render: fn(&ActiveTheme) -> String,
    entry: Option<(PathBuf, String)>,
}

impl<'a> Terminal<'a> {
    pub(super) fn foot(store: &'a ThemeStore) -> Self {
        let dir = store.xdg_config_dir().join("foot");
        let palette = dir.join("theme.ini");
        let include = format!("include={}", palette.display());
        Self {
            store,
            palette,
            receipt: store.appearance_directory().join("foot.sha256"),
            render: render_foot_ini,
            entry: Some((dir.join("foot.ini"), include)),
        }
    }

    pub(super) fn ghostty(store: &'a ThemeStore) -> Self {
        Self {
            store,
            palette: store.config_dir().join("ghostty.conf"),
            receipt: store.appearance_directory().join("ghostty.sha256"),
            render: render_ghostty,
            entry: None,
        }
    }

    fn integration(&self) -> AppSupport {
        if let Some((path, include)) = &self.entry {
            return match read(path) {
                Ok(None) => AppSupport::NewWindow,
                Ok(Some(bytes))
                    if String::from_utf8_lossy(&bytes)
                        .lines()
                        .any(|line| line.trim() == include) =>
                {
                    AppSupport::NewWindow
                }
                _ => AppSupport::PersonalConfig,
            };
        }
        let dir = self.store.xdg_config_dir().join("ghostty");
        let mut status = AppSupport::NotConfigured;
        for name in ["config", "config.ghostty"] {
            match read(&dir.join(name)) {
                Ok(None) => continue,
                Ok(Some(bytes))
                    if String::from_utf8_lossy(&bytes).lines().any(|line| {
                        let Some((key, value)) = line.split_once('=') else {
                            return false;
                        };
                        let path = value.trim().trim_matches('"');
                        key.trim() == "config-file"
                            && (path == "../crowbaros/ghostty.conf" || Path::new(path) == self.palette)
                    }) =>
                {
                    return AppSupport::Reload;
                }
                _ => status = AppSupport::PersonalConfig,
            }
        }
        status
    }

    fn managed(&self, saved: &SavedAppearance, bytes: &[u8]) -> io::Result<bool> {
        if let Some(record) = files::read(&self.receipt, 129)? {
            let digest = files::digest(bytes);
            return Ok(record
                .split(|&byte| byte == b'\n')
                .any(|line| line == digest.as_bytes()));
        }
        Ok(
            (self.entry.is_none() && bytes == render_ghostty(&ActiveTheme::fallback()).as_bytes())
                || (saved.revision() != 0
                    && (bytes == (self.render)(&saved.active_without_path()).as_bytes()
                        || (saved.revision() > 1 && bytes == (self.render)(&saved.previous_desktop()).as_bytes()))),
        )
    }

    fn inspect(&self, saved: &SavedAppearance) -> io::Result<(AppSupport, Option<Vec<u8>>)> {
        let support = self.integration();
        if support == AppSupport::PersonalConfig {
            return Ok((support, None));
        }
        let previous = files::read(&self.palette, MAX_JSON_BYTES)?;
        if let Some(bytes) = &previous
            && !self.managed(saved, bytes)?
        {
            return Ok((AppSupport::PersonalConfig, None));
        }
        Ok((support, previous))
    }

    pub(super) fn support(&self, saved: &SavedAppearance) -> AppSupport {
        self.inspect(saved)
            .map_or(AppSupport::Unavailable, |(support, _)| support)
    }

    pub(super) fn project(&self, saved: &SavedAppearance, active: &ActiveTheme) -> io::Result<FileStatus> {
        let (support, previous) = self.inspect(saved)?;
        if support == AppSupport::PersonalConfig {
            return Ok(FileStatus::Personal);
        }
        let text = (self.render)(active);
        let bytes = text.as_bytes();
        let digest = files::digest(bytes);
        let mut written = false;
        if previous.as_deref() != Some(bytes) {
            let mode = previous
                .as_ref()
                .map(|_| self.palette.symlink_metadata().map(|meta| meta.permissions()))
                .transpose()?;
            let file = stage(&self.palette, bytes, mode)?;
            if let Some(existing) = &previous {
                let pending = format!("{}\n{digest}", files::digest(existing));
                files::replace(&self.receipt, pending.as_bytes())?;
                if self.palette.symlink_metadata()?.permissions() != file.as_file().metadata()?.permissions()
                    || files::read(&self.palette, MAX_JSON_BYTES)?.as_ref() != Some(existing)
                    || self.integration() != support
                {
                    return Ok(FileStatus::Personal);
                }
                file.persist(&self.palette)?;
            } else {
                files::replace(&self.receipt, digest.as_bytes())?;
                if self.integration() != support {
                    return Ok(FileStatus::Personal);
                }
                file.persist_noclobber(&self.palette)?;
            }
            crowbar_fs::sync_parent_dir(&self.palette)?;
            written = true;
        }
        if files::read(&self.receipt, 129)?.as_deref() != Some(digest.as_bytes()) {
            files::replace(&self.receipt, digest.as_bytes())?;
        }
        if let Some((path, include)) = &self.entry
            && read(path).map_err(io::Error::other)?.is_none()
        {
            let inherited = if Path::new("/etc/xdg/foot/foot.ini").is_file() {
                "include=/etc/xdg/foot/foot.ini\n"
            } else {
                ""
            };
            create(path, format!("{inherited}{include}\n").as_bytes())?;
            written = true;
        }
        Ok(if support == AppSupport::NotConfigured {
            FileStatus::NotConfigured
        } else if written {
            FileStatus::Written
        } else {
            FileStatus::Unchanged
        })
    }
}
