// SPDX-License-Identifier: MIT

use super::{Attribution, Result, ValidationError};
use serde::Deserialize;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

const PROJECT: &str = include_str!("../../../../LICENSE");
type Files = &'static [(&'static str, &'static str)];

#[derive(Deserialize)]
struct Family {
    credits: String,
    wallpapers: BTreeMap<String, Attribution>,
}

impl Family {
    fn lines(&self) -> impl Iterator<Item = &str> {
        std::iter::once(self.credits.as_str()).chain(self.wallpapers.values().filter_map(|a| a.credits.as_deref()))
    }
}

macro_rules! family {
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
    (
        include_str!("../../collection/glacier/theme.json"),
        &[("LICENSE", PROJECT)],
    ),
];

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
            if item["license"] != "MIT" {
                continue;
            }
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
            if item["author"] == "CrowbarOS contributors" || credits.contains("CrowbarOS contributors") {
                project = true;
            }
            if !known && item["author"] != "CrowbarOS contributors" {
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
