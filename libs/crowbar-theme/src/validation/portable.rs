// SPDX-License-Identifier: MIT

use super::{
    Artwork, Attribution, LocalCatalog, MAX_ITEMS, ResolvedBundle, Result, ValidationError, notices::Notices,
    resolution::MAX_ART_BYTES, resolve_bundle,
};
use crate::{images, store::releases::Remote};
use image::codecs::png::PngEncoder;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{self, Write},
    path::Path,
};

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Exclusion {
    pub item: String,
    pub reason: String,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WallpaperChoice {
    pub variant: String,
    pub wallpapers: Vec<String>,
    pub original: Option<String>,
    pub default: Option<String>,
}

/// A standalone release ready for review and verification in a new folder.
#[derive(Debug)]
pub struct PortableBundle {
    pub manifest: Value,
    pub wallpapers: BTreeMap<String, Vec<u8>>,
    pub notices: BTreeMap<String, String>,
    pub excluded: Vec<Exclusion>,
    pub choices: Vec<WallpaperChoice>,
}

impl PortableBundle {
    /// Reopen the staged release without any parents and compare every choice, credit and file.
    pub fn verify(&self, path: &Path) -> Result<()> {
        let fresh = resolve_bundle(path, &LocalCatalog::new())?;
        for (name, expected) in &self.notices {
            let bytes = crate::store::read_bundle_file(path, Path::new(name), expected.len() as u64)
                .map_err(|error| ValidationError::read(name, error))?;
            if bytes != expected.as_bytes() {
                return Err(ValidationError::invalid(
                    name,
                    "the permission notice differs from the review",
                ));
            }
        }
        let ids = fresh.wallpapers.keys().map(String::as_str).collect::<Vec<_>>();
        let copy = fresh.flatten(&ids)?;
        if fresh.report.extends.is_some()
            || !fresh.report.export_restrictions.is_empty()
            || !fresh.previews.is_empty()
            || copy.manifest != self.manifest
            || fresh.wallpapers.len() != self.wallpapers.len()
            || copy.wallpapers.len() != self.wallpapers.len()
            || copy
                .wallpapers
                .iter()
                .any(|(name, bytes)| self.wallpapers.get(name).map(Vec::as_slice) != Some(*bytes))
        {
            return Err(ValidationError::invalid(
                "theme.json",
                "the staged theme differs from the review",
            ));
        }
        self.verify_entries(path)
    }

    fn verify_entries(&self, root: &Path) -> Result<()> {
        let mut folders = BTreeMap::from([("", BTreeSet::from(["theme.json"]))]);
        for name in self.notices.keys() {
            if let Some((dir, file)) = name.split_once('/') {
                folders.entry("").or_default().insert(dir);
                folders.entry(dir).or_default().insert(file);
            } else {
                folders.entry("").or_default().insert(name);
            }
        }
        if !self.wallpapers.is_empty() {
            folders.entry("").or_default().insert("wallpapers");
            folders.insert("wallpapers", self.wallpapers.keys().map(String::as_str).collect());
        }
        for (dir, mut names) in folders {
            let read = |error: io::Error| ValidationError::read(dir, error.into());
            let different = || ValidationError::invalid(dir, "the staged files differ from the review");
            for entry in root.join(dir).read_dir().map_err(read)? {
                if !entry
                    .map_err(read)?
                    .file_name()
                    .to_str()
                    .is_some_and(|name| names.remove(name))
                {
                    return Err(different());
                }
            }
            if !names.is_empty() {
                return Err(different());
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LabelIssue {
    Text,
    Symbol(char),
    Address,
}

/// Check a public design name or author credit before opening an export destination. The only
/// address it may hold is the plain one of a public project, `github.com/OWNER/REPO`.
pub fn public_label_issue(text: &str) -> Option<LabelIssue> {
    public_text_issue(text, crate::validate_label)
}

/// Check credits as [`public_label_issue`] checks a label. They may be longer.
pub fn public_credits_issue(text: &str) -> Option<LabelIssue> {
    public_text_issue(text, crate::validate_credits)
}

fn public_text_issue(
    text: &str,
    validate: impl FnOnce(&str) -> std::result::Result<(), &'static str>,
) -> Option<LabelIssue> {
    let is_project = |word: &str| Remote::github_project(&format!("https://{word}")).is_some();
    let rest = || text.split(' ').filter(|word| !is_project(word));
    if validate(text).is_err()
        || rest().any(|word| word.contains(".."))
        || text.contains(|c| matches!(c, '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
    {
        return Some(LabelIssue::Text);
    }
    let private = |c: &char| matches!(c, '/' | '\\' | ':' | '~' | '@');
    if let Some(symbol) = rest().find_map(|word| word.chars().find(private)) {
        return Some(LabelIssue::Symbol(symbol));
    }
    rest()
        .flat_map(|word| word.split(|c: char| !c.is_ascii_digit() && c != '.'))
        .any(|part| part.trim_matches('.').parse::<std::net::Ipv4Addr>().is_ok())
        .then_some(LabelIssue::Address)
}

fn public_label(text: &str) -> bool {
    public_label_issue(text).is_none()
}

fn public_credit(line: &str) -> bool {
    if public_credits_issue(line).is_none() {
        return true;
    }
    let Some((id, rest)) = line.split_once('@') else {
        return false;
    };
    let Some((version, rest)) = rest.split_once(" (") else {
        return false;
    };
    let Some((variant, credit)) = rest.split_once(") — ") else {
        return false;
    };
    crate::validate_slug(id).is_ok()
        && semver::Version::parse(version).is_ok()
        && crate::validate_slug(variant).is_ok()
        && public_label(credit)
}

impl Attribution {
    fn refusal(&self, notices: &Notices) -> Option<&'static str> {
        if !self.complete() {
            Some("Missing credit or license")
        } else if !matches!(
            self.license.as_deref(),
            Some("CC0" | "CC0-1.0" | "CC-BY-4.0" | "CC-BY-SA-4.0" | "MIT")
        ) {
            Some("Unsupported redistribution terms")
        } else if self.author.iter().any(|s| !public_label(s))
            || self.credits.iter().any(|s| {
                public_credits_issue(s).is_some() && !notices.outside_collection(s).split(" · ").all(public_credit)
            })
        {
            Some("Use public credits without paths or addresses")
        } else {
            None
        }
    }
}

impl ResolvedBundle {
    /// Prepare a self-contained v2 release with only the explicitly cleared, credited art.
    pub fn portable(mut self, permitted: &[&str]) -> Result<PortableBundle> {
        if !public_label(&self.name) {
            return Err(ValidationError::invalid(
                "name",
                "use a public name without paths or addresses",
            ));
        }
        let notices = Notices::collection()?;
        if let Some(reason) = self.attribution.refusal(&notices) {
            return Err(ValidationError::invalid("theme", reason));
        }
        for (pin, source) in &self.ancestors {
            if let Some(reason) = source.refusal(&notices) {
                return Err(ValidationError::invalid("extends", format!("{pin} · {reason}")));
            }
            if source.license != self.attribution.license {
                return Err(ValidationError::invalid(
                    "extends",
                    format!("{pin} has different design terms"),
                ));
            }
        }
        let allowed: BTreeSet<_> = permitted.iter().copied().collect();
        if permitted.len() > MAX_ITEMS
            || permitted.len() != allowed.len()
            || allowed.iter().any(|id| !self.wallpapers.contains_key(*id))
        {
            return Err(ValidationError::invalid(
                "wallpapers",
                "choose up to 16 distinct wallpaper IDs from this design",
            ));
        }
        let used: BTreeSet<_> = self.variants.values().flat_map(|v| &v.wallpapers).collect();
        let mut excluded: Vec<_> = std::mem::take(&mut self.previews)
            .into_iter()
            .map(|item| Exclusion {
                item,
                reason: "Preview only".into(),
            })
            .collect();
        let mut remaining = MAX_ART_BYTES;
        let mut selected = Vec::new();
        for (id, art) in &mut self.wallpapers {
            let reason = if !used.contains(id) {
                "Unused wallpaper"
            } else if let Some(reason) = art.attribution.refusal(&notices) {
                reason
            } else if !allowed.contains(id.as_str()) {
                "Not selected for sharing"
            } else {
                art.prepare(id, remaining)?;
                remaining -= art.bytes.len() as u64;
                selected.push(id.clone());
                continue;
            };
            excluded.push(Exclusion {
                item: id.clone(),
                reason: reason.into(),
            });
        }
        let mut choices = Vec::new();
        for (name, variant) in &mut self.variants {
            let original = variant.default_wallpaper.clone();
            variant.wallpapers.retain(|id| selected.contains(id));
            if original.as_ref().is_none_or(|id| !variant.wallpapers.contains(id)) {
                variant.default_wallpaper = variant.wallpapers.first().cloned();
            }
            choices.push(WallpaperChoice {
                variant: name.clone(),
                wallpapers: variant.wallpapers.clone(),
                original,
                default: variant.default_wallpaper.clone(),
            });
        }
        let mut manifest = self
            .flatten(&selected.iter().map(String::as_str).collect::<Vec<_>>())?
            .manifest;
        manifest.sort_all_objects();
        let wallpapers = self
            .wallpapers
            .into_iter()
            .filter(|(id, _)| manifest["wallpapers"].get(id).is_some())
            .map(|(_, art)| (art.file, art.bytes))
            .collect();
        Ok(PortableBundle {
            notices: notices.for_manifest(&manifest)?,
            manifest,
            wallpapers,
            excluded,
            choices,
        })
    }
}

struct PngBytes {
    data: Vec<u8>,
    limit: usize,
}

impl Write for PngBytes {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > self.limit - self.data.len() {
            return Err(io::Error::other("PNG exceeds the remaining artwork budget"));
        }
        self.data.try_reserve(bytes.len()).map_err(io::Error::other)?;
        self.data.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Artwork {
    fn prepare(&mut self, id: &str, remaining: u64) -> Result<()> {
        let field = format!("wallpapers.{id}.file");
        let image = images::decode(&self.bytes).map_err(|error| ValidationError::invalid(&field, error))?;
        let mut png = PngBytes {
            data: Vec::new(),
            limit: remaining.min(images::MAX_FILE) as usize,
        };
        image.write_with_encoder(PngEncoder::new(&mut png)).map_err(|_| {
            ValidationError::invalid(
                &field,
                "cannot fit this image as a metadata-free PNG within 64 MiB per file and 128 MiB total",
            )
        })?;
        self.bytes = png.data;
        self.file = format!("{id}.png");
        if self.bytes.len() as u64 > remaining {
            return Err(ValidationError::invalid(&field, "wallpapers exceed 128 MiB"));
        }
        Ok(())
    }
}
