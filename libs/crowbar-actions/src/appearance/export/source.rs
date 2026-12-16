// SPDX-License-Identifier: MIT

use super::{AppearancePaths, DraftSummary, ExportSource};
use crate::{ActionError, appearance::drafts};
use crowbar_theme::{
    Appearance, artwork, slugify,
    validation::{
        Artwork, Attribution, BUNDLE_SCHEMA_VERSION, Exclusion, LabelIssue, PortableBundle, ResolvedBundle,
        ResolvedVariant, ValidationError, ValidationReport, public_label_issue, resolve_chain,
    },
};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, path::Path};

impl ExportSource {
    pub(super) fn sources(&self) -> Vec<&Path> {
        match self {
            Self::Draft { .. } => Vec::new(),
            Self::Legacy { bundle, .. } => vec![bundle],
            Self::Bundle { bundle, parents, .. } => std::iter::once(bundle)
                .chain(parents)
                .map(std::path::PathBuf::as_path)
                .collect(),
        }
    }

    pub(super) fn prepare(
        &self,
        paths: &AppearancePaths,
        opened: Option<&DraftSummary>,
        digest: &mut Sha256,
    ) -> Result<PortableBundle, ActionError> {
        match self {
            Self::Draft {
                draft,
                expected_revision,
                author,
                license,
                include_generated,
            } => {
                let saved = drafts::summary(paths, draft)?;
                if saved.info.revision != *expected_revision || opened.is_some_and(|expected| expected != &saved) {
                    return Err(ActionError::conflict("This draft changed. Reopen it before exporting."));
                }
                saved.info.require_kept()?;
                if let Some(error) = name_error(&saved.info.name) {
                    return Err(ActionError::invalid_input(error));
                }
                digest.update(saved.review(saved.info.variant)?.fingerprint);
                draft_copy(paths, &saved, credit(author, license, None)?, *include_generated)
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

/// Explain how to rename a saved draft before sharing it.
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

fn draft_copy(
    paths: &AppearancePaths,
    row: &DraftSummary,
    mut attribution: Attribution,
    include: bool,
) -> Result<PortableBundle, ActionError> {
    let mut order = Vec::new();
    let mut wallpapers = BTreeMap::new();
    let mut excluded = Vec::new();
    let mut original = None;
    for (i, recipe) in row.recipes(paths)?.into_iter().enumerate() {
        let style = recipe.as_ref().map_or("Photo", |r| r.settings.generator.label());
        let id = format!("{}-{}", style.to_ascii_lowercase(), i + 1);
        if row.info.selected == Some(i) {
            original = Some(id.clone());
        }
        if let Some(recipe) = recipe {
            if !row.generated_here(i) {
                excluded.push(Exclusion {
                    item: id,
                    reason: "Copied recipe without a license".into(),
                });
                continue;
            }
            order.push(id.clone());
            wallpapers.insert(
                id.clone(),
                Artwork {
                    file: format!("{id}.{}", artwork::EXTENSION),
                    attribution: attribution.clone(),
                    bytes: recipe.encode().map_err(ActionError::internal)?,
                },
            );
        } else {
            excluded.push(Exclusion {
                item: id,
                reason: "Private picture".into(),
            });
        }
    }
    let first = original
        .as_ref()
        .filter(|id| order.contains(id))
        .or_else(|| order.first())
        .cloned();
    let variants: BTreeMap<_, _> = Appearance::ALL
        .into_iter()
        .map(|tone| {
            (
                tone.as_str().to_owned(),
                ResolvedVariant {
                    appearance: tone,
                    colors: row.colors_for(tone),
                    wallpapers: order.clone(),
                    default_wallpaper: first.clone(),
                },
            )
        })
        .collect();
    attribution.credits = row.palette_credit().map(str::to_owned);
    let family = ResolvedBundle {
        report: ValidationReport {
            schema_version: BUNDLE_SCHEMA_VERSION,
            id: slugify(&row.info.name),
            version: Some("1.0.0".into()),
            default_variant: row.info.variant.as_str().into(),
            variants: variants.keys().cloned().collect(),
            extends: None,
            warnings: Vec::new(),
            export_restrictions: Vec::new(),
        },
        variants,
        wallpapers,
        attribution,
        name: row.info.name.clone(),
        previews: Vec::new(),
        ancestors: Vec::new(),
    };
    let allowed = if include {
        order.iter().map(String::as_str).collect()
    } else {
        Vec::new()
    };
    let mut copy = family.portable(&allowed).map_err(invalid)?;
    for choice in &mut copy.choices {
        choice.original.clone_from(&original);
    }
    copy.excluded.extend(excluded);
    Ok(copy)
}
