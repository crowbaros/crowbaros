// SPDX-License-Identifier: MIT

use super::{
    ColorChange, ColorReport, Draft, DraftInfo, DraftSummary, Picture, PictureUse, WallpaperStudy, open_draft,
    save_draft, storage,
};
use crate::{
    ActionError,
    appearance::{AppearancePaths, SaveResult, THEME_PAGE_LIMIT, ThemeApplied, current_trial, themes},
};
use crowbar_theme::{
    Appearance,
    artwork::{Composition, Generator, Level, Recipe, Settings},
    extract::Study,
    personalization::Accent,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::path::PathBuf;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThemeDraftsArgs {
    #[serde(default)]
    pub offset: usize,
    pub colors: Option<String>,
    pub wallpapers: Option<String>,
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
    #[serde(default, deserialize_with = "generation", skip_serializing_if = "Option::is_none")]
    pub generate: Option<GenerateArgs>,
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

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GenerateArgs {
    pub generator: Generator,
    pub seed: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub composition: Option<Composition>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub contrast: Option<Level>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub complexity: Option<Level>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub replace: Option<usize>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub recolor: bool,
}

fn generation<'de, D: serde::Deserializer<'de>>(decoder: D) -> Result<Option<GenerateArgs>, D::Error> {
    let fields = Map::<String, Value>::deserialize(decoder)?;
    if fields
        .values()
        .any(|v| matches!(v, Value::Null | Value::Array(_) | Value::Object(_)))
    {
        return Err(serde::de::Error::custom(
            "Use a name, number or boolean for each wallpaper setting.",
        ));
    }
    if fields.contains_key("recolor") && !fields.contains_key("replace") {
        return Err(serde::de::Error::custom("Choose a generated wallpaper to recolor."));
    }
    GenerateArgs::deserialize(Value::Object(fields))
        .map(Some)
        .map_err(serde::de::Error::custom)
}

impl GenerateArgs {
    fn apply(self, draft: &mut Draft) -> Result<(), ActionError> {
        if self.recolor && self.replace.is_none() {
            return Err(ActionError::invalid_input("Choose a generated wallpaper to recolor."));
        }
        let current = self
            .replace
            .map(|i| {
                draft
                    .pictures()
                    .get(i)
                    .and_then(Picture::recipe)
                    .ok_or_else(|| ActionError::invalid_input("Choose a generated wallpaper to update."))
            })
            .transpose()?;
        let base = current.map_or_else(Settings::default, |r| r.settings);
        let settings = Settings {
            generator: self.generator,
            seed: self.seed,
            composition: self.composition.unwrap_or(base.composition),
            contrast: self.contrast.unwrap_or(base.contrast),
            complexity: self.complexity.unwrap_or(base.complexity),
        };
        let mut recipe = current
            .filter(|_| !self.recolor)
            .unwrap_or_else(|| Recipe::new(settings, &draft.colors()));
        recipe.settings = settings;
        let study = WallpaperStudy::render(recipe, &|| false)?;
        draft.use_wallpaper(&study, self.replace)
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub struct DraftPage {
    pub drafts: Vec<DraftInfo>,
    pub next_offset: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub colors: Option<ColorReport>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wallpapers: Option<Vec<Option<Recipe>>>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct SavedTheme {
    pub id: String,
    pub name: String,
}

impl DraftSummary {
    pub(in crate::appearance) fn palette_credit(&self) -> Option<&str> {
        self.original.as_ref().and_then(|origin| origin.credit.as_deref())
    }

    pub(in crate::appearance) fn generated_here(&self, index: usize) -> bool {
        self.assets.get(index).is_some_and(|asset| asset.generated_here)
    }

    pub(in crate::appearance) fn recipes(&self, paths: &AppearancePaths) -> Result<Vec<Option<Recipe>>, ActionError> {
        let dir = storage::directory(paths)?.join(&self.info.id);
        let recipes = self
            .assets
            .iter()
            .enumerate()
            .map(|(i, asset)| asset.recipe(&dir, i))
            .collect();
        storage::check_current(paths, self)?;
        recipes
    }
}

/// List summaries or inspect one saved draft. Only a wallpaper report reads recipe files.
pub fn list(paths: &AppearancePaths, args: &ThemeDraftsArgs) -> Result<DraftPage, ActionError> {
    if let Some(id) = args.colors.as_ref().or(args.wallpapers.as_ref()) {
        if args.offset != 0 || args.colors.is_some() && args.wallpapers.is_some() {
            return Err(ActionError::invalid_input(
                "Choose colors, wallpapers or a page offset.",
            ));
        }
        let row = storage::summary(paths, id)?;
        let wallpapers = if args.wallpapers.is_some() {
            Some(row.recipes(paths)?)
        } else {
            None
        };
        return Ok(DraftPage {
            colors: args.colors.as_ref().map(|_| row.report()),
            wallpapers,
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
        wallpapers: None,
    })
}

pub(in crate::appearance) fn reviewed(
    paths: &AppearancePaths,
    id: &str,
    expected_revision: u64,
) -> Result<Draft, ActionError> {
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
    generate: Option<GenerateArgs>,
) -> Result<DraftInfo, ActionError> {
    draft.variant = variant.unwrap_or(draft.variant);
    draft.study = study.unwrap_or(draft.study);
    draft.accent = accent.unwrap_or(draft.accent);
    if let Some(edit) = color {
        draft.change_color(edit)?;
    }
    if let Some(make) = generate {
        make.apply(&mut draft)?;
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
    finish(paths, draft, args.variant, args.study, args.accent, None, None)
}

/// Edit only the requested parts of a reviewed draft.
pub fn edit(paths: &AppearancePaths, args: &ThemeEditArgs) -> Result<DraftInfo, ActionError> {
    let mut draft = reviewed(paths, &args.id, args.expected_revision)?;
    match (&args.image, &args.add, args.select, args.remove, args.generate) {
        (Some(path), None, None, None, None) => picture(&mut draft, path, PictureUse::Study)?,
        (None, Some(path), None, None, None) => picture(&mut draft, path, PictureUse::Add)?,
        (None, None, Some(i), None, None) => draft.select(i)?,
        (None, None, None, Some(i), None) => draft.remove(i)?,
        (None, None, None, None, Some(_)) => (),
        (None, None, None, None, None) => {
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
    finish(
        paths,
        draft,
        args.variant,
        args.study,
        args.accent,
        args.color,
        args.generate,
    )
}

/// Add the exact reviewed draft to the personal catalog without activating it.
pub fn save(paths: &AppearancePaths, args: &ThemeSaveArgs) -> Result<SavedTheme, ActionError> {
    let draft = reviewed(paths, &args.id, args.expected_revision)?;
    add_to_catalog(paths, &draft, args.name.as_deref().unwrap_or(&draft.name), None).map(|r| r.0)
}

/// Save the exact revision opened by the editor as a new theme, leaving working edits private.
pub fn save_as_theme(paths: &AppearancePaths, draft: &Draft, name: &str) -> Result<SavedTheme, ActionError> {
    let saved = draft
        .saved
        .as_deref()
        .ok_or_else(|| ActionError::invalid_input("Save the draft first."))?;
    let reviewed = storage::open_record(paths, saved.clone())?;
    add_to_catalog(paths, &reviewed, name, None).map(|r| r.0)
}

/// Add this exact saved design to the library and select it in one appearance revision.
pub fn apply_saved(
    paths: &AppearancePaths,
    draft: &Draft,
    expected_appearance: u64,
) -> Result<ThemeApplied, ActionError> {
    if !draft.unchanged() {
        return Err(ActionError::invalid_input(
            "Save your changes before applying this draft.",
        ));
    }
    if current_trial(paths)?.is_some() {
        return Err(ActionError::conflict(
            "End the desktop preview before applying a draft.",
        ));
    }
    let (_, applied) = add_to_catalog(paths, draft, &draft.name, Some(expected_appearance))?;
    applied
        .ok_or_else(|| ActionError::internal("Missing appearance receipt."))?
        .into_applied()
}

fn add_to_catalog(
    paths: &AppearancePaths,
    draft: &Draft,
    name: &str,
    apply_at: Option<u64>,
) -> Result<(SavedTheme, Option<SaveResult>), ActionError> {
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
    let (theme, applied) = themes::save_reviewed_design(
        paths,
        name,
        draft,
        &sources,
        expected.palette_credit(),
        apply_at,
        |copies| {
            storage::check_current(paths, expected)?;
            if copies
                .iter()
                .map(|(_, digest)| *digest)
                .ne(pictures.iter().map(|p| p.preview().digest))
            {
                return Err(ActionError::conflict("A picture changed. Review the draft again."));
            }
            Ok(())
        },
    )
    .map_err(|e| ActionError::new(e.kind(), e.to_string()))?;
    Ok((
        SavedTheme {
            id: theme.id,
            name: theme.name,
        },
        applied,
    ))
}
