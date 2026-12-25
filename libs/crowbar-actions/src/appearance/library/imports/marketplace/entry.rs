// SPDX-License-Identifier: MIT

use super::{Trouble, address::is_slug, catalog};
use crate::{ActionError, appearance::hex, text::plain_line};
use crowbar_theme::{Appearance, MAX_CREDITS, parse_hex, store::releases::Remote};
use serde::Deserialize;
use std::{collections::BTreeMap, fmt::Write as _};

const MAX_COLORS: usize = 64;

/// Everything about one theme that an import needs beside its repository.
#[derive(Debug, PartialEq, Eq)]
pub(in super::super) struct Entry {
    pub(in super::super) name: String,
    pub(in super::super) author: Option<String>,
    pub(in super::super) project: String,
    pub(in super::super) commit: String,
    pub(in super::super) appearance: Appearance,
    pub(in super::super) license: Option<String>,
    colors: BTreeMap<String, String>,
}

#[derive(Deserialize)]
struct Author {
    login: String,
}

#[derive(Deserialize)]
struct Full {
    slug: String,
    name: String,
    repo: String,
    commit: String,
    mode: Appearance,
    author: Option<Author>,
    license: Option<String>,
    #[serde(default)]
    colors: BTreeMap<String, String>,
}

impl Entry {
    pub(super) fn read(body: &[u8], slug: &str) -> Result<Self, ActionError> {
        catalog::format_of(body)?;
        let full: Full = serde_json::from_slice(body).map_err(|_| Trouble::Unreadable)?;
        if full.slug != slug || !is_slug(slug) || !hex(&full.commit, 40) {
            return Err(Trouble::Unreadable.into());
        }
        let name = catalog::name(&full.name, slug);
        let project = Remote::github_project(&full.repo).ok_or_else(|| {
            ActionError::invalid_input(format!(
                "“{name}” is not kept on GitHub. CrowbarOS can only import themes from there."
            ))
        })?;
        let is_name = |key: &str| {
            !key.is_empty()
                && key.len() <= 32
                && key
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        };
        Ok(Self {
            project: project.to_owned(),
            author: full.author.and_then(|author| plain_line(&author.login, 40)),
            commit: full.commit,
            appearance: full.mode,
            license: full.license.and_then(|license| plain_line(&license, MAX_CREDITS)),
            colors: full
                .colors
                .into_iter()
                .filter(|(key, value)| is_name(key) && parse_hex(value).is_ok())
                .take(MAX_COLORS)
                .collect(),
            name,
        })
    }

    /// The palette the site read from the theme, for one that has no readable `colors.toml`.
    pub(in super::super) fn palette(&self) -> Option<String> {
        let mut text = String::new();
        for (key, value) in &self.colors {
            let _ = writeln!(text, "{key} = \"{value}\"");
        }
        (!text.is_empty()).then_some(text)
    }
}
