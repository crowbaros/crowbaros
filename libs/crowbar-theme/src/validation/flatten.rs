// SPDX-License-Identifier: MIT

use super::{Attribution, BUNDLE_SCHEMA_VERSION, MAX_ITEMS, ResolvedBundle, Result, ValidationError};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

/// A private v2 draft and the referenced files to put under wallpapers/.
pub struct FlattenedBundle<'a> {
    pub manifest: Value,
    pub wallpapers: BTreeMap<String, &'a [u8]>,
}

impl ResolvedBundle {
    /// Inline the resolved variants and include only selected, explicitly cleared wallpaper IDs
    /// with attribution and terms. The caller must review design rights before publication.
    pub fn flatten(&self, permitted_wallpapers: &[&str]) -> Result<FlattenedBundle<'_>> {
        let version = self
            .report
            .version
            .as_ref()
            .ok_or_else(|| ValidationError::invalid("version", "a v1 import needs a new release before export"))?;
        let mut manifest = self.draft_attribution()?;
        manifest["schema_version"] = json!(BUNDLE_SCHEMA_VERSION);
        manifest["id"] = json!(self.report.id);
        manifest["name"] = json!(self.name);
        manifest["version"] = json!(version);
        manifest["default_variant"] = json!(self.report.default_variant);
        let mut variants = self.variants.clone();
        let mut selected = BTreeSet::<&String>::new();
        for variant in variants.values_mut() {
            variant.wallpapers.retain(|id| {
                permitted_wallpapers.contains(&id.as_str())
                    && self.wallpapers.get(id).is_some_and(|art| art.attribution.complete())
            });
            variant.default_wallpaper = variant
                .default_wallpaper
                .take()
                .filter(|id| variant.wallpapers.contains(id));
            selected.extend(&variant.wallpapers);
        }
        if selected.len() > MAX_ITEMS {
            return Err(ValidationError::invalid(
                "wallpapers",
                "a standalone bundle holds at most 16 wallpapers",
            ));
        }
        let mut wallpapers = BTreeMap::new();
        for id in selected {
            super::json::check_slug(id, "wallpapers")?;
            let art = &self.wallpapers[id];
            let ext = Path::new(&art.file)
                .extension()
                .and_then(|ext| ext.to_str())
                .ok_or_else(|| ValidationError::invalid("wallpapers", "missing file extension"))?;
            let file = format!("{id}.{ext}");
            let mut entry = json!(art.attribution);
            entry["file"] = json!(file);
            manifest["wallpapers"][id] = entry;
            wallpapers.insert(file, art.bytes.as_slice());
        }
        manifest["variants"] = json!(variants);
        Ok(FlattenedBundle { manifest, wallpapers })
    }

    fn draft_attribution(&self) -> Result<Value> {
        let mut metadata = json!(self.attribution);
        let mut credits = self.attribution.credits.iter().cloned().collect::<Vec<_>>();
        for (pin, source) in &self.ancestors {
            if (!source.complete() || !self.attribution.complete() || source.license != self.attribution.license)
                && let Some(fields) = metadata.as_object_mut()
            {
                fields.remove("license");
            }
            let details = [&source.author, &source.license]
                .into_iter()
                .flatten()
                .map(String::as_str)
                .collect::<Vec<_>>();
            if !details.is_empty() {
                credits.push(format!("{pin} — {}", details.join(", ")));
                credits.extend(source.credits.iter().cloned());
            } else if let Some(text) = &source.credits {
                credits.push(format!("{pin} — {text}"));
            }
        }
        if !credits.is_empty() {
            let text = credits.join(" · ");
            if text.chars().count() > crate::MAX_CREDITS {
                return Err(ValidationError::invalid(
                    "credits",
                    "combined credits exceed the 256 character limit",
                ));
            }
            metadata["credits"] = json!(text);
        }
        Ok(metadata)
    }
}

impl Attribution {
    pub(super) fn complete(&self) -> bool {
        self.license.is_some() && (self.author.is_some() || self.credits.is_some())
    }
}
