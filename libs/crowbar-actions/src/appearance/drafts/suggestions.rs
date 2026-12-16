// SPDX-License-Identifier: MIT

use super::{Draft, storage};
use crate::{
    ActionError,
    appearance::{AppearancePaths, FontChoices, revision},
};
use crowbar_theme::{
    Appearance, Theme,
    color::Rgb,
    editing::{Role, Warmth, differences},
    personalization::Accents,
    preferences::AppearancePreferences,
    slugify, validate_slug,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThemeSuggestArgs {
    #[serde(
        default,
        deserialize_with = "crate::settings_store::deserialize_some",
        skip_serializing_if = "Option::is_none"
    )]
    pub from: Option<String>,
    #[serde(
        default,
        deserialize_with = "crate::settings_store::deserialize_some",
        skip_serializing_if = "Option::is_none"
    )]
    pub cancel: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(untagged)]
pub enum SuggestionResult {
    Prepared(Box<Suggestions>),
    Canceled { request: String, dismissed: usize },
}

impl ThemeSuggestArgs {
    pub fn run(self, paths: &AppearancePaths) -> Result<SuggestionResult, ActionError> {
        match (self.from, self.cancel) {
            (from, None) => Ok(SuggestionResult::Prepared(Box::new(suggest(paths, from.as_deref())?))),
            (None, Some(request)) => Ok(SuggestionResult::Canceled {
                dismissed: super::cancel_suggestions(paths, &request)?,
                request,
            }),
            (Some(_), Some(_)) => Err(ActionError::invalid_input("Choose a theme or cancel one request.")),
        }
    }
}

/// A private, editable alternative and the source and proposed colors of each changed role.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Suggestion {
    pub id: String,
    pub name: String,
    pub revision: u64,
    pub changes: BTreeMap<Role, [Rgb; 2]>,
}

/// A comparison at one desktop revision, before masking by Studio Mode or high contrast.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Suggestions {
    pub request: String,
    pub from: String,
    pub variant: Appearance,
    pub appearance_revision: u64,
    pub typography: FontChoices,
    pub locked_accent: Option<Rgb>,
    pub wallpaper_pinned: bool,
    pub studio: bool,
    pub high_contrast: bool,
    pub choices: [Suggestion; 3],
}

fn names(theme: &Theme, taken: &BTreeSet<String>) -> Result<[String; 3], ActionError> {
    let base = theme.name.trim();
    let base = base[..base.floor_char_boundary(42)].trim_end();
    let base = if storage::name_id(base).is_ok() {
        base
    } else {
        &theme.id[..theme.id.len().min(42)]
    };
    for suffix in 1..=taken.len() + 1 {
        let names = Warmth::ALL.map(|style| {
            let name = format!("{base} {}", style.label());
            if suffix == 1 { name } else { format!("{name} {suffix}") }
        });
        if names.iter().all(|s| !taken.contains(&slugify(s))) {
            for name in &names {
                storage::name_id(name)?;
            }
            return Ok(names);
        }
    }
    Err(ActionError::conflict("Choose another starting theme."))
}

/// Prepare three private drafts without opening pictures, starting a trial or saving appearance.
pub fn suggest(paths: &AppearancePaths, from: Option<&str>) -> Result<Suggestions, ActionError> {
    if from.is_some_and(|id| validate_slug(id).is_err()) {
        return Err(ActionError::invalid_input("Choose a theme ID."));
    }
    let lock = revision::lock(paths)?;
    let saved = lock.current();
    let id = from.unwrap_or_else(|| saved.theme_id());
    let catalog = paths.theme_store().list_themes();
    let source = catalog
        .iter()
        .find(|theme| theme.id == id)
        .ok_or_else(|| ActionError::unavailable("Choose a theme in the library."))?;
    if from.is_none() && !saved.matches_theme(source) {
        return Err(ActionError::conflict(
            "The current theme changed in the library. Choose a theme by ID.",
        ));
    }
    let mut taken = catalog.iter().map(|t| t.id.clone()).collect::<BTreeSet<_>>();
    for row in storage::summaries(paths)? {
        taken.insert(row.info.id);
        taken.insert(slugify(&row.info.name));
    }
    let names = names(source, &taken)?;
    let credit = source
        .palette_credit()
        .map_err(|e| ActionError::internal(e.to_string()))?;
    let variant = source.appearance;
    let accents = saved.personalization().accents(source);
    let underlying = Accents {
        locked: None,
        ..accents
    }
    .colors(&source.colors, false);
    let display = |colors: &crowbar_theme::ThemeColors| {
        AppearancePreferences::default()
            .display_colors(
                variant,
                colors,
                Accents {
                    adjustment: None,
                    ..accents
                }
                .into(),
            )
            .colors
    };
    let baseline = display(&underlying);
    let drafts = std::array::from_fn(|i| {
        let colors = Warmth::ALL[i].colors(variant, &underlying, accents.locked.is_some());
        Draft::from_palette(names[i].clone(), variant, colors, credit.clone())
    });
    let (request, info) = storage::publish(paths, &drafts)?;
    let choices = std::array::from_fn(|i| {
        let colors = display(&drafts[i].colors());
        let changes = differences(&baseline, &colors)
            .map(|d| (d.role, [Rgb::from_color(d.a), Rgb::from_color(d.b)]))
            .collect();
        Suggestion {
            id: info[i].id.clone(),
            name: info[i].name.clone(),
            revision: info[i].revision,
            changes,
        }
    });
    Ok(Suggestions {
        request,
        from: source.id.clone(),
        variant,
        appearance_revision: saved.revision(),
        typography: saved.typography().into(),
        locked_accent: accents.locked,
        wallpaper_pinned: saved.wallpaper_pinned(),
        studio: saved.preferences().studio,
        high_contrast: saved.preferences().high_contrast,
        choices,
    })
}
