// SPDX-License-Identifier: MIT

use super::{
    ActionError, ActiveTheme, AppearanceError, AppearancePaths, PreparedTheme, SaveResult, Selection, Theme, finish,
    revision, wallpaper,
};

/// A catalog selection and its normalized pixels held in memory until Apply.
pub struct ThemeTrial {
    prepared: PreparedTheme,
    wallpaper: Option<wallpaper::Info>,
}

impl ThemeTrial {
    /// Read and validate the choice without creating any account files.
    pub fn stage(paths: &AppearancePaths, id: &str, background: Option<&str>) -> Result<Self, AppearanceError> {
        let prepared = PreparedTheme::resolve(paths, Some(id), background, true)?;
        let wallpaper = prepared
            .background
            .as_ref()
            .map(|picture| {
                wallpaper::decode(&picture.pixels)
                    .map(|(info, _)| info)
                    .map_err(ActionError::internal)
            })
            .transpose()?;
        Ok(Self { prepared, wallpaper })
    }

    pub fn base_revision(&self) -> u64 {
        self.prepared.expected.choice().revision()
    }

    pub fn design(&self) -> &Theme {
        &self.prepared.theme
    }

    pub fn keeps_photo(&self) -> bool {
        self.prepared.selection == Selection::KeepPhoto
    }

    /// Resolve the staged design against the most recent Studio Mode setting.
    pub fn active(&self, studio: bool) -> ActiveTheme {
        let background = self.prepared.background.as_ref().map(|bg| bg.name.clone()).or_else(|| {
            self.prepared
                .expected
                .choice()
                .background_for(self.design())
                .map(str::to_owned)
        });
        let mut active = ActiveTheme::from_theme(self.design().clone(), studio, background);
        active.background_revision = self.wallpaper.as_ref().map(|info| info.revision.clone());
        active
    }

    pub fn wallpaper(&self) -> Option<&wallpaper::Info> {
        self.wallpaper.as_ref()
    }

    pub fn pixels(&self) -> Option<&[u8]> {
        self.prepared.background.as_ref().map(|bg| bg.pixels.as_slice())
    }

    /// Recheck the preview against the catalog and saved choice, then publish those exact bytes.
    pub fn apply(&self, paths: &AppearancePaths, from_agent: bool) -> Result<SaveResult, AppearanceError> {
        let mut lock = revision::lock(paths)?.with_agent_source(from_agent);
        let (current, before) = revision::read_locked(paths, &lock);
        self.prepared.commit_locked(paths, &current, &mut lock)?;
        Ok(finish(paths, lock, &before))
    }
}
