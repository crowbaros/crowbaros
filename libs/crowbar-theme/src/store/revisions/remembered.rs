// SPDX-License-Identifier: MIT

use super::{Design, SavedAppearance, files, invalid, valid_id};
use crate::{
    Theme,
    preferences::{Theme as Preset, Wallpaper},
    validate_filename,
};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeSet, io};

const LIMIT: usize = 128;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Background {
    design: String,
    filename: String,
}

impl Design {
    fn key(&self) -> io::Result<String> {
        Ok(files::digest(&serde_json::to_vec(self)?))
    }
}

impl SavedAppearance {
    /// The last background chosen for this design, if it still lists that file.
    pub fn background_for(&self, theme: &Theme) -> Option<&str> {
        let name = if self.design.matches_theme(theme) {
            self.background.filename.as_deref()?
        } else {
            let key = Design {
                theme_id: theme.id.clone(),
                personal_theme: !theme.builtin,
                theme_name: theme.name.clone(),
                appearance: theme.appearance,
                colors: theme.colors.clone(),
            }
            .key()
            .ok()?;
            self.remembered
                .iter()
                .find(|item| item.design == key)?
                .filename
                .as_str()
        };
        theme.backgrounds.iter().any(|entry| entry == name).then_some(name)
    }

    /// The wallpaper of a built-in preset when it has a matching built-in picture.
    pub fn preset_wallpaper(&self, preset: Preset) -> Option<Wallpaper> {
        let name = self.background_for(&preset.builtin())?;
        Wallpaper::ALL
            .into_iter()
            .find(|choice| choice.background_filename() == name)
    }

    pub(super) fn remember_backgrounds(&mut self, previous: &Self) -> io::Result<()> {
        self.remembered.clone_from(&previous.remembered);
        if self.design == previous.design {
            return Ok(());
        }
        let selected = self.design.key()?;
        self.remembered.retain(|item| item.design != selected);
        if previous.revision != 0
            && let Some(filename) = &previous.background.filename
        {
            self.remembered.insert(
                0,
                Background {
                    design: previous.design.key()?,
                    filename: filename.clone(),
                },
            );
            self.remembered.truncate(LIMIT);
        }
        Ok(())
    }

    pub(super) fn validate_backgrounds(&self) -> io::Result<()> {
        let mut keys = BTreeSet::from([self.design.key()?]);
        if self.remembered.len() > LIMIT
            || self.remembered.iter().any(|item| {
                !valid_id(&item.design)
                    || !keys.insert(item.design.clone())
                    || validate_filename(&item.filename).is_err()
            })
        {
            return Err(invalid("Invalid saved theme backgrounds."));
        }
        Ok(())
    }
}
