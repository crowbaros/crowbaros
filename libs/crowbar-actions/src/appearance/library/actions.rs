// SPDX-License-Identifier: MIT

use super::{
    ColorChange, ContrastReport, ImportReport, ImportSource, Imported, Picture, PictureUse, RoleColor, RoleColors,
    WallpaperStudy, WorkingTheme, credit, delete_theme, open_theme, reset_theme, restore_theme, save::save_unless,
};
use crate::{
    ActionError,
    appearance::{AppReport, AppearancePaths, ThemeEntry, ThemeMarks, pictures::read_background, revision},
};
use crowbar_theme::{
    Appearance, Theme,
    artwork::{self, Composition, Generator, Level, Recipe, Settings},
    color::Rgb,
    editing::{ColorPlan, Role},
    extract::Study,
    store::LibraryTheme,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThemeIdArgs {
    pub id: String,
}

/// A theme and the version the caller read, so a theme changed since is left alone.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThemeVersionArgs {
    pub id: String,
    pub expected_version: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThemeCreateArgs {
    pub name: String,
    pub from: Option<String>,
    pub counterpart: Option<String>,
    #[serde(
        default,
        deserialize_with = "super::imports::source",
        skip_serializing_if = "Option::is_none"
    )]
    pub import: Option<ImportSource>,
    pub image: Option<PathBuf>,
    pub appearance: Option<Appearance>,
    pub study: Option<Study>,
    pub accent: Option<Rgb>,
    pub colors: Option<RoleColors>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThemeEditArgs {
    pub id: String,
    pub expected_version: String,
    pub name: Option<String>,
    pub image: Option<PathBuf>,
    pub add: Option<PathBuf>,
    pub select: Option<usize>,
    pub remove: Option<usize>,
    pub color: Option<ColorChange>,
    pub colors: Option<RoleColors>,
    #[serde(default, deserialize_with = "generation", skip_serializing_if = "Option::is_none")]
    pub generate: Option<GenerateArgs>,
    pub appearance: Option<Appearance>,
    pub study: Option<Study>,
    pub accent: Option<Rgb>,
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
    fn apply(self, paths: &AppearancePaths, theme: &mut WorkingTheme) -> Result<(), ActionError> {
        if self.recolor && self.replace.is_none() {
            return Err(ActionError::invalid_input("Choose a generated wallpaper to recolor."));
        }
        let current = self
            .replace
            .map(|i| {
                theme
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
            .unwrap_or_else(|| Recipe::new(settings, &theme.colors()));
        recipe.settings = settings;
        let study = WallpaperStudy::render(recipe, &|| false)?;
        theme.use_wallpaper(paths, &study, self.replace)
    }
}

/// A theme as it was just saved, with the contrast of its colors.
#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub struct ThemeReceipt {
    pub id: String,
    pub name: String,
    pub appearance: Appearance,
    pub version: String,
    pub backgrounds: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub import: Option<ImportReport>,
    pub contrast: ContrastReport,
}

impl ThemeReceipt {
    pub(super) fn of(saved: &WorkingTheme, import: Option<ImportReport>) -> Result<Self, ActionError> {
        let theme = saved
            .saved
            .as_ref()
            .ok_or_else(|| ActionError::internal("Missing saved theme."))?;
        Ok(Self {
            id: theme.id.clone(),
            name: theme.name.clone(),
            appearance: theme.appearance,
            version: theme.version(),
            backgrounds: theme.backgrounds.clone(),
            import,
            contrast: as_saved(theme).contrast(),
        })
    }
}

/// One theme of the library with every color, its contrast and the recipes of its generated wallpapers.
#[derive(Debug, Serialize, Deserialize)]
pub struct ThemeDetails {
    #[serde(flatten)]
    pub entry: ThemeEntry,
    pub author: String,
    pub credits: Option<String>,
    pub roles: BTreeMap<Role, RoleColor>,
    pub contrast: ContrastReport,
    /// By background filename. The other backgrounds are pictures.
    pub recipes: BTreeMap<String, Recipe>,
}

/// What `theme delete` did.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThemeDeletion {
    pub id: String,
    /// A shipped or installed theme is hidden and can be restored.
    pub hidden: bool,
    /// The theme the desktop moved to, if it showed the deleted one.
    pub desktop_theme: Option<String>,
    /// The application settings that moved with the desktop.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub applications: Option<AppReport>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

fn as_saved(theme: &Theme) -> WorkingTheme {
    WorkingTheme::from_palette(theme.name.clone(), theme.appearance, theme.colors.clone(), None)
}

fn entry(paths: &AppearancePaths, listed: LibraryTheme) -> Result<ThemeEntry, ActionError> {
    let store = paths.theme_store();
    let saved = store.display_appearance().map_err(revision::store_error)?;
    Ok(ThemeMarks::read(&store, &saved).entry(listed))
}

/// Read one theme, even a deleted one, without decoding its pictures.
pub fn show(paths: &AppearancePaths, args: &ThemeIdArgs) -> Result<ThemeDetails, ActionError> {
    let store = paths.theme_store();
    let listed = store
        .library_theme(&args.id)
        .ok_or_else(|| ActionError::invalid_input("Theme not found."))?;
    let theme = listed.theme.clone();
    let mut recipes = BTreeMap::new();
    for name in theme
        .backgrounds
        .iter()
        .filter(|name| artwork::is_recipe(Path::new(name)))
    {
        let recipe = store
            .resolve_background_path(&theme, Some(name))
            .and_then(|path| read_background(&path).ok())
            .and_then(|bytes| Recipe::decode(&bytes).ok())
            .ok_or_else(|| ActionError::corrupt_state(format!("The wallpaper {name} cannot be read.")))?;
        recipes.insert(name.clone(), recipe);
    }
    let credits = credit(&theme);
    let colors = as_saved(&theme);
    Ok(ThemeDetails {
        entry: entry(paths, listed)?,
        author: theme.author,
        credits,
        roles: colors.roles(),
        contrast: colors.contrast(),
        recipes,
    })
}

fn derive(theme: &mut WorkingTheme, appearance: Option<Appearance>, study: Option<Study>, accent: Option<Rgb>) {
    if study.is_some() || accent.is_some() {
        theme.start = None;
    }
    theme.appearance = appearance.unwrap_or(theme.appearance);
    theme.study = study.unwrap_or(theme.study);
    theme.accent = accent.unwrap_or(theme.accent);
}

/// Save a new theme from a blank canvas, another theme, a palette or one picture.
pub fn create(
    paths: &AppearancePaths,
    args: &ThemeCreateArgs,
    cancelled: &dyn Fn() -> bool,
) -> Result<ThemeReceipt, ActionError> {
    let stopped = || {
        if cancelled() {
            Err(ActionError::conflict("Theme creation cancelled. Nothing was saved."))
        } else {
            Ok(())
        }
    };
    super::check_name(&args.name)?;
    let mut import = None;
    let mut theme = match (&args.from, &args.counterpart, &args.image, &args.import) {
        (None, None, None, None) => WorkingTheme::blank(),
        (Some(id), None, None, None) => open_theme(paths, id)?.duplicate(),
        (None, Some(id), None, None) => open_theme(paths, id)?.counterpart(),
        (None, None, Some(path), None) => {
            let mut theme = WorkingTheme::blank();
            theme.picture(paths, path, PictureUse::Study)?;
            theme
        }
        (None, None, None, Some(source)) => {
            let Imported { theme, report } = source.read(cancelled)?;
            import = Some(report);
            theme
        }
        _ => return Err(ActionError::invalid_input("Choose just one theme, picture or palette.")),
    };
    theme.name.clone_from(&args.name);
    derive(&mut theme, args.appearance, args.study, args.accent);
    if let Some(colors) = &args.colors {
        theme.set_colors(colors);
    }
    stopped()?;
    ThemeReceipt::of(&save_unless(paths, &theme, &stopped)?, import)
}

/// Change only the requested parts of a theme, in its place.
pub fn edit(paths: &AppearancePaths, args: &ThemeEditArgs) -> Result<ThemeReceipt, ActionError> {
    let mut theme = open_theme(paths, &args.id)?;
    if theme.version().as_ref() != Some(&args.expected_version) {
        return Err(ActionError::conflict(
            "This theme changed. Read its latest version with theme show.",
        ));
    }
    match (&args.image, &args.add, args.select, args.remove, args.generate) {
        (Some(path), None, None, None, None) => theme.picture(paths, path, PictureUse::Study)?,
        (None, Some(path), None, None, None) => theme.picture(paths, path, PictureUse::Add)?,
        (None, None, Some(index), None, None) => theme.select(index)?,
        (None, None, None, Some(index), None) => theme.remove(index)?,
        (None, None, None, None, Some(_)) => (),
        (None, None, None, None, None) => {
            if args.name.is_none()
                && args.appearance.is_none()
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
        theme.name.clone_from(name);
    }
    derive(&mut theme, args.appearance, args.study, args.accent);
    match (args.color, &args.colors) {
        (Some(ColorChange::Relink { role }), None) if ColorPlan::default().follows(role).is_none() => {
            return Err(ActionError::invalid_input(format!(
                "{role} follows no other color. Set it instead."
            )));
        }
        (Some(change), None) => theme.change_color(change)?,
        (None, Some(colors)) => theme.set_colors(colors),
        (None, None) => (),
        (Some(_), Some(_)) => {
            return Err(ActionError::invalid_input(
                "Choose one color operation per edit. Pass color or colors.",
            ));
        }
    }
    if let Some(make) = args.generate {
        make.apply(paths, &mut theme)?;
    }
    ThemeReceipt::of(&save_unless(paths, &theme, &|| Ok(()))?, None)
}

pub fn reset(paths: &AppearancePaths, args: &ThemeVersionArgs) -> Result<ThemeEntry, ActionError> {
    entry(paths, reset_theme(paths, &args.id, &args.expected_version)?)
}

pub fn delete(paths: &AppearancePaths, args: &ThemeVersionArgs) -> Result<ThemeDeletion, ActionError> {
    delete_theme(paths, &args.id, &args.expected_version)
}

pub fn restore(paths: &AppearancePaths, args: &ThemeIdArgs) -> Result<ThemeEntry, ActionError> {
    entry(paths, restore_theme(paths, &args.id)?)
}
