// SPDX-License-Identifier: MIT

use crate::{
    ActionError,
    appearance::{
        AppearanceChange, AppearancePaths, SaveResult, WallpaperChange, change, revision,
        selection::{Picture, Selection},
    },
};
use crowbar_protocol::launcher::{EditPreview, EditSettings};
use crowbar_theme::{
    ActiveTheme, Theme,
    icons::AppIcons,
    preferences::PreferenceEdits,
    store::SavedAppearance,
    wallpaper::{self, SetupEdits},
};
use std::sync::Arc;

struct Edit {
    preview: EditPreview<ActiveTheme>,
    saved: SavedAppearance,
    pixels: Option<Arc<Vec<u8>>>,
}

enum Choice {
    Library(Selection),
    Edit(Edit),
}

/// A theme from the library, or a design still being edited, held in memory for a temporary desktop preview.
pub struct ThemeTrial {
    choice: Choice,
    wallpaper: Option<wallpaper::Info>,
}

impl ThemeTrial {
    /// Read and validate a listed theme without creating any account files.
    pub fn stage(paths: &AppearancePaths, id: &str, background: Option<&str>) -> Result<Self, ActionError> {
        let wallpaper = background.map(|name| WallpaperChange::Background(name.to_owned()));
        Self::library(Selection::stage(paths, Some(id), wallpaper.as_ref(), false)?)
    }

    /// Preview another background of the applied theme, with the colors it was applied with.
    pub fn stage_background(paths: &AppearancePaths, id: &str, background: &str) -> Result<Self, ActionError> {
        let wallpaper = WallpaperChange::Background(background.to_owned());
        let selection = Selection::stage(paths, None, Some(&wallpaper), false)?;
        if selection.saved.theme_id() != id {
            return Err(ActionError::conflict("Choose a wallpaper of the current theme."));
        }
        Self::library(selection)
    }

    fn library(selection: Selection) -> Result<Self, ActionError> {
        let wallpaper = match &selection.picture {
            Picture::Background(background) => {
                Some(wallpaper::decode(&background.pixels).map_err(ActionError::internal)?.0)
            }
            _ => None,
        };
        Ok(Self {
            choice: Choice::Library(selection),
            wallpaper,
        })
    }

    /// Validate a path-free edit before making it visible. An edit cannot be applied through its trial.
    pub fn stage_edit(
        paths: &AppearancePaths,
        preview: EditPreview<ActiveTheme>,
        pixels: Option<Arc<Vec<u8>>>,
    ) -> Result<Self, ActionError> {
        let saved = paths
            .theme_store()
            .display_appearance()
            .map_err(revision::store_error)?;
        revision::check_revision(&saved, Some(preview.base_revision))?;
        let invalid = || ActionError::invalid_input("Invalid desktop preview.");
        if !preview.active.valid_preview()
            || pixels.as_ref().map_or(0, |data| data.len()) != preview.wallpaper_bytes as usize
            || preview.keep_wallpaper && pixels.is_some()
        {
            return Err(invalid());
        }
        let wallpaper = pixels
            .as_ref()
            .map(|data| wallpaper::decode(data).map(|(info, _)| info))
            .transpose()
            .map_err(|_| invalid())?;
        if !preview.keep_wallpaper
            && wallpaper.as_ref().map(|info| &info.revision) != preview.active.background_revision.as_ref()
        {
            return Err(invalid());
        }
        Ok(Self {
            choice: Choice::Edit(Edit { preview, saved, pixels }),
            wallpaper,
        })
    }

    fn saved(&self) -> &SavedAppearance {
        match &self.choice {
            Choice::Library(selection) => &selection.saved,
            Choice::Edit(edit) => &edit.saved,
        }
    }

    pub fn base_revision(&self) -> u64 {
        self.saved().revision()
    }

    /// The listed theme on trial, or none for an edit or another background of the applied theme.
    pub fn theme(&self) -> Option<&Theme> {
        match &self.choice {
            Choice::Library(selection) => selection.theme.as_ref(),
            Choice::Edit(_) => None,
        }
    }

    pub fn is_edit(&self) -> bool {
        matches!(self.choice, Choice::Edit(_))
    }

    /// The app icons an edit shows, or none if they follow the saved choice.
    pub fn app_icons(&self) -> Option<AppIcons> {
        match &self.choice {
            Choice::Library(_) => None,
            Choice::Edit(edit) => Some(edit.preview.active.icons.apps),
        }
    }

    /// The unsaved preferences an edit shows, or none if it follows the saved ones.
    pub fn settings(&self) -> Option<EditSettings> {
        let Choice::Edit(edit) = &self.choice else {
            return None;
        };
        Some(EditSettings {
            base_revision: edit.preview.base_revision,
            reduced_motion: edit.preview.reduced_motion?,
        })
    }

    pub fn edit_pixels(&self) -> Option<Arc<Vec<u8>>> {
        match &self.choice {
            Choice::Edit(edit) => edit.pixels.clone(),
            Choice::Library(_) => None,
        }
    }

    /// Whether the trial can stay on screen over this saved desktop. Unsaved preferences end with the
    /// next save. A theme stays until the saved theme or wallpaper changes.
    pub fn applies_to(&self, saved: &SavedAppearance) -> bool {
        if self.settings().is_some() {
            return self.base_revision() == saved.revision();
        }
        revision::same_look(self.saved(), saved)
    }

    /// Fingerprint of the library file used to produce the staged picture.
    pub fn background_digest(&self) -> Option<[u8; 32]> {
        match &self.choice {
            Choice::Library(Selection {
                picture: Picture::Background(background),
                ..
            }) => Some(background.digest),
            _ => None,
        }
    }

    pub fn keeps_photo(&self) -> bool {
        match &self.choice {
            Choice::Library(selection) => {
                matches!(selection.picture, Picture::Keep)
                    && (selection.saved.wallpaper_pinned() || selection.saved.wallpaper().source.is_some())
            }
            Choice::Edit(edit) => edit.preview.keep_wallpaper,
        }
    }

    /// Whether the requested preview would hide a personal or unverified picture.
    pub fn replaces_pin(&self) -> bool {
        self.saved().wallpaper_pinned() && !self.keeps_photo()
    }

    /// The desktop to show, with the saved preferences unless the edit brings its own.
    pub fn active(&self) -> ActiveTheme {
        let selection = match &self.choice {
            Choice::Library(selection) => selection,
            Choice::Edit(edit) => return edit.preview.active.clone(),
        };
        let saved = selection.saved.active_without_path();
        let chosen = match &selection.picture {
            Picture::Background(background) => Some(background.name.as_str()),
            _ => None,
        };
        let mut active = match &selection.theme {
            Some(theme) => {
                let background = chosen.or_else(|| selection.saved.background_for(theme));
                let mut active = ActiveTheme::from_theme(theme, background);
                active.follow_saved(&saved);
                if chosen.is_none() {
                    active.builtin_wallpaper = saved.builtin_wallpaper;
                }
                active.wallpaper = saved.wallpaper;
                active
            }
            None => ActiveTheme {
                background: chosen.map(str::to_owned).or(saved.background.clone()),
                ..saved
            },
        };
        if !matches!(selection.picture, Picture::Keep) {
            active.wallpaper.clear();
        }
        active.background_revision = self.wallpaper.as_ref().map(|info| info.revision.clone());
        active
    }

    pub fn wallpaper(&self) -> Option<&wallpaper::Info> {
        self.wallpaper.as_ref()
    }

    pub fn pixels(&self) -> Option<&[u8]> {
        match &self.choice {
            Choice::Library(Selection {
                picture: Picture::Background(background),
                ..
            }) => Some(&background.pixels),
            Choice::Library(_) => None,
            Choice::Edit(edit) => edit.pixels.as_deref().map(Vec::as_slice),
        }
    }

    /// Apply a fresh selection on behalf of a verified session client.
    pub fn apply_fresh(
        paths: &AppearancePaths,
        id: &str,
        background: Option<&str>,
        from_agent: bool,
    ) -> Result<SaveResult, ActionError> {
        let change = AppearanceChange {
            theme: Some(id.to_owned()),
            wallpaper: background.map(|name| WallpaperChange::Background(name.to_owned())),
            ..Default::default()
        };
        change::apply_as(paths, &change, from_agent)
    }

    /// Recheck both the selection and the trial's ownership after waiting for the writer.
    pub fn apply(
        &self,
        paths: &AppearancePaths,
        from_agent: bool,
        current: impl FnOnce() -> bool,
    ) -> Result<SaveResult, ActionError> {
        let Choice::Library(selection) = &self.choice else {
            return Err(ActionError::conflict("Save the theme before applying it."));
        };
        let lock = revision::lock(paths)?.with_agent_source(from_agent);
        if !current() {
            return Err(ActionError::conflict("This preview is no longer current."));
        }
        if !selection.is_current(&paths.theme_store(), &lock) {
            return Err(ActionError::conflict(
                "The theme or the desktop changed during the preview. Choose the theme again.",
            ));
        }
        selection.publish(paths, lock, &PreferenceEdits::default(), SetupEdits::default())
    }
}
