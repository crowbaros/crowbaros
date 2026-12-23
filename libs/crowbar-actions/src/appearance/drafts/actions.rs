// SPDX-License-Identifier: MIT

use super::{
    ColorChange, ColorReport, ContrastReport, Draft, DraftInfo, DraftSummary, Picture, PictureUse, RoleColors,
    WallpaperStudy, open_draft, storage,
};
use crate::{
    ActionError,
    appearance::{AppearancePaths, SaveResult, THEME_PAGE_LIMIT, themes},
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
    #[serde(
        default,
        deserialize_with = "super::imports::source",
        skip_serializing_if = "Option::is_none"
    )]
    pub import: Option<super::ImportSource>,
    pub image: Option<PathBuf>,
    pub variant: Option<Appearance>,
    pub study: Option<Study>,
    pub accent: Option<Accent>,
    pub colors: Option<RoleColors>,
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
    pub colors: Option<RoleColors>,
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

/// A draft as it was just saved, with the contrast of its current tone.
#[derive(Debug, Serialize, Deserialize)]
pub struct DraftReceipt {
    #[serde(flatten)]
    pub info: DraftInfo,
    pub contrast: ContrastReport,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct SavedTheme {
    pub id: String,
    pub name: String,
}

impl DraftSummary {
    pub(in crate::appearance) fn palette_credit(&self) -> Option<&str> {
        self.info
            .import
            .as_ref()
            .map(|report| report.credits.as_str())
            .or_else(|| self.original.as_ref().and_then(|origin| origin.credit.as_deref()))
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
        .map(|row| DraftInfo {
            import: None,
            ..row.info
        })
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

fn choices(draft: &mut Draft, variant: Option<Appearance>, study: Option<Study>, accent: Option<Accent>) {
    draft.variant = variant.unwrap_or(draft.variant);
    draft.study = study.unwrap_or(draft.study);
    draft.accent = accent.unwrap_or(draft.accent);
}

fn finish(paths: &AppearancePaths, draft: &Draft, cancelled: &dyn Fn() -> bool) -> Result<DraftReceipt, ActionError> {
    let check = || {
        if cancelled() {
            Err(ActionError::conflict("Draft creation cancelled."))
        } else {
            Ok(())
        }
    };
    check()?;
    storage::save_before_publish(paths, draft, check)?
        .saved
        .map(|row| DraftReceipt {
            contrast: row.contrast(),
            info: row.info,
        })
        .ok_or_else(|| ActionError::internal("Missing draft identity."))
}

fn picture(draft: &mut Draft, path: &std::path::Path, usage: PictureUse) -> Result<(), ActionError> {
    if !path.is_absolute() {
        return Err(ActionError::invalid_input("Choose an absolute local image path."));
    }
    draft.picture(path, usage)
}

/// Start a private draft from a blank canvas, a catalog variant, a palette or one picture.
pub fn create(
    paths: &AppearancePaths,
    args: &ThemeCreateArgs,
    cancelled: &dyn Fn() -> bool,
) -> Result<DraftReceipt, ActionError> {
    storage::name_id(&args.name)?;
    let mut draft = match (&args.from, &args.image, &args.import) {
        (Some(id), None, None) => Draft::duplicate(paths, id)?,
        (None, None, Some(source)) => source.preview(cancelled)?,
        (None, _, None) => Draft::blank(),
        _ => return Err(ActionError::invalid_input("Choose just one theme, picture or palette.")),
    };
    if let Some(path) = &args.image {
        picture(&mut draft, path, PictureUse::Study)?;
    }
    draft.name.clone_from(&args.name);
    choices(&mut draft, args.variant, args.study, args.accent);
    if let Some(colors) = &args.colors {
        draft.set_colors(colors)?;
    }
    finish(paths, &draft, cancelled)
}

/// Edit only the requested parts of a reviewed draft.
pub fn edit(paths: &AppearancePaths, args: &ThemeEditArgs) -> Result<DraftReceipt, ActionError> {
    let mut draft = reviewed(paths, &args.id, args.expected_revision)?;
    if let Some(saved) = draft.saved() {
        saved.info.require_kept()?;
    }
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
                && args.colors.is_none()
            {
                return Err(ActionError::invalid_input("Choose something to edit."));
            }
        }
        _ => return Err(ActionError::invalid_input("Choose one picture operation per edit.")),
    }
    if let Some(name) = &args.name {
        draft.name.clone_from(name);
    }
    choices(&mut draft, args.variant, args.study, args.accent);
    match (args.color, &args.colors) {
        (Some(edit), None) => draft.change_color(edit)?,
        (None, Some(colors)) => draft.set_colors(colors)?,
        (None, None) => (),
        (Some(_), Some(_)) => {
            return Err(ActionError::invalid_input(
                "Choose one color operation per edit. Pass color or colors.",
            ));
        }
    }
    if let Some(make) = args.generate {
        make.apply(&mut draft)?;
    }
    finish(paths, &draft, &|| false)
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

pub(in crate::appearance) fn add_to_catalog(
    paths: &AppearancePaths,
    draft: &Draft,
    name: &str,
    apply_at: Option<u64>,
) -> Result<(SavedTheme, Option<SaveResult>), ActionError> {
    let expected = draft
        .saved()
        .ok_or_else(|| ActionError::internal("Missing draft identity."))?;
    expected.info.require_kept()?;
    let slug = storage::name_id(name)?;
    if paths.theme_store().get_theme(&slug).is_some() {
        return Err(ActionError::conflict("Name already used."));
    }
    let mut pictures = draft.pictures.iter().collect::<Vec<_>>();
    if let Some(index) = draft.selected() {
        pictures[..=index].rotate_right(1);
    }
    let sources = pictures.iter().map(|p| p.saved_path()).collect::<Result<Vec<_>, _>>()?;
    let design = themes::PersonalDesign::prepare(
        paths,
        name,
        draft.colors(),
        draft.variant,
        &sources,
        expected.palette_credit(),
        apply_at.is_some(),
    )
    .map_err(|e| ActionError::new(e.kind(), e.to_string()))?;
    let (theme, applied) = design
        .commit(paths, apply_at, |copies| {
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
    Ok((
        SavedTheme {
            id: theme.id,
            name: theme.name,
        },
        applied,
    ))
}
