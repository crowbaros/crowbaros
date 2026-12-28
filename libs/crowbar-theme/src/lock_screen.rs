// SPDX-License-Identifier: MIT
//! How the lock screen is laid out and what it shows behind the sign-in controls.

use crate::{
    ThemeColors,
    preferences::Wallpaper,
    wallpaper::{Ground, Info, Origin, Setup, Source, Veil},
};
use serde::{Deserialize, Serialize};

pub use crate::lock_layout::{CardReveal, CardTimeout, ClockDim, LockScreenLayout};

/// The lock screen's own wallpaper, which stays when the theme or the desktop's wallpaper changes.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LockWallpaper {
    /// The picture to draw when there are no saved pixels.
    pub builtin: Wallpaper,
    /// Its `keep` is always on, and its `source` also names a background of the applied theme.
    pub setup: Setup,
}

impl LockWallpaper {
    /// The colors to draw instead of a picture, if this is a plain wallpaper.
    pub fn ground(&self, colors: &ThemeColors) -> Option<Ground> {
        Some(self.setup.plain?.ground(colors))
    }

    /// The theme and file whose pixels these are, or none for a picture of the person's.
    pub fn artwork(&self, info: &Info) -> Option<(&str, &str)> {
        match &self.setup.source {
            Some(Source::Theme { id, file }) if info.origin == Origin::Bundled => Some((id, file)),
            _ => None,
        }
    }

    /// The one layer that tints and dims this wallpaper.
    pub fn veil(&self, colors: &ThemeColors) -> Option<Veil> {
        self.setup.veil(colors)
    }
}

/// The lock screen as the person set it up.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LockScreen {
    pub layout: LockScreenLayout,
    pub card_timeout: CardTimeout,
    pub card_reveal: CardReveal,
    pub clock_dim: ClockDim,
    pub hide_clock: bool,
    /// None while the lock screen follows the desktop's wallpaper and its adjustments.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wallpaper: Option<LockWallpaper>,
}

impl LockScreen {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    pub fn follows_desktop(&self) -> bool {
        self.wallpaper.is_none()
    }
}
