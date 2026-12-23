// SPDX-License-Identifier: MIT
//! Private editable designs, independent of installed themes and the live appearance.

mod actions;
mod artwork;
#[cfg(any(test, feature = "test-support"))]
pub mod artwork_fixture;
mod colors;
mod imports;
mod pictures;
mod storage;
mod suggestions;
mod trial;
pub(super) use actions::{add_to_catalog, reviewed};
pub(super) use storage::summary;
#[cfg(test)]
mod tests;

pub use actions::{
    DraftPage, DraftReceipt, GenerateArgs, SavedTheme, ThemeCreateArgs, ThemeDraftsArgs, ThemeEditArgs, ThemeSaveArgs,
    create, edit, list, save, save_as_theme,
};
pub use artwork::{
    ArtworkGeneration, ArtworkOffer, ArtworkResult, ThemeArtworkArgs, artwork_offer, discard_artwork, generate_artwork,
    keep_artwork,
};
pub use colors::{ColorChange, ColorReport, ContrastReport, FailingPair, RoleColor, RoleColors};
pub use imports::{ImportFormat, ImportReport, ImportSource, import_omarchy, import_palette};
pub use pictures::{PICTURE_LIMIT, Picture, PictureUse, WallpaperStudy};
pub use storage::{cancel_suggestions, open_draft, save_draft, summaries};
pub use suggestions::{Suggestion, SuggestionResult, Suggestions, ThemeSuggestArgs, suggest};

use super::hex;
use crate::{ActionError, appearance::AppearancePaths};
use crowbar_theme::{Appearance, ThemeColors, editing::ColorPlan, extract::Study, personalization::Accent, slugify};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DraftInfo {
    pub id: String,
    pub revision: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggestion: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub artwork: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub import: Option<Box<ImportReport>>,
    pub name: String,
    pub variant: Appearance,
    pub study: Study,
    pub accent: Accent,
    pub samples: Vec<Accent>,
    pub pictures: usize,
    pub selected: Option<usize>,
}

impl DraftInfo {
    pub(in crate::appearance) fn require_kept(&self) -> Result<(), ActionError> {
        if self.artwork {
            return Err(ActionError::conflict("Review the artwork and keep the draft first."));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DraftSummary {
    pub info: DraftInfo,
    pub result_accent: Accent,
    plan: ColorPlan,
    assets: Vec<pictures::Asset>,
    original: Option<Original>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Original {
    variant: Appearance,
    colors: ThemeColors,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    credit: Option<String>,
}

fn artwork_id(id: &str) -> bool {
    id.strip_prefix("art-").is_some_and(|v| hex(v, 24))
}

fn copy_name(mut name: String) -> String {
    let original = slugify(&name);
    name.truncate(name.floor_char_boundary(75));
    while !name.is_empty() {
        let id = format!("{}-copy", slugify(&name));
        if id.len() <= 64 && id != original {
            break;
        }
        name.pop();
    }
    format!("{} copy", name.trim_end())
}

#[derive(Clone, Debug)]
pub struct Draft {
    pub plan: ColorPlan,
    import: Option<Box<ImportReport>>,
    original: Option<Original>,
    saved: Option<Box<DraftSummary>>,
    pub(super) pending_artwork: bool,
    pub name: String,
    pub variant: Appearance,
    pub study: Study,
    pub accent: Accent,
    samples: Vec<Accent>,
    pictures: Vec<Picture>,
    selected: usize,
}

impl Draft {
    fn returned_artwork(path: &std::path::Path) -> Result<Self, ActionError> {
        let mut draft = Self::blank();
        draft.picture(path, PictureUse::Study)?;
        draft.pictures[0].use_generic_name()?;
        draft.pending_artwork = true;
        Ok(draft)
    }

    pub fn blank() -> Self {
        let samples = [
            (73, 215, 232),
            (102, 158, 255),
            (159, 124, 242),
            (220, 107, 152),
            (234, 116, 71),
            (231, 181, 75),
            (83, 186, 132),
            (141, 161, 178),
        ]
        .map(|(r, g, b)| Accent::from_rgb(r, g, b));
        Self {
            plan: ColorPlan::default(),
            import: None,
            original: None,
            saved: None,
            pending_artwork: false,
            name: String::new(),
            variant: Appearance::Dark,
            study: Study::Natural,
            accent: samples[0],
            samples: samples.into(),
            pictures: Vec::new(),
            selected: 0,
        }
    }

    /// Copy the catalog variant's own palette and artwork, independent of desktop overrides.
    pub fn duplicate(paths: &AppearancePaths, id: &str) -> Result<Self, ActionError> {
        let store = paths.theme_store();
        let theme = store
            .get_theme(id)
            .ok_or_else(|| ActionError::unavailable("Theme not found."))?;
        if theme.backgrounds.len() > PICTURE_LIMIT {
            return Err(ActionError::invalid_input("A draft holds at most 16 wallpapers."));
        }
        let mut pictures = Vec::new();
        for name in &theme.backgrounds {
            let path = store
                .resolve_background_path(&theme, Some(name))
                .ok_or_else(|| ActionError::unavailable("A picture is missing from this theme."))?;
            pictures.push(Picture::from_theme(&path, name.clone())?);
        }
        let credit = theme
            .palette_credit()
            .map_err(|e| ActionError::internal(e.to_string()))?;
        let mut draft = Self::from_palette(copy_name(theme.name), theme.appearance, theme.colors, credit);
        draft.pictures = pictures;
        Ok(draft)
    }

    fn from_palette(name: String, variant: Appearance, mut colors: ThemeColors, credit: Option<String>) -> Self {
        let plan = ColorPlan::from_palette(variant, &mut colors);
        let mut samples = Vec::new();
        for color in [
            colors.accent,
            colors.focus,
            colors.success,
            colors.warning,
            colors.danger,
        ]
        .into_iter()
        .chain(colors.ansi)
        {
            let accent = Accent::from_color(color);
            if !samples.contains(&accent) {
                samples.push(accent);
            }
            if samples.len() == 8 {
                break;
            }
        }
        Self {
            saved: None,
            pending_artwork: false,
            name,
            variant,
            study: Study::Natural,
            accent: Accent::from_color(colors.accent),
            plan,
            import: None,
            original: Some(Original {
                variant,
                colors,
                credit,
            }),
            samples,
            pictures: Vec::new(),
            selected: 0,
        }
    }

    /// Keep the working choices and picture references, but save them under a new identity.
    pub fn edit_copy(&mut self) {
        self.saved = None;
        self.name = copy_name(std::mem::take(&mut self.name));
    }

    /// Check that the saved record of an open draft is still readable and unchanged, without loading its pictures.
    pub fn check_saved(&self, paths: &AppearancePaths) -> Result<(), ActionError> {
        if let Some(saved) = &self.saved {
            storage::check_current(paths, saved)?;
        }
        Ok(())
    }

    /// Compare the opened revision, including its original palette and artwork, without reading the pictures.
    pub fn matches_saved(&self, row: &DraftSummary) -> bool {
        self.saved.as_deref() == Some(row)
    }

    /// Whether the working design still matches the last opened or saved revision.
    pub fn unchanged(&self) -> bool {
        let Some(saved) = &self.saved else { return false };
        let info = &saved.info;
        self.name == info.name
            && self.study == info.study
            && self.variant == info.variant
            && self.accent == info.accent
            && self.samples == info.samples
            && self.selected() == info.selected
            && self.plan == saved.plan
            && self.import == info.import
            && self.original == saved.original
            && self.pictures.len() == saved.assets.len()
            && saved
                .assets
                .iter()
                .zip(&self.pictures)
                .all(|(asset, picture)| asset.matches(picture))
    }

    /// The exact revision opened or last saved, even while the working copy has unsaved changes.
    pub fn saved(&self) -> Option<&DraftSummary> {
        self.saved.as_deref()
    }

    pub fn id(&self) -> Option<&str> {
        self.saved.as_ref().map(|row| row.info.id.as_str())
    }

    pub fn revision(&self) -> u64 {
        self.saved.as_ref().map_or(0, |row| row.info.revision)
    }

    pub fn import_report(&self) -> Option<&ImportReport> {
        self.import.as_deref()
    }

    pub fn samples(&self) -> &[Accent] {
        &self.samples
    }

    pub fn colors(&self) -> ThemeColors {
        self.colors_for(self.variant)
    }

    /// Resolve another tone without changing the working choices or reading artwork.
    pub fn colors_for(&self, tone: Appearance) -> ThemeColors {
        self.colors_with(tone, &self.plan)
    }

    fn colors_with(&self, tone: Appearance, plan: &ColorPlan) -> ThemeColors {
        plan.palette(
            tone,
            self.study,
            self.accent,
            self.original.as_ref().map(Original::palette),
        )
    }
}

impl Original {
    fn palette(&self) -> (Appearance, &ThemeColors) {
        (self.variant, &self.colors)
    }
}

/// Prepare a returned picture for editor tests without contacting a harness.
#[cfg(feature = "test-support")]
pub fn artwork_for_test(paths: &AppearancePaths, path: &std::path::Path) -> Result<DraftInfo, ActionError> {
    storage::stage_artwork(paths, &Draft::returned_artwork(path)?, || Ok(()))
}
