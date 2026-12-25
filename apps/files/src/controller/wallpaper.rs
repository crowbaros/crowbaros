// SPDX-License-Identifier: MIT

use super::FilesController;
use crate::fs_model::{ImageFingerprint, image_fingerprint};
use crowbar_actions::appearance::{self, AppearancePaths};
use crowbar_theme::{images, wallpaper::Status};
use std::{fs, path::PathBuf};

#[derive(PartialEq, Eq)]
pub(crate) struct WallpaperJob {
    shown: Status,
    picture: Option<(PathBuf, ImageFingerprint)>,
}

impl FilesController {
    pub(crate) fn wallpaper_job(&self, shown: Option<Status>, follow: bool, picking: bool) -> Option<WallpaperJob> {
        let shown = shown?;
        let pane = self.pane();
        if picking
            || self.quit_requested
            || self.active_operation.is_some()
            || self.overlay.is_some()
            || self.prompt.is_some()
            || pane.location.is_trash()
            || pane.loading
        {
            return None;
        }
        if follow {
            return shown.pinned().then_some(WallpaperJob { shown, picture: None });
        }
        let entry = pane.single_selection()?;
        if entry.is_symlink || entry.is_special || !self.can_preview_image(entry) {
            return None;
        }
        let fingerprint = self.image_probe.verified_fingerprint(&entry.path)?;
        if entry.identity != Some((fingerprint.0, fingerprint.1)) {
            return None;
        }
        Some(WallpaperJob {
            shown,
            picture: Some((entry.path.clone(), fingerprint)),
        })
    }
}

impl WallpaperJob {
    pub(crate) fn run(self) -> Result<&'static str, String> {
        self.run_in(&AppearancePaths::for_user().map_err(|e| e.message)?)
    }

    pub(super) fn run_in(self, paths: &AppearancePaths) -> Result<&'static str, String> {
        let expected = appearance::load_wallpaper_for_edit(paths, self.shown).map_err(|e| e.message)?;
        if let Some((path, fingerprint)) = self.picture {
            let verify = || {
                fs::symlink_metadata(&path)
                    .is_ok_and(|meta| meta.is_file() && image_fingerprint(&meta) == fingerprint)
                    .then_some(())
                    .ok_or("The picture changed. Refresh Files and select it again.")
            };
            verify()?;
            let unreadable = |_| "Choose a readable still picture of at most 64 MiB.";
            let source = images::read(&path).map_err(unreadable)?;
            let own = images::size(&source).map_err(unreadable)?;
            let image = images::wallpaper_pixels(source).map_err(unreadable)?;
            verify()?;
            appearance::set_personal_wallpaper(paths, &expected, own, image.width(), image.height(), image.as_raw())
                .map_err(|e| e.to_string())?;
            Ok("Picture pinned across themes.")
        } else {
            appearance::follow_theme_wallpaper(paths, &expected).map_err(|e| e.to_string())?;
            Ok("Following theme wallpaper.")
        }
    }
}
