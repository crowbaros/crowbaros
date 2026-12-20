// SPDX-License-Identifier: MIT

use super::revision::{AppearanceError, AppearanceField, AppearanceRevision, lock_at, read_locked, store_error};
use super::store::{SaveResult, saved, with_motion};
use super::types::{
    APPEARANCE_SCHEMA_VERSION, AccentEdit, Appearance, AppearanceEdits, AppearancePaths, AppearancePreferences,
    AppearanceSetArgs, Motion, NoAnimations,
};
use crate::error::ActionError;
use crowbar_theme::store::{AppearanceLock, DesignKey, PersonalizationDraft, SavedAppearance, WallpaperEdit};

/// Apply a partial appearance update (`appearance set`) using CrowbarOS's
/// default [`NoAnimations`] motion adapter.
pub fn set(paths: &AppearancePaths, args: &AppearanceSetArgs) -> Result<Appearance, ActionError> {
    set_with_motion(paths, args, &NoAnimations).map(|r| r.appearance)
}

/// Apply a partial appearance update (`appearance set`) with an explicit
/// [`Motion`] adapter.
pub fn set_with_motion(
    paths: &AppearancePaths,
    args: &AppearanceSetArgs,
    motion: &(impl Motion + ?Sized),
) -> Result<SaveResult, ActionError> {
    if args.is_empty() {
        return Err(ActionError::invalid_input(
            "Choose an app appearance, theme, style, font, icon, cursor, wallpaper, accent, accent lock, Studio Mode, high contrast, reduced motion or text size setting.",
        ));
    }
    if args.theme.is_some() && args.wallpaper.is_none() {
        let (expected, _) = super::load_for_edit(paths)?;
        return args
            .save_preset(paths, &expected, motion)
            .map_err(|error| ActionError::new(error.kind(), error.to_string()));
    }
    let mut lock = lock_at(paths, args.expected_revision)?;
    let edits = args.adjustments(lock.current());
    if let Some(draft) = &edits {
        let base = lock.current().clone();
        lock.stage_personalization(&base, draft).map_err(store_error)?;
    }
    commit_preferences(paths, lock, args, edits.as_ref(), None, motion)
}

impl AppearanceSetArgs {
    pub(super) fn save_preset(
        &self,
        paths: &AppearancePaths,
        expected: &AppearanceRevision,
        motion: &(impl Motion + ?Sized),
    ) -> Result<SaveResult, AppearanceError> {
        let edits = self.adjustments(expected.choice());
        save_changes(paths, expected, self.clone(), edits.as_ref(), None, motion)
    }

    fn adjustments(&self, base: &SavedAppearance) -> Option<PersonalizationDraft> {
        if self.accent.is_none()
            && self.lock_accent.is_none()
            && self.apps.is_empty()
            && self.visuals.is_empty()
            && self.typography.is_empty()
            && self.icons.is_empty()
            && self.cursor.is_empty()
        {
            return None;
        }
        let selected = self
            .theme
            .or_else(|| self.wallpaper.map(|_| base.preferences().theme))
            .map(super::Theme::builtin);
        let mut draft = base.personalization().draft();
        draft.apply_apps(&self.apps);
        draft.apply_style(self.visuals);
        draft.apply_fonts(base, selected.as_ref(), self.typography);
        draft.apply_icons(base, selected.as_ref(), self.icons);
        draft.apply_cursor(base, selected.as_ref(), self.cursor);
        let next = &mut draft.values;
        if let Some(edit) = self.accent {
            let value = match edit {
                AccentEdit::Set(color) => Some(color),
                AccentEdit::Inherit => None,
            };
            next.set_accent(DesignKey::selected(base, selected.as_ref()), value);
        }
        if let Some(lock) = self.lock_accent {
            if !lock {
                next.locked_accent = None;
            } else if self.accent.is_some() || next.locked_accent.is_none() {
                next.locked_accent = None;
                let local = match &selected {
                    Some(design) => next.accents(design).resolve(&design.colors, false),
                    None => next.accents(base).resolve(base.colors(), false),
                };
                next.locked_accent = Some(local.choice);
            }
        }
        if self.theme.is_some() {
            draft.include_requested_accents(
                selected.as_ref().filter(|_| self.accent.is_some()),
                self.lock_accent.is_some(),
            );
        }
        Some(draft)
    }
}

impl AppearanceEdits {
    /// A wallpaper-only edit keeps a built-in theme. It replaces a catalog
    /// theme that the built-in picker cannot represent.
    pub fn targets_theme(&self, initial: &AppearanceRevision, latest: &AppearanceRevision) -> bool {
        self.theme || (self.wallpaper && (!initial.uses_builtin_theme() || !latest.uses_builtin_theme()))
    }
}

/// Merge a draft against its starting revision. An explicit choice can
/// replace a catalog entry even if the built-in preference does not change.
pub fn save_checked(
    paths: &AppearancePaths,
    draft: &AppearancePreferences,
    expected: &AppearanceRevision,
    selection: AppearanceEdits,
    motion: &(impl Motion + ?Sized),
) -> Result<SaveResult, AppearanceError> {
    if draft.schema_version != APPEARANCE_SCHEMA_VERSION {
        return Err(ActionError::invalid_input("Unsupported settings version.").into());
    }
    let base = expected.preferences();
    let selected = AppearanceEdits {
        photo: selection.photo,
        personalization: selection.personalization,
        theme: base.theme != draft.theme || selection.theme,
        wallpaper: base.wallpaper != draft.wallpaper || selection.wallpaper,
        studio: base.studio != draft.studio || selection.studio,
        reduced_motion: base.reduced_motion != draft.reduced_motion || selection.reduced_motion,
        high_contrast: base.high_contrast != draft.high_contrast || selection.high_contrast,
        text_size: base.text_size != draft.text_size || selection.text_size,
    };
    let changes = AppearanceSetArgs {
        theme: selected.theme.then_some(draft.theme),
        wallpaper: selected.wallpaper.then_some(draft.wallpaper),
        studio: selected.studio.then_some(draft.studio),
        reduced_motion: selected.reduced_motion.then_some(draft.reduced_motion),
        high_contrast: selected.high_contrast.then_some(draft.high_contrast),
        text_size: selected.text_size.then_some(draft.text_size),
        ..Default::default()
    };
    save_changes(
        paths,
        expected,
        changes,
        selected.personalization.as_ref(),
        selected.photo.as_ref(),
        motion,
    )
}

fn save_changes(
    paths: &AppearancePaths,
    expected: &AppearanceRevision,
    mut changes: AppearanceSetArgs,
    personalization: Option<&PersonalizationDraft>,
    photo: Option<&super::PhotoEdit>,
    motion: &(impl Motion + ?Sized),
) -> Result<SaveResult, AppearanceError> {
    if matches!(photo, Some(super::PhotoEdit::FollowSelection)) && changes.wallpaper.is_none() {
        return Err(ActionError::invalid_input("Choose a wallpaper before releasing the picture.").into());
    }
    if changes.theme.is_none()
        && changes.wallpaper.is_none()
        && let Some(super::PhotoEdit::FollowTheme {
            theme,
            background,
            digest,
        }) = photo
    {
        return super::save_catalog_checked(
            paths,
            expected,
            super::CatalogEdit {
                theme,
                personalization,
                photo,
                expected_revision: changes.expected_revision,
                background: Some(background),
                digest: Some(*digest),
                studio: changes.studio,
                reduced_motion: changes.reduced_motion,
                high_contrast: changes.high_contrast,
                text_size: changes.text_size,
            },
            motion,
        );
    }
    if let Some(preset) = changes.theme
        && changes.wallpaper.is_none()
        && photo.is_none()
        && !expected.choice().wallpaper_pinned()
        && !expected.choice().matches_theme(&preset.builtin())
        && let Some(name) = expected.choice().background_for(&preset.builtin())
    {
        let Some(wallpaper) = expected.choice().preset_wallpaper(preset) else {
            let edit = super::CatalogEdit {
                photo: None,
                theme: &preset.builtin(),
                personalization,
                expected_revision: changes.expected_revision,
                background: Some(name),
                digest: None,
                studio: changes.studio,
                reduced_motion: changes.reduced_motion,
                high_contrast: changes.high_contrast,
                text_size: changes.text_size,
            };
            return super::save_catalog_checked(paths, expected, edit, motion);
        };
        changes.wallpaper = Some(wallpaper);
    }
    let mut lock = lock_at(paths, changes.expected_revision)?;
    let (current, _) = read_locked(paths, &lock);
    let selection = AppearanceEdits {
        theme: changes.theme.is_some(),
        wallpaper: changes.wallpaper.is_some(),
        ..Default::default()
    };
    let mut fields = Vec::new();
    if selection.targets_theme(expected, &current) || photo.is_some_and(|edit| !edit.pinned()) {
        fields.push(AppearanceField::Theme);
    }
    if changes.wallpaper.is_some() || photo.is_some() {
        fields.push(AppearanceField::Wallpaper);
    }
    if changes.studio.is_some() {
        fields.push(AppearanceField::Studio);
    }
    if changes.reduced_motion.is_some() {
        fields.push(AppearanceField::ReducedMotion);
    }
    if changes.high_contrast.is_some() {
        fields.push(AppearanceField::HighContrast);
    }
    if changes.text_size.is_some() {
        fields.push(AppearanceField::TextSize);
    }
    expected.check(&current, &fields)?;
    expected.stage_edits(&mut lock, &current, personalization)?;
    if let Some(super::PhotoEdit::FollowBuiltin(digest)) = photo
        && !selection.theme
        && !selection.wallpaper
        && super::pictures::builtin_digest(&paths.theme_store().wallpaper_path(current.preferences().wallpaper))?
            != *digest
    {
        return Err(ActionError::conflict("The wallpaper changed. Choose it again.").into());
    }
    Ok(commit_preferences(
        paths,
        lock,
        &changes,
        personalization,
        photo,
        motion,
    )?)
}

fn commit_preferences(
    paths: &AppearancePaths,
    mut lock: AppearanceLock,
    changes: &AppearanceSetArgs,
    edits: Option<&PersonalizationDraft>,
    photo: Option<&super::PhotoEdit>,
    motion: &(impl Motion + ?Sized),
) -> Result<SaveResult, ActionError> {
    let current = lock.current().preferences();
    let remembered = changes.theme.and_then(|theme| lock.current().preset_wallpaper(theme));
    let draft = AppearancePreferences {
        theme: changes.theme.unwrap_or(current.theme),
        wallpaper: changes.wallpaper.or(remembered).unwrap_or(current.wallpaper),
        studio: changes.studio.unwrap_or(current.studio),
        reduced_motion: changes.reduced_motion.unwrap_or(current.reduced_motion),
        high_contrast: changes.high_contrast.unwrap_or(current.high_contrast),
        text_size: changes.text_size.unwrap_or(current.text_size),
        schema_version: APPEARANCE_SCHEMA_VERSION,
    };
    let selected = changes.theme.is_some() || changes.wallpaper.is_some();
    let picture = if let Some(super::PhotoEdit::Pin(image)) = photo {
        WallpaperEdit::Replace(&image.0)
    } else if changes.wallpaper.is_some() || photo.is_some() {
        WallpaperEdit::Restore
    } else {
        WallpaperEdit::Keep
    };
    let first_desktop = lock.current().revision() == 0
        && (changes.studio.is_some()
            || changes.reduced_motion.is_some()
            || changes.high_contrast.is_some()
            || changes.text_size.is_some()
            || !edits.is_some_and(PersonalizationDraft::only_apps));
    let sync_apps = selected
        || changes.studio.is_some()
        || changes.high_contrast.is_some()
        || changes.text_size.is_some()
        || edits.is_some_and(PersonalizationDraft::edits_accents)
        || first_desktop;
    with_motion(motion, draft.skip_transitions(), || {
        if selected && let Some(super::PhotoEdit::Pin(image)) = photo {
            lock.commit_builtin_pinned(
                &draft,
                changes.wallpaper.map(super::Wallpaper::background_filename),
                &image.0,
            )
        } else if selected {
            lock.commit_builtin(&draft, picture)
        } else {
            lock.commit(&draft, None, picture)
        }
    })?;
    let sync_apps = sync_apps || lock.current().changed_app_choices();
    let projection = if selected || first_desktop {
        super::projection::Projection::All
    } else {
        super::projection::Projection::Changes
    };
    Ok(saved(paths, lock, sync_apps.then_some(projection)))
}
