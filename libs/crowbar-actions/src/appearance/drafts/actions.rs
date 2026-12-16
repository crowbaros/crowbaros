// SPDX-License-Identifier: MIT

use super::{ColorChange, ColorReport, Draft, DraftInfo, PictureUse, open_draft, save_draft, storage};
use crate::{
    ActionError,
    appearance::{AppearancePaths, THEME_PAGE_LIMIT, themes},
};
use crowbar_theme::{Appearance, extract::Study, personalization::Accent};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThemeDraftsArgs {
    #[serde(default)]
    pub offset: usize,
    pub colors: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThemeCreateArgs {
    pub name: String,
    pub from: Option<String>,
    pub image: Option<PathBuf>,
    pub variant: Option<Appearance>,
    pub study: Option<Study>,
    pub accent: Option<Accent>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThemeEditArgs {
    pub id: String,
    pub expected_revision: u64,
    pub name: Option<String>,
    pub image: Option<PathBuf>,
    pub add: Option<PathBuf>,
    pub select: Option<usize>,
    pub remove: Option<usize>,
    pub color: Option<ColorChange>,
    pub variant: Option<Appearance>,
    pub study: Option<Study>,
    pub accent: Option<Accent>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThemeSaveArgs {
    pub id: String,
    pub expected_revision: u64,
    pub name: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct DraftPage {
    pub drafts: Vec<DraftInfo>,
    pub next_offset: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub colors: Option<ColorReport>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct SavedTheme {
    pub id: String,
    pub name: String,
}

/// Read a page of draft summaries without opening any artwork.
pub fn list(paths: &AppearancePaths, args: &ThemeDraftsArgs) -> Result<DraftPage, ActionError> {
    if let Some(id) = &args.colors {
        if args.offset != 0 {
            return Err(ActionError::invalid_input("Choose a draft or a page offset."));
        }
        let row = storage::summary(paths, id)?;
        return Ok(DraftPage {
            colors: Some(row.report()),
            drafts: vec![row.info],
            next_offset: None,
        });
    }
    let designs = storage::summaries(paths)?;
    let end = args.offset.saturating_add(THEME_PAGE_LIMIT);
    let next_offset = (end < designs.len()).then_some(end);
    let drafts = designs
        .into_iter()
        .skip(args.offset)
        .take(THEME_PAGE_LIMIT)
        .map(|row| row.info)
        .collect();
    Ok(DraftPage {
        drafts,
        next_offset,
        colors: None,
    })
}

fn reviewed(paths: &AppearancePaths, id: &str, expected_revision: u64) -> Result<Draft, ActionError> {
    let draft = open_draft(paths, id)?;
    if draft.revision() != expected_revision {
        return Err(ActionError::conflict(
            "This draft changed. Check the latest revision with theme drafts.",
        ));
    }
    Ok(draft)
}

fn finish(
    paths: &AppearancePaths,
    mut draft: Draft,
    variant: Option<Appearance>,
    study: Option<Study>,
    accent: Option<Accent>,
    color: Option<ColorChange>,
) -> Result<DraftInfo, ActionError> {
    draft.variant = variant.unwrap_or(draft.variant);
    draft.study = study.unwrap_or(draft.study);
    draft.accent = accent.unwrap_or(draft.accent);
    if let Some(edit) = color {
        draft.change_color(edit)?;
    }
    save_draft(paths, &draft)?
        .saved
        .map(|row| row.info)
        .ok_or_else(|| ActionError::internal("Missing draft identity."))
}

fn picture(draft: &mut Draft, path: &std::path::Path, usage: PictureUse) -> Result<(), ActionError> {
    if !path.is_absolute() {
        return Err(ActionError::invalid_input("Choose an absolute local image path."));
    }
    draft.picture(path, usage)
}

/// Start a private draft from a blank canvas, a catalog variant or one picture.
pub fn create(paths: &AppearancePaths, args: &ThemeCreateArgs) -> Result<DraftInfo, ActionError> {
    let mut draft = match (&args.from, &args.image) {
        (Some(_), Some(_)) => return Err(ActionError::invalid_input("Choose a theme or a picture to start from.")),
        (Some(id), None) => Draft::duplicate(paths, id)?,
        (None, _) => Draft::blank(),
    };
    if let Some(path) = &args.image {
        picture(&mut draft, path, PictureUse::Study)?;
    }
    draft.name.clone_from(&args.name);
    finish(paths, draft, args.variant, args.study, args.accent, None)
}

/// Edit only the requested parts of a reviewed draft.
pub fn edit(paths: &AppearancePaths, args: &ThemeEditArgs) -> Result<DraftInfo, ActionError> {
    let mut draft = reviewed(paths, &args.id, args.expected_revision)?;
    match (&args.image, &args.add, args.select, args.remove) {
        (Some(path), None, None, None) => picture(&mut draft, path, PictureUse::Study)?,
        (None, Some(path), None, None) => picture(&mut draft, path, PictureUse::Add)?,
        (None, None, Some(i), None) => draft.select(i)?,
        (None, None, None, Some(i)) => draft.remove(i)?,
        (None, None, None, None) => {
            if args.name.is_none()
                && args.variant.is_none()
                && args.study.is_none()
                && args.accent.is_none()
                && args.color.is_none()
            {
                return Err(ActionError::invalid_input("Choose something to edit."));
            }
        }
        _ => return Err(ActionError::invalid_input("Choose one picture operation per edit.")),
    }
    if let Some(name) = &args.name {
        draft.name.clone_from(name);
    }
    finish(paths, draft, args.variant, args.study, args.accent, args.color)
}

/// Add the exact reviewed draft to the personal catalog without activating it.
pub fn save(paths: &AppearancePaths, args: &ThemeSaveArgs) -> Result<SavedTheme, ActionError> {
    let draft = reviewed(paths, &args.id, args.expected_revision)?;
    add_to_catalog(paths, &draft, args.name.as_deref().unwrap_or(&draft.name))
}

/// Save the exact revision opened by the editor as a new theme, leaving working edits private.
pub fn save_as_theme(paths: &AppearancePaths, draft: &Draft, name: &str) -> Result<SavedTheme, ActionError> {
    let saved = draft
        .saved
        .as_deref()
        .ok_or_else(|| ActionError::invalid_input("Save the draft first."))?;
    let reviewed = storage::open_record(paths, saved.clone())?;
    add_to_catalog(paths, &reviewed, name)
}

fn add_to_catalog(paths: &AppearancePaths, draft: &Draft, name: &str) -> Result<SavedTheme, ActionError> {
    let slug = storage::name_id(name)?;
    if paths.theme_store().get_theme(&slug).is_some() {
        return Err(ActionError::conflict("Name already used."));
    }
    let mut pictures = draft.pictures.iter().collect::<Vec<_>>();
    if let Some(index) = draft.selected() {
        pictures[..=index].rotate_right(1);
    }
    let sources = pictures.iter().map(|p| p.saved_path()).collect::<Result<Vec<_>, _>>()?;
    let expected = draft
        .saved
        .as_ref()
        .ok_or_else(|| ActionError::internal("Missing draft identity."))?;
    let theme = themes::save_reviewed_design(paths, name, draft.colors(), draft.variant, &sources, |copies| {
        storage::check_current(paths, expected)?;
        if copies
            .iter()
            .map(|(_, digest)| *digest)
            .ne(pictures.iter().map(|p| p.preview().digest))
        {
            return Err(ActionError::conflict("A picture changed. Review the draft again."));
        }
        Ok(())
    })
    .map_err(|e| ActionError::new(e.kind(), e.to_string()))?;
    Ok(SavedTheme {
        id: theme.id,
        name: theme.name,
    })
}
