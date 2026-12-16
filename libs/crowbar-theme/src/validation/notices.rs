// SPDX-License-Identifier: MIT

use super::{Attribution, Result, ValidationError};
use crate::{Theme, is_builtin_id};
use serde::Deserialize;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

const PROJECT: &str = include_str!("../../../../LICENSE");
type Files = &'static [(&'static str, &'static str)];

#[derive(Deserialize)]
struct Family {
    id: String,
    version: String,
    author: String,
    credits: String,
    wallpapers: BTreeMap<String, Attribution>,
}

impl Family {
    fn lines(&self) -> impl Iterator<Item = &str> {
        std::iter::once(self.credits.as_str()).chain(self.wallpapers.values().filter_map(|a| a.credits.as_deref()))
    }
}

macro_rules! family {
    ($id:literal) => {
        (include_str!(concat!("../../collection/", $id, "/theme.json")), &[("LICENSE", PROJECT)])
    };
    ($id:literal, $($file:literal),+) => {
        (include_str!(concat!("../../collection/", $id, "/theme.json")),
         &[$(($file, include_str!(concat!("../../collection/", $id, "/", $file)))),+])
    };
}

const COLLECTION: &[(&str, Files)] = &[
    family!("catppuccin", "notices/Catppuccin.txt", "notices/CrowbarOS.txt"),
    family!("dracula", "NOTICES.txt"),
    family!("gruvbox", "NOTICES.txt"),
    family!("nord", "NOTICES"),
    family!("one-dark", "LICENSES.txt"),
    family!("rose-pine", "NOTICES"),
    family!("solarized", "NOTICES"),
    family!("tokyo-night", "LICENSE-CrowbarOS.txt", "LICENSE-Enkia.txt"),
    family!("afterglow"),
    family!("dusk"),
    family!("ember"),
    family!("evergreen"),
    family!("glacier"),
    family!("graphite"),
    family!("porcelain"),
];

impl Theme {
    /// Retain the shipped palette's credit when a private draft outlives its source.
    pub fn palette_credit(&self) -> Result<Option<String>> {
        if !self.builtin || self.credits.is_some() {
            return Ok(self.credits.clone());
        }
        let folder = self.root_dir.as_deref().and_then(|path| path.file_name());
        for (family, _) in &Notices::collection()?.0 {
            if self.author == family.author
                && (folder.is_some_and(|name| name == family.id.as_str())
                    || is_builtin_id(&self.id) && self.id.starts_with(&family.id))
            {
                return Ok(Some(format!(
                    "{} {} · {} · {} · MIT",
                    self.id, family.version, family.author, family.credits
                )));
            }
        }
        Ok((is_builtin_id(&self.id) && self.author == "CrowbarOS")
            .then(|| format!("{} · CrowbarOS contributors · MIT", self.id)))
    }
}

pub(super) struct Notices(Vec<(Family, Files)>);

impl Notices {
    pub(super) fn collection() -> Result<Self> {
        COLLECTION
            .iter()
            .map(|(json, files)| {
                serde_json::from_str(json)
                    .map(|family| (family, *files))
                    .map_err(|_| ValidationError::invalid("credits", "missing collection credits"))
            })
            .collect::<Result<_>>()
            .map(Self)
    }

    pub(super) fn outside_collection(&self, text: &str) -> String {
        let mut rest = text.to_owned();
        for (family, _) in &self.0 {
            for line in family.lines() {
                if rest.contains(line) {
                    rest = rest.replace(line, "credit");
                }
            }
        }
        rest
    }

    pub(super) fn for_manifest(&self, manifest: &Value) -> Result<BTreeMap<String, String>> {
        let mut files = BTreeMap::<String, String>::new();
        let mut other = BTreeSet::new();
        let mut project = false;
        let pictures = manifest["wallpapers"].as_object().into_iter().flat_map(|m| m.values());
        for item in std::iter::once(manifest).chain(pictures) {
            let credits = item["credits"].as_str().unwrap_or_default();
            let mut known = false;
            for (family, notices) in &self.0 {
                if family.lines().any(|line| credits.contains(line)) {
                    known |= family.lines().any(|line| credits == line);
                    for &(name, notice) in *notices {
                        let text = files.entry(name.into()).or_default();
                        if !text.contains(notice) {
                            if !text.is_empty() {
                                text.push('\n');
                            }
                            text.push_str(notice);
                        }
                    }
                }
            }
            if item["license"] == "MIT" && item["author"] == "CrowbarOS contributors"
                || credits.contains("CrowbarOS contributors · MIT")
                || credits.contains("CrowbarOS contributors, MIT")
            {
                project = true;
            }
            if item["license"] == "MIT" && !known && item["author"] != "CrowbarOS contributors" {
                other.extend(
                    [item["author"].as_str(), item["credits"].as_str()]
                        .into_iter()
                        .flatten(),
                );
            }
        }
        if project && !files.values().any(|text| text.contains(PROJECT)) {
            files.insert("LICENSE".into(), PROJECT.into());
        }
        if !other.is_empty() {
            let (_, terms) = PROJECT
                .split_once("\n\nPermission is hereby granted")
                .ok_or_else(|| ValidationError::invalid("license", "missing MIT permission notice"))?;
            let credit = other.into_iter().collect::<Vec<_>>().join("\n");
            files.insert(
                "MIT.txt".into(),
                format!("MIT License\n\n{credit}\n\nPermission is hereby granted{terms}"),
            );
        }
        Ok(files)
    }
}
