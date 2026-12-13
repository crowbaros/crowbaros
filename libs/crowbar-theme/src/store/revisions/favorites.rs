// SPDX-License-Identifier: MIT

use super::{ThemeStore, files, invalid};
use crate::{Theme, validate_slug};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeSet, io};

const NAME: &str = "theme-favorites.json";
const LIMIT: usize = 128;

/// A catalog choice independent of the active appearance and history pins.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThemeFavorite {
    id: String,
    personal_theme: bool,
}

impl ThemeFavorite {
    pub fn matches(&self, theme: &Theme) -> bool {
        self.id == theme.id && self.personal_theme != theme.builtin
    }
}

impl ThemeStore {
    /// Read favorites in the order the person starred them, newest first.
    pub fn theme_favorites(&self) -> io::Result<Vec<ThemeFavorite>> {
        let Some(bytes) = files::read(&self.config_dir().join(NAME), 32 * 1024)? else {
            return Ok(Vec::new());
        };
        let marks: Vec<ThemeFavorite> = serde_json::from_slice(&bytes)?;
        let mut seen = BTreeSet::new();
        if marks.len() > LIMIT
            || marks
                .iter()
                .any(|entry| validate_slug(&entry.id).is_err() || !seen.insert((&entry.id, entry.personal_theme)))
        {
            return Err(invalid("Invalid theme favorites."));
        }
        Ok(marks)
    }

    /// Save a favorite against the reviewed catalog entry without publishing a desktop revision.
    pub fn set_theme_favorite(&self, theme: &Theme, favorite: bool) -> io::Result<()> {
        let _writer = self.lock_appearance()?;
        if self.get_theme(&theme.id).as_ref() != Some(theme) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "This theme changed. Choose it again.",
            ));
        }
        let mut marks = self.theme_favorites()?;
        if marks.iter().any(|mark| mark.matches(theme)) == favorite {
            return Ok(());
        }
        if favorite {
            if marks.len() == LIMIT {
                let catalog = self.list_themes();
                marks.retain(|mark| catalog.iter().any(|design| mark.matches(design)));
                if marks.len() == LIMIT {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "Remove a favorite before adding another.",
                    ));
                }
            }
            marks.insert(
                0,
                ThemeFavorite {
                    id: theme.id.clone(),
                    personal_theme: !theme.builtin,
                },
            );
        } else {
            marks.retain(|mark| !mark.matches(theme));
        }
        files::replace(&self.config_dir().join(NAME), &files::json_bytes(&marks)?)
    }
}
