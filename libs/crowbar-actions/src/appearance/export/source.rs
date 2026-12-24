// SPDX-License-Identifier: MIT

use super::{AppearancePaths, ExportSource};
use crate::{ActionError, appearance::library};
use crowbar_theme::{
    Theme, slugify,
    validation::{
        Attribution, BUNDLE_SCHEMA_VERSION, Exclusion, LabelIssue, PortableBundle, ResolvedBundle, ResolvedVariant,
        ValidationError, ValidationReport, public_label_issue, resolve_chain,
    },
};
use std::{collections::BTreeMap, path::Path};

impl ExportSource {
    pub(super) fn sources(&self) -> Vec<&Path> {
        match self {
            Self::Theme { .. } => Vec::new(),
            Self::Legacy { bundle, .. } => vec![bundle],
            Self::Bundle { bundle, parents, .. } => std::iter::once(bundle)
                .chain(parents)
                .map(std::path::PathBuf::as_path)
                .collect(),
        }
    }

    pub(super) fn prepare(&self, paths: &AppearancePaths) -> Result<PortableBundle, ActionError> {
        match self {
            Self::Theme {
                theme,
                expected_version,
                author,
                license,
            } => {
                let theme = paths
                    .theme_store()
                    .get_theme(theme)
                    .ok_or_else(|| ActionError::invalid_input("Theme not found."))?;
                if theme.version() != *expected_version {
                    return Err(ActionError::conflict(
                        "This theme changed. Open it again before exporting.",
                    ));
                }
                if let Some(error) = name_error(&theme.name) {
                    return Err(ActionError::invalid_input(error));
                }
                theme_copy(&theme, credit(author, license, None)?)
            }
            Self::Bundle {
                bundle,
                parents,
                include,
            } => {
                let family = resolve_chain(bundle, parents).map_err(invalid)?;
                if family.report.version.is_none() {
                    return Err(ActionError::invalid_input(
                        "A v1 theme needs public author and license details.",
                    ));
                }
                let permitted = include.iter().map(String::as_str).collect::<Vec<_>>();
                family.portable(&permitted).map_err(invalid)
            }
            Self::Legacy {
                bundle,
                author,
                license,
            } => {
                let mut family = resolve_chain(bundle, &[]).map_err(invalid)?;
                if family.report.version.is_some() {
                    return Err(ActionError::invalid_input(
                        "Keep the credits and license in the v2 manifest.",
                    ));
                }
                family.attribution = Attribution {
                    credits: family.attribution.credits,
                    ..credit(author, license, family.attribution.author.as_deref())?
                };
                family.report.version = Some("1.0.0".into());
                let variant = family
                    .variants
                    .get_mut(&family.report.default_variant)
                    .ok_or_else(|| ActionError::internal("Missing original tone."))?;
                let count = variant.wallpapers.len();
                variant.default_wallpaper = None;
                variant.wallpapers.clear();
                family.wallpapers.clear();
                let mut copy = family.portable(&[]).map_err(invalid)?;
                if count > 0 {
                    copy.choices[0].original = Some("background-1".into());
                }
                copy.excluded.extend((1..=count).map(|n| Exclusion {
                    item: format!("background-{n}"),
                    reason: "V1 artwork has no individual license".into(),
                }));
                Ok(copy)
            }
        }
    }
}

fn invalid(error: ValidationError) -> ActionError {
    ActionError::invalid_input(error.to_string())
}

/// Explain how to rename a theme before sharing it.
pub fn name_error(name: &str) -> Option<String> {
    Some(match public_label_issue(name)? {
        LabelIssue::Symbol(symbol) => format!("Remove “{symbol}” to export."),
        LabelIssue::Address => "Remove the address.".into(),
        LabelIssue::Text => "Use a plain name.".into(),
    })
}

/// Explain an invalid public credit before the person chooses a destination.
pub fn credit_error(author: &str) -> Option<&'static str> {
    if author.trim().is_empty() {
        Some("Enter a public credit.")
    } else if public_label_issue(author).is_some() {
        Some("Use a name without paths or addresses.")
    } else {
        None
    }
}

fn credit(author: &str, license: &str, original: Option<&str>) -> Result<Attribution, ActionError> {
    let original = original.filter(|name| !name.trim().is_empty());
    if original.is_some_and(|name| name != author) {
        return Err(ActionError::invalid_input("Keep the original v1 author credit."));
    }
    if let Some(error) = credit_error(author) {
        return Err(ActionError::invalid_input(error));
    }
    if !matches!(license, "CC0-1.0" | "CC-BY-4.0") {
        return Err(ActionError::invalid_input("Choose CC-BY-4.0 or CC0-1.0 for your work."));
    }
    Ok(Attribution {
        author: Some(original.unwrap_or_else(|| author.trim()).into()),
        credits: None,
        license: Some(license.into()),
    })
}

fn theme_copy(theme: &Theme, mut attribution: Attribution) -> Result<PortableBundle, ActionError> {
    attribution.credits = library::credit(theme);
    let tone = theme.appearance.as_str().to_owned();
    let variant = ResolvedVariant {
        appearance: theme.appearance,
        colors: theme.colors.clone(),
        wallpapers: Vec::new(),
        default_wallpaper: None,
    };
    let family = ResolvedBundle {
        report: ValidationReport {
            schema_version: BUNDLE_SCHEMA_VERSION,
            id: slugify(&theme.name),
            version: Some("1.0.0".into()),
            default_variant: tone.clone(),
            variants: vec![tone.clone()],
            extends: None,
            warnings: Vec::new(),
            export_restrictions: Vec::new(),
        },
        variants: BTreeMap::from([(tone, variant)]),
        wallpapers: BTreeMap::new(),
        attribution,
        name: theme.name.clone(),
        previews: Vec::new(),
        ancestors: Vec::new(),
    };
    let mut copy = family.portable(&[]).map_err(invalid)?;
    let count = theme.backgrounds.len();
    if count > 0 {
        copy.choices[0].original = Some("background-1".into());
    }
    copy.excluded.extend((1..=count).map(|number| Exclusion {
        item: format!("background-{number}"),
        reason: "Your theme's wallpapers stay private".into(),
    }));
    Ok(copy)
}
