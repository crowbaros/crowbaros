// SPDX-License-Identifier: MIT

use super::{AppSupport, Application, FileStatus, MAX_JSON_BYTES, create, personal, read, stage};
use crate::store::{
    SavedAppearance, ThemeStore,
    revisions::{Receipt, files},
};
use crate::{
    ActiveTheme,
    generators::{render_foot_colors, render_ghostty},
    render_foot_ini,
    typography::TextSize,
};
use std::{
    fmt::Write as _,
    io,
    path::{Path, PathBuf},
};

const GHOSTTY_CONFIGS: [&str; 2] = ["config", "config.ghostty"];
const GHOSTTY_INCLUDE: &str = "config-file";
const FOOT_INCLUDE: &str = "include";
const FOOT_DEFAULTS: &str = "/etc/xdg/foot/foot.ini";
const GHOSTTY_FONT_SIZE: &str = "font-size";
const GHOSTTY_FONT_FAMILY: &str = "font-family";
const GHOSTTY_SHIPPED_FAMILIES: [&str; 2] = ["JetBrainsMono Nerd Font", "IBM Plex Mono"];
/// Ghostty's own font size, in points, where the person's configuration names none.
const GHOSTTY_POINTS: f32 = 12.;

fn settings<'a>(config: &'a str, key: &'a str) -> impl DoubleEndedIterator<Item = &'a str> {
    config
        .lines()
        .filter_map(|line| line.split_once('='))
        .filter(move |(name, _)| name.trim() == key)
        .map(|(_, value)| value.trim().trim_matches('"'))
}

/// The last font size a Ghostty configuration sets, in points.
fn ghostty_points(config: &str) -> Option<f32> {
    settings(config, GHOSTTY_FONT_SIZE)
        .filter_map(|value| value.parse::<f32>().ok())
        .rfind(|points| points.is_finite() && (1. ..=255.).contains(points))
}

pub(super) struct Terminal<'a> {
    store: &'a ThemeStore,
    palette: PathBuf,
    app: Application,
    entry: Option<(PathBuf, String)>,
}

impl<'a> Terminal<'a> {
    pub(super) fn foot(store: &'a ThemeStore) -> Self {
        let dir = store.xdg_config_dir().join("foot");
        let palette = dir.join("theme.ini");
        let include = format!("{FOOT_INCLUDE}={}", palette.display());
        Self {
            store,
            palette,
            app: Application::Foot,
            entry: Some((dir.join("foot.ini"), include)),
        }
    }

    pub(super) fn ghostty(store: &'a ThemeStore) -> Self {
        Self {
            store,
            palette: store.config_dir().join("ghostty.conf"),
            app: Application::Ghostty,
            entry: None,
        }
    }

    /// The person's own configuration and every file it includes, in the order the program applies
    /// them. `None` when one cannot be read, so nobody can say what it holds.
    fn personal_texts(&self) -> Option<Vec<String>> {
        let xdg = self.store.xdg_config_dir();
        let (files, key) = match &self.entry {
            Some((own, _)) => (vec![own.clone()], FOOT_INCLUDE),
            None => (
                GHOSTTY_CONFIGS.map(|name| xdg.join("ghostty").join(name)).into(),
                GHOSTTY_INCLUDE,
            ),
        };
        personal::texts(files, &[&self.palette, Path::new(FOOT_DEFAULTS)], |file, text| {
            settings(text, key)
                .map(|value| value.strip_prefix('?').unwrap_or(value).trim_matches('"'))
                .filter(|value| !value.is_empty())
                .map(|value| personal::resolve(value, file, xdg))
                .collect()
        })
    }

    /// The chosen font for Ghostty, unless the person's own configuration names one, and their own
    /// font size scaled to a text size, to the half point. At the default size theirs applies, and
    /// so does all of it while a file of theirs cannot be read.
    fn ghostty_font(&self, active: &ActiveTheme) -> String {
        let Some(own) = self.personal_texts() else {
            return String::new();
        };
        let mut text = String::new();
        let families: Vec<_> = own
            .iter()
            .flat_map(|config| settings(config, GHOSTTY_FONT_FAMILY))
            .collect();
        if families.is_empty() || families == GHOSTTY_SHIPPED_FAMILIES {
            let font = active.typography.monospace;
            let _ = writeln!(text, "{GHOSTTY_FONT_FAMILY} = \"\"\n{GHOSTTY_FONT_FAMILY} = \"{font}\"");
        }
        let size = active.text_size;
        if !size.is_default() {
            let own = own
                .iter()
                .filter_map(|config| ghostty_points(config))
                .next_back()
                .unwrap_or(GHOSTTY_POINTS);
            let scale = f32::from(size.px()) / f32::from(TextSize::DEFAULT.px());
            let points = (own * scale * 2.).round() / 2.;
            let _ = writeln!(text, "{GHOSTTY_FONT_SIZE} = {points}");
        }
        text
    }

    fn text(&self, active: &ActiveTheme) -> String {
        if self.entry.is_none() {
            return render_ghostty(active) + &self.ghostty_font(active);
        }
        let names_a_font = |text: &String| settings(text, "font").next().is_some();
        match self.personal_texts() {
            Some(own) if !own.iter().any(names_a_font) => render_foot_ini(active),
            _ => render_foot_colors(active),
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
        for name in GHOSTTY_CONFIGS {
            match read(&dir.join(name)) {
                Ok(None) => continue,
                Ok(Some(bytes))
                    if String::from_utf8_lossy(&bytes).lines().any(|line| {
                        let Some((key, value)) = line.split_once('=') else {
                            return false;
                        };
                        let path = value.trim().trim_matches('"');
                        key.trim() == GHOSTTY_INCLUDE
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

    fn receipt(&self, palette: Option<&[u8]>) -> io::Result<Receipt> {
        Receipt::read(&self.store.appearance_directory(), self.app.receipt(), palette)
    }

    fn write_receipt(&self, palettes: &[&[u8]]) -> io::Result<()> {
        Receipt::write(&self.store.appearance_directory(), self.app.receipt(), palettes)
    }

    fn recognized(&self, saved: &SavedAppearance, bytes: &[u8]) -> bool {
        let wrote = |active: &ActiveTheme| bytes == self.text(active).as_bytes();
        (self.entry.is_none() && bytes == render_ghostty(&ActiveTheme::fallback()).as_bytes())
            || (saved.revision() != 0
                && (wrote(&saved.active_without_path())
                    || saved.previous_active().is_some_and(|active| wrote(&active))))
    }

    fn inspect(&self, saved: &SavedAppearance) -> io::Result<(AppSupport, Option<Vec<u8>>)> {
        let personal = Ok((AppSupport::PersonalConfig, None));
        let support = self.integration();
        if support == AppSupport::PersonalConfig {
            return personal;
        }
        let previous = files::read(&self.palette, MAX_JSON_BYTES)?;
        match (self.receipt(previous.as_deref())?, &previous) {
            (Receipt::Written { these: false }, Some(_)) => personal,
            (Receipt::Missing, Some(bytes)) if !self.recognized(saved, bytes) => personal,
            _ => Ok((support, previous)),
        }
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
        let mut written = false;
        if previous.as_deref() != Some(bytes) {
            let mode = previous
                .as_ref()
                .map(|_| self.palette.symlink_metadata().map(|meta| meta.permissions()))
                .transpose()?;
            let file = stage(&self.palette, bytes, mode)?;
            if let Some(existing) = &previous {
                self.write_receipt(&[existing, bytes])?;
                if self.palette.symlink_metadata()?.permissions() != file.as_file().metadata()?.permissions()
                    || files::read(&self.palette, MAX_JSON_BYTES)?.as_ref() != Some(existing)
                    || self.integration() != support
                {
                    return Ok(FileStatus::Personal);
                }
                file.persist(&self.palette)?;
            } else {
                self.write_receipt(&[bytes])?;
                if self.integration() != support {
                    return Ok(FileStatus::Personal);
                }
                file.persist_noclobber(&self.palette)?;
            }
            crowbar_fs::sync_parent_dir(&self.palette)?;
            written = true;
        }
        self.write_receipt(&[bytes])?;
        if let Some((path, include)) = &self.entry
            && read(path).map_err(io::Error::other)?.is_none()
        {
            let inherited = if Path::new(FOOT_DEFAULTS).is_file() {
                format!("{FOOT_INCLUDE}={FOOT_DEFAULTS}\n")
            } else {
                String::new()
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
