// SPDX-License-Identifier: MIT

use super::{backdrop::SavedWallpaper, invalid, usable};
use crate::{
    ActiveTheme, Appearance, SCHEMA_VERSION, Theme, ThemeColors, accessibility, builtin,
    lock_screen::{LockScreen, LockWallpaper},
    preferences::AppearancePreferences,
    validate_slug,
};
use serde::{Deserialize, Deserializer, Serialize};
use std::io;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct ThemeSnapshot {
    pub(super) id: String,
    pub(super) name: String,
    pub(super) appearance: Appearance,
    pub(super) colors: ThemeColors,
}

impl From<&Theme> for ThemeSnapshot {
    fn from(theme: &Theme) -> Self {
        Self {
            id: theme.id.clone(),
            name: theme.name.clone(),
            appearance: theme.appearance,
            colors: theme.colors.clone(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Desktop {
    pub(super) theme: ThemeSnapshot,
    pub(super) wallpaper: SavedWallpaper,
    #[serde(default)]
    pub(super) preferences: AppearancePreferences,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "usable_wallpaper"
    )]
    pub(super) lock_wallpaper: Option<SavedWallpaper>,
}

fn usable_wallpaper<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<SavedWallpaper>, D::Error> {
    usable(deserializer, SavedWallpaper::validate_own)
}

impl Default for Desktop {
    fn default() -> Self {
        let theme = builtin::nullkeel_dark();
        Self {
            wallpaper: SavedWallpaper::builtin(&theme),
            theme: (&theme).into(),
            preferences: AppearancePreferences::default(),
            lock_wallpaper: None,
        }
    }
}

impl Desktop {
    pub(super) fn validate(&self) -> io::Result<()> {
        if validate_slug(&self.theme.id).is_err() || self.theme.name.trim().is_empty() || self.theme.name.len() > 128 {
            return Err(invalid("The saved theme has an invalid ID or name."));
        }
        self.wallpaper.validate()
    }

    pub(super) fn display_colors(&self) -> ThemeColors {
        accessibility::display_colors(self.theme.appearance, &self.theme.colors).colors
    }

    pub(super) fn wallpapers(&self) -> impl Iterator<Item = &SavedWallpaper> {
        [Some(&self.wallpaper), self.lock_wallpaper.as_ref()]
            .into_iter()
            .flatten()
    }

    pub(super) fn lock_wallpaper(&self) -> Option<LockWallpaper> {
        self.lock_wallpaper.as_ref().map(|own| LockWallpaper {
            builtin: own.builtin,
            setup: own.setup.clone(),
        })
    }

    pub(super) fn active(&self, revision: u64) -> ActiveTheme {
        let Self {
            theme,
            wallpaper,
            preferences,
            ..
        } = self;
        let display = accessibility::display_colors(theme.appearance, &theme.colors);
        ActiveTheme {
            schema_version: SCHEMA_VERSION,
            theme_id: theme.id.clone(),
            theme_name: theme.name.clone(),
            appearance: theme.appearance,
            background: wallpaper.background.as_ref().map(|chosen| chosen.filename.clone()),
            background_path: None,
            background_revision: wallpaper.background.as_ref().and_then(|chosen| chosen.revision.clone()),
            builtin_wallpaper: wallpaper.builtin,
            colors: display.colors,
            contrast: display.contrast,
            visuals: preferences.visuals,
            typography: preferences.typography,
            text_size: preferences.text_size,
            icons: preferences.icons,
            cursor: preferences.cursor,
            wallpaper: wallpaper.setup.clone(),
            lock_screen: LockScreen {
                layout: preferences.lock_layout,
                card_timeout: preferences.lock_card_timeout,
                card_reveal: preferences.lock_card_reveal,
                clock_dim: preferences.lock_clock_dim,
                hide_clock: preferences.lock_hide_clock,
                wallpaper: self.lock_wallpaper(),
            },
            generation: revision,
        }
    }
}
