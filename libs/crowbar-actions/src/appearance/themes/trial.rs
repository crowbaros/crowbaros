// SPDX-License-Identifier: MIT

use super::{
    ActionError, ActiveTheme, AppearanceError, AppearanceField, AppearancePaths, PreparedTheme, SaveResult, Selection,
    Theme, revision, wallpaper,
};

use crate::appearance::AppearanceRevision;
use crowbar_protocol::launcher::{DraftChoice, EditPreview, EditSettings};
use crowbar_theme::store::SavedAppearance;
use std::sync::Arc;

enum Preview {
    Saved(DraftChoice),
    Edit(Box<EditPreview<ActiveTheme>>),
}

struct StagedDraft {
    choice: Preview,
    expected: SavedAppearance,
    theme: Theme,
    pixels: Option<Arc<Vec<u8>>>,
}

enum Source {
    Catalog(PreparedTheme),
    Draft(StagedDraft),
}

/// A private draft or catalog selection held in memory for a temporary desktop preview.
pub struct ThemeTrial {
    source: Source,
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

    pub(in crate::appearance) fn from_draft(
        choice: DraftChoice,
        expected: AppearanceRevision,
        theme: Theme,
        pixels: Option<Vec<u8>>,
    ) -> Result<Self, ActionError> {
        Self::new(Source::Draft(StagedDraft {
            choice: Preview::Saved(choice),
            expected: expected.choice().clone(),
            theme,
            pixels: pixels.map(Arc::new),
        }))
    }

    /// Validate a path-free edit before making it visible. Edits cannot be applied through a trial.
    pub fn stage_edit(
        paths: &AppearancePaths,
        edit: EditPreview<ActiveTheme>,
        pixels: Option<Arc<Vec<u8>>>,
    ) -> Result<Self, ActionError> {
        let expected = paths
            .theme_store()
            .display_appearance()
            .map_err(revision::store_error)?;
        revision::check_revision(&expected, Some(edit.settings.base_revision))?;
        let active = &edit.active;
        let invalid = || ActionError::invalid_input("Invalid desktop preview.");
        if !active.valid_preview()
            || edit.settings.editor.as_ref().is_some_and(|editor| {
                !editor.valid_preview()
                    || editor.studio != active.studio
                    || (editor.contrast == crowbar_theme::accessibility::ContrastMode::High)
                        != (active.contrast == crowbar_theme::accessibility::ContrastMode::High)
            })
            || pixels.as_ref().map_or(0, |data| data.len()) != edit.wallpaper_bytes as usize
            || edit.keep_wallpaper && pixels.is_some()
        {
            return Err(invalid());
        }
        let wallpaper = pixels
            .as_ref()
            .map(|data| wallpaper::decode(data).map(|(info, _)| info))
            .transpose()
            .map_err(|_| invalid())?;
        if !edit.keep_wallpaper && wallpaper.as_ref().map(|i| &i.revision) != active.background_revision.as_ref() {
            return Err(invalid());
        }
        let theme = Theme {
            schema_version: active.schema_version,
            id: active.theme_id.clone(),
            name: active.theme_name.clone(),
            appearance: active.appearance,
            colors: active.colors.clone(),
            author: String::new(),
            credits: None,
            backgrounds: vec![],
            root_dir: None,
            builtin: false,
        };
        Ok(Self {
            source: Source::Draft(StagedDraft {
                choice: Preview::Edit(Box::new(edit)),
                expected,
                theme,
                pixels,
            }),
            wallpaper,
        })
    }

    /// Mutable previews carry their own resolved settings until the next saved revision.
    pub fn edit(&self) -> Option<&EditSettings<ActiveTheme>> {
        match &self.source {
            Source::Draft(StagedDraft {
                choice: Preview::Edit(edit),
                ..
            }) => Some(&edit.settings),
            _ => None,
        }
    }

    pub fn edit_pixels(&self) -> Option<Arc<Vec<u8>>> {
        match &self.source {
            Source::Draft(StagedDraft {
                choice: Preview::Edit(_),
                pixels,
                ..
            }) => pixels.clone(),
            _ => None,
        }
    }

    pub fn applies_to(&self, saved: &SavedAppearance) -> bool {
        self.base_revision() >= saved.last_reset()
            && self.edit().is_none_or(|edit| edit.base_revision == saved.revision())
    }

    fn from_prepared(prepared: PreparedTheme) -> Result<Self, AppearanceError> {
        Ok(Self::new(Source::Catalog(prepared))?)
    }

    fn new(source: Source) -> Result<Self, ActionError> {
        let mut trial = Self {
            source,
            wallpaper: None,
        };
        trial.wallpaper = trial
            .pixels()
            .map(|pixels| {
                wallpaper::decode(pixels)
                    .map(|(info, _)| info)
                    .map_err(ActionError::internal)
            })
            .transpose()?;
        Ok(trial)
    }

    fn expected(&self) -> &SavedAppearance {
        match &self.source {
            Source::Catalog(c) => c.expected.choice(),
            Source::Draft(d) => &d.expected,
        }
    }

    pub fn base_revision(&self) -> u64 {
        self.expected().revision()
    }

    pub fn design(&self) -> &Theme {
        match &self.source {
            Source::Catalog(c) => &c.theme,
            Source::Draft(d) => &d.theme,
        }
    }

    pub fn draft(&self) -> Option<&DraftChoice> {
        match &self.source {
            Source::Draft(StagedDraft {
                choice: Preview::Saved(draft),
                ..
            }) => Some(draft),
            _ => None,
        }
    }

    /// Fingerprint of the catalog file used to produce the staged picture.
    pub fn background_digest(&self) -> Option<[u8; 32]> {
        match &self.source {
            Source::Catalog(c) => c.background.as_ref().map(|picture| picture.digest),
            Source::Draft(_) => None,
        }
    }

    pub fn keeps_photo(&self) -> bool {
        match &self.source {
            Source::Catalog(c) => c.selection == Selection::KeepPhoto,
            Source::Draft(d) => match &d.choice {
                Preview::Saved(_) => d.expected.wallpaper_pinned(),
                Preview::Edit(edit) => edit.keep_wallpaper,
            },
        }
    }

    /// Whether the requested preview would hide a personal or unverified picture.
    pub fn replaces_pin(&self) -> bool {
        self.expected().wallpaper_pinned() && !self.keeps_photo()
    }

    /// Resolve the staged design against the most recent Studio Mode setting.
    pub fn active(&self, studio: bool) -> ActiveTheme {
        if let Source::Draft(StagedDraft {
            choice: Preview::Edit(edit),
            ..
        }) = &self.source
        {
            return edit.active.clone();
        }
        let saved = self.expected();
        let background = match &self.source {
            Source::Catalog(c) => c
                .background
                .as_ref()
                .map(|bg| bg.name.clone())
                .or_else(|| saved.background_for(self.design()).map(str::to_owned)),
            Source::Draft(_) => None,
        };
        let mut active = ActiveTheme::from_theme(self.design().clone(), studio, background);
        let personalization = saved.personalization();
        active.visuals = personalization.visuals;
        let accents = match &self.source {
            Source::Catalog(_) => {
                active.typography = personalization.typography(self.design());
                active.icons = personalization.icons(self.design());
                active.cursor = personalization.cursor(self.design());
                personalization.accents(self.design())
            }
            Source::Draft(_) => {
                active.typography = saved.typography();
                active.icons = saved.icons();
                active.cursor = saved.cursor();
                crowbar_theme::personalization::Accents {
                    locked: personalization.locked_accent,
                    adjustment: None,
                }
            }
        };
        let display = crowbar_theme::preferences::AppearancePreferences {
            studio,
            ..Default::default()
        }
        .display_colors(active.appearance, &self.design().colors, accents.into());
        active.colors = display.colors;
        active.contrast = display.contrast;
        active.background_revision = self.wallpaper.as_ref().map(|info| info.revision.clone());
        active
    }

    pub fn wallpaper(&self) -> Option<&wallpaper::Info> {
        self.wallpaper.as_ref()
    }

    pub fn pixels(&self) -> Option<&[u8]> {
        match &self.source {
            Source::Catalog(c) => c.background.as_ref().map(|bg| bg.pixels.as_slice()),
            Source::Draft(d) => d.pixels.as_deref().map(Vec::as_slice),
        }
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
        let Source::Catalog(prepared) = &self.source else {
            return Err(ActionError::conflict(
                "Cancel the preview and save the draft as a new theme before applying it.",
            )
            .into());
        };
        let lock = revision::lock(paths)?.with_agent_source(from_agent);
        if !current() {
            return Err(ActionError::conflict("This preview is no longer current.").into());
        }
        let expected = prepared.expected.choice().personalization();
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
        prepared.publish(paths, lock)
    }
}
