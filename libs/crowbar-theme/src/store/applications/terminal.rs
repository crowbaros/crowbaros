// SPDX-License-Identifier: MIT

use super::{AppSupport, FileStatus, MAX_JSON_BYTES, create, read, stage};
use crate::store::{SavedAppearance, ThemeStore, revisions::files};
use crate::{ActiveTheme, generators::render_ghostty, render_foot_ini, typography::TextSize};
use std::{
    fmt::Write as _,
    io,
    path::{Path, PathBuf},
};

const GHOSTTY_CONFIGS: [&str; 2] = ["config", "config.ghostty"];
const GHOSTTY_FONT_SIZE: &str = "font-size";
/// Ghostty's own font size, in points, where the person's configuration names none.
const GHOSTTY_POINTS: f32 = 12.;

/// The last font size a Ghostty configuration sets, in points.
fn ghostty_points(config: &str) -> Option<f32> {
    config
        .lines()
        .filter_map(|line| line.split_once('='))
        .filter(|(key, _)| key.trim() == GHOSTTY_FONT_SIZE)
        .filter_map(|(_, value)| value.trim().trim_matches('"').parse::<f32>().ok())
        .rfind(|points| points.is_finite() && (1. ..=255.).contains(points))
}

/// A receipt of the person's wish instead of a digest. Deleting it lets the palette follow again.
const LEFT_ALONE: &[u8] = b"left alone";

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

    /// The person's own Ghostty font size scaled to a text size, to the half point.
    /// None at the default text size, where their own setting applies.
    fn ghostty_font(&self, size: TextSize) -> Option<String> {
        if self.entry.is_some() || size.is_default() {
            return None;
        }
        let dir = self.store.xdg_config_dir().join("ghostty");
        let own = GHOSTTY_CONFIGS
            .iter()
            .filter_map(|name| read(&dir.join(name)).ok().flatten())
            .filter_map(|bytes| ghostty_points(&String::from_utf8_lossy(&bytes)))
            .next_back()
            .unwrap_or(GHOSTTY_POINTS);
        let scale = f32::from(size.px()) / f32::from(TextSize::DEFAULT.px());
        let points = (own * scale * 2.).round() / 2.;
        Some(format!("{GHOSTTY_FONT_SIZE} = {points}"))
    }

    fn text(&self, active: &ActiveTheme) -> String {
        let mut text = (self.render)(active);
        if let Some(font) = self.ghostty_font(active.text_size) {
            let _ = writeln!(text, "{font}");
        }
        text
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
        for name in GHOSTTY_CONFIGS {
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

    pub(super) fn leave_alone(&self) -> io::Result<()> {
        if files::read(&self.receipt, 129)?.as_deref() == Some(LEFT_ALONE) {
            return Ok(());
        }
        files::replace(&self.receipt, LEFT_ALONE)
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
                    && (bytes == self.text(&saved.active_without_path()).as_bytes()
                        || saved
                            .previous_active()
                            .is_some_and(|previous| bytes == self.text(&previous).as_bytes()))),
        )
    }

    fn inspect(&self, saved: &SavedAppearance) -> io::Result<(AppSupport, Option<Vec<u8>>)> {
        let support = self.integration();
        if support == AppSupport::PersonalConfig || files::read(&self.receipt, 129)?.as_deref() == Some(LEFT_ALONE) {
            return Ok((AppSupport::PersonalConfig, None));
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
        let text = self.text(active);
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
