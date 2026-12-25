// SPDX-License-Identifier: MIT

use crate::{
    ActiveTheme, Appearance, Theme, ThemeColors, ThemeStore,
    store::{AppFiles, AppearanceLock, DesktopChange, FileStatus, StagedTheme, WallpaperEdit},
    wallpaper::Origin,
};
use std::{fs, path::PathBuf};

impl AppFiles {
    pub fn check_writes(self) -> Result<(), String> {
        let failed = [
            ("Foot", self.foot),
            ("Ghostty", self.ghostty),
            ("GTK 3", self.gtk3),
            ("GTK 4", self.gtk4),
            ("Fontconfig", self.fontconfig),
        ]
        .into_iter()
        .filter_map(|(name, status)| (status == FileStatus::Failed).then_some(name))
        .collect::<Vec<_>>();
        if failed.is_empty() {
            Ok(())
        } else {
            Err(format!(
                "Appearance saved. Could not update {}. Run crowbar appearance sync to retry.",
                failed.join(", ")
            ))
        }
    }
}

impl ThemeStore {
    /// Apply a theme as a person would, with a picture of one pixel for a named background.
    pub fn apply_theme(&self, id: &str, background: Option<&str>) -> Result<ActiveTheme, String> {
        let theme = self.get_theme(id).ok_or_else(|| format!("Theme '{id}' not found."))?;
        let mut lock = self.lock_appearance().map_err(|error| error.to_string())?;
        let pixels = Origin::Bundled.encode(1, 1, [0xab; 16], &[0, 0, 0, 255])?;
        let wallpaper = match background {
            Some(name) => WallpaperEdit::Background { name, pixels: &pixels },
            None if lock.current().wallpaper_pinned() => WallpaperEdit::Keep,
            None => WallpaperEdit::Builtin,
        };
        lock.publish(DesktopChange {
            theme: Some(&theme),
            wallpaper,
            ..DesktopChange::default()
        })
        .map_err(|error| error.to_string())?;
        lock.project_app_files().check_writes()?;
        Ok(lock.current().active(self))
    }

    /// Add a new personal theme from local pictures.
    pub fn save_custom_theme(
        &self,
        name: &str,
        colors: ThemeColors,
        appearance: Appearance,
        pictures: &[PathBuf],
    ) -> Result<Theme, String> {
        let mut theme = Theme::named(name, appearance, colors)?;
        for source in pictures {
            let next = self.background_name(source, Some(&theme.id), &theme.backgrounds)?;
            theme.backgrounds.push(next);
        }
        let files = theme.backgrounds.clone().into_iter().zip(pictures);
        StagedTheme::write(self, &theme, files.map(|(name, path)| Ok((name, fs::read(path)?))))
            .and_then(|staged| self.lock_appearance()?.save_theme(staged, None))
            .map(|entry| entry.theme)
            .map_err(|error| error.to_string())
    }
}

impl AppearanceLock {
    /// Change the desktop-wide preferences as one save.
    pub fn save_preferences(
        &mut self,
        edit: impl FnOnce(&mut crate::preferences::AppearancePreferences),
    ) -> std::io::Result<bool> {
        let mut preferences = *self.current().preferences();
        edit(&mut preferences);
        self.publish(DesktopChange {
            preferences: Some(preferences),
            ..DesktopChange::default()
        })
    }
}
