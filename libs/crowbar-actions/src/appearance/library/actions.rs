// SPDX-License-Identifier: MIT

use super::{
    ColorChange, ContrastReport, ImportReport, ImportSource, PictureUse, RoleColor, RoleColors, ThemeDeletion,
    WorkingTheme, credit, delete_theme, reset_theme, restore_theme,
    save::{read_theme, save_unless},
};
use crate::{
    ActionError,
    appearance::{AppearancePaths, ThemeEntry, ThemeMarks, revision},
};
use crowbar_theme::{
    Appearance, Theme,
    color::Rgb,
    editing::{ColorPlan, Role},
    extract::Study,
    store::LibraryTheme,
};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::PathBuf};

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
    pub appearance: Option<Appearance>,
    pub study: Option<Study>,
    pub accent: Option<Rgb>,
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

/// One theme of the library with every color and its contrast.
#[derive(Debug, Serialize, Deserialize)]
pub struct ThemeDetails {
    #[serde(flatten)]
    pub entry: ThemeEntry,
    pub author: String,
    pub credits: Option<String>,
    pub roles: BTreeMap<Role, RoleColor>,
    pub contrast: ContrastReport,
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
    let credits = credit(&theme);
    let colors = as_saved(&theme);
    Ok(ThemeDetails {
        entry: entry(paths, listed)?,
        author: theme.author,
        credits,
        roles: colors.roles(),
        contrast: colors.contrast(),
    })
}

fn derive(theme: &mut WorkingTheme, appearance: Option<Appearance>, study: Option<Study>, accent: Option<Rgb>) {
    if let Some(tone) = appearance {
        theme.set_tone(tone);
    }
    if let Some(study) = study {
        theme.restudy(study);
    }
    if let Some(accent) = accent {
        theme.choose_accent(accent);
    }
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
        (Some(id), None, None, None) => read_theme(paths, id)?.duplicate(),
        (None, Some(id), None, None) => read_theme(paths, id)?.counterpart(),
        (None, None, Some(path), None) => {
            let mut theme = WorkingTheme::blank();
            theme.picture(paths, path, PictureUse::Study)?;
            theme
        }
        (None, None, None, Some(source)) => {
            let read = source.read(paths, cancelled)?;
            let theme = read.theme.clone();
            import = Some(read);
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
    let saved = save_unless(paths, &theme, &stopped)?;
    ThemeReceipt::of(&saved, import.map(|import| import.report))
}

/// Change only the requested parts of a theme, in its place.
pub fn edit(paths: &AppearancePaths, args: &ThemeEditArgs) -> Result<ThemeReceipt, ActionError> {
    let mut theme = read_theme(paths, &args.id)?;
    if theme.version().as_ref() != Some(&args.expected_version) {
        return Err(ActionError::conflict(
            "This theme changed. Read its latest version with theme show.",
        ));
    }
    match (&args.image, &args.add, args.select, args.remove) {
        (Some(path), None, None, None) => theme.picture(paths, path, PictureUse::Study)?,
        (None, Some(path), None, None) => theme.picture(paths, path, PictureUse::Add)?,
        (None, None, Some(index), None) => theme.select(index)?,
        (None, None, None, Some(index)) => theme.remove(index)?,
        (None, None, None, None) => {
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
