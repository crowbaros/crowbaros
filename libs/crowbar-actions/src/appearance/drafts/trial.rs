// SPDX-License-Identifier: MIT

use super::{DraftSummary, storage};
use crate::{
    ActionError,
    appearance::{AppearancePaths, AppearanceRevision, WallpaperOrigin, load_for_edit, pictures},
};
use crowbar_protocol::launcher::{DraftChoice, DraftReview};
use crowbar_theme::{Appearance, SCHEMA_VERSION, Theme, images};
use sha2::{Digest, Sha256};

impl DraftSummary {
    /// Bind a desktop preview to this saved design and the tone shown in the simulator.
    pub fn review(&self, variant: Appearance) -> Result<DraftReview, ActionError> {
        let data = serde_json::to_vec(&(&self.info, &self.plan, &self.assets, &self.original, variant))
            .map_err(|_| ActionError::internal("Cannot identify this draft."))?;
        Ok(DraftReview {
            choice: DraftChoice {
                id: self.info.id.clone(),
                revision: self.info.revision,
                variant: variant.as_str().into(),
            },
            fingerprint: Sha256::digest(data).into(),
        })
    }

    fn wallpaper(&self, paths: &AppearancePaths) -> Result<Option<Vec<u8>>, ActionError> {
        let Some(index) = self.info.selected else {
            return Ok(None);
        };
        let dir = storage::directory(paths)?.join(&self.info.id);
        let bytes = self.assets[index].verified_bytes(&dir, index)?;
        let image = images::wallpaper_pixels(bytes).map_err(ActionError::invalid_input)?;
        pictures::encode(WallpaperOrigin::Bundled, image.width(), image.height(), image.as_raw()).map(Some)
    }
}

pub(in crate::appearance) struct StagedDraft {
    pub choice: DraftChoice,
    pub expected: AppearanceRevision,
    pub theme: Theme,
    pub pixels: Option<Vec<u8>>,
}

impl StagedDraft {
    pub(in crate::appearance) fn stage(paths: &AppearancePaths, review: &DraftReview) -> Result<Self, ActionError> {
        let tone = Appearance::ALL
            .into_iter()
            .find(|v| v.as_str() == review.choice.variant)
            .ok_or_else(|| ActionError::invalid_input("Choose a draft tone."))?;
        let row = storage::summary(paths, &review.choice.id)?;
        if row.review(tone)? != *review {
            return Err(ActionError::conflict("This draft changed. Review it again."));
        }
        let (expected, _) = load_for_edit(paths)?;
        let pixels = if expected.choice().wallpaper_pinned() {
            Ok(None)
        } else {
            row.wallpaper(paths)
        };
        storage::check_current(paths, &row)?;
        let pixels = pixels?;
        let theme = Theme {
            schema_version: SCHEMA_VERSION,
            id: review.preview_id(),
            name: "Draft preview".into(),
            author: String::new(),
            appearance: tone,
            colors: row.colors_for(tone),
            backgrounds: pixels
                .as_ref()
                .map(|_| "draft-wallpaper".to_owned())
                .into_iter()
                .collect(),
            root_dir: None,
            builtin: false,
        };
        Ok(Self {
            choice: review.choice.clone(),
            expected,
            theme,
            pixels,
        })
    }
}
