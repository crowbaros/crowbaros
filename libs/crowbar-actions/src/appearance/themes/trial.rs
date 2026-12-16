// SPDX-License-Identifier: MIT

use super::{
    ActionError, ActiveTheme, AppearanceError, AppearanceField, AppearancePaths, PreparedTheme, SaveResult, Selection,
    Theme, revision, wallpaper,
};

/// A catalog selection and its normalized pixels held in memory until Apply.
pub struct ThemeTrial {
    prepared: PreparedTheme,
    wallpaper: Option<wallpaper::Info>,
}

impl ThemeTrial {
    /// Read and validate the choice without creating any account files.
    pub fn stage(paths: &AppearancePaths, id: &str, background: Option<&str>) -> Result<Self, AppearanceError> {
        Self::from_prepared(PreparedTheme::stage(paths, Some(id), background)?)
    }

    /// Preview a wallpaper of the verified saved design without reapplying its palette.
    pub fn stage_background(paths: &AppearancePaths, id: &str, background: &str) -> Result<Self, AppearanceError> {
        let prepared = PreparedTheme::stage(paths, None, Some(background))?;
        if prepared.theme.id != id {
            return Err(ActionError::conflict("Choose a wallpaper of the current theme.").into());
        }
        Self::from_prepared(prepared)
    }

    fn from_prepared(prepared: PreparedTheme) -> Result<Self, AppearanceError> {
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

    /// Fingerprint of the file used to produce the staged picture.
    pub fn background_digest(&self) -> Option<[u8; 32]> {
        self.prepared.background.as_ref().map(|picture| picture.digest)
    }

    pub fn keeps_photo(&self) -> bool {
        self.prepared.selection == Selection::KeepPhoto
    }

    /// Whether the requested preview would hide a personal or unverified picture.
    pub fn replaces_pin(&self) -> bool {
        self.prepared.expected.choice().wallpaper_pinned() && !self.keeps_photo()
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
        let personalization = self.prepared.expected.choice().personalization();
        active.visuals = personalization.visuals;
        active.typography = personalization.typography(self.design());
        active.icons = personalization.icons(self.design());
        active.cursor = personalization.cursor(self.design());
        let display = crowbar_theme::preferences::AppearancePreferences {
            studio,
            ..Default::default()
        }
        .display_colors(
            active.appearance,
            &self.design().colors,
            personalization.accents(self.design()).into(),
        );
        active.colors = display.colors;
        active.contrast = display.contrast;
        active.background_revision = self.wallpaper.as_ref().map(|info| info.revision.clone());
        active
    }

    pub fn wallpaper(&self) -> Option<&wallpaper::Info> {
        self.wallpaper.as_ref()
    }

    pub fn pixels(&self) -> Option<&[u8]> {
        self.prepared.background.as_ref().map(|bg| bg.pixels.as_slice())
    }

    /// Apply a fresh selection on behalf of a verified session client.
    pub fn apply_fresh(
        paths: &AppearancePaths,
        id: &str,
        background: Option<&str>,
        from_agent: bool,
    ) -> Result<SaveResult, AppearanceError> {
        let prepared = PreparedTheme::stage(paths, Some(id), background)?;
        prepared.publish(paths, revision::lock(paths)?.with_agent_source(from_agent))
    }

    /// Recheck both the selection and the trial's ownership after waiting for the writer.
    pub fn apply(
        &self,
        paths: &AppearancePaths,
        from_agent: bool,
        current: impl FnOnce() -> bool,
    ) -> Result<SaveResult, AppearanceError> {
        let lock = revision::lock(paths)?.with_agent_source(from_agent);
        if !current() {
            return Err(ActionError::conflict("This preview is no longer current.").into());
        }
        let expected = self.prepared.expected.choice().personalization();
        let latest = lock.current().personalization();
        let mut fields = Vec::new();
        if expected.accents(self.design()) != latest.accents(self.design()) {
            fields.push(AppearanceField::Accent);
        }
        let reviewed = expected.typography(self.design());
        let saved = latest.typography(self.design());
        if reviewed.adjustment.interface != saved.adjustment.interface {
            fields.push(AppearanceField::InterfaceFont);
        }
        if reviewed.adjustment.monospace != saved.adjustment.monospace {
            fields.push(AppearanceField::MonospaceFont);
        }
        let reviewed = expected.icons(self.design()).adjustment;
        let saved = latest.icons(self.design()).adjustment;
        if reviewed.treatment != saved.treatment {
            fields.push(AppearanceField::IconTreatment);
        }
        if reviewed.folder != saved.folder {
            fields.push(AppearanceField::FolderColor);
        }
        let reviewed = expected.cursor(self.design()).adjustment;
        let saved = latest.cursor(self.design()).adjustment;
        if reviewed.family != saved.family {
            fields.push(AppearanceField::CursorFamily);
        }
        if reviewed.size != saved.size {
            fields.push(AppearanceField::CursorSize);
        }
        if !fields.is_empty() {
            return Err(AppearanceError::Conflict {
                fields,
                latest: Box::new(revision::read_locked(paths, &lock).0),
            });
        }
        self.prepared.publish(paths, lock)
    }
}
