// SPDX-License-Identifier: MIT
//! How the lock screen is laid out and what it shows behind the sign-in controls.

use crate::{
    ThemeColors,
    preferences::{InvalidName, Wallpaper},
    wallpaper::{Ground, Info, Origin, Setup, Source, Veil},
};
use serde::{Deserialize, Serialize};
use std::{fmt, str::FromStr};

/// Where the lock screen places the clock and the sign-in controls.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LockScreenLayout {
    /// The clock, the date and the sign-in controls in one centered stack.
    #[default]
    Centered,
    /// Everything at the left, with the right side open.
    Left,
    /// The clock at the top left and the sign-in controls at the bottom right.
    Split,
    /// A small clock at the top and compact sign-in controls at the bottom, without the avatar.
    Minimal,
}

impl LockScreenLayout {
    pub const ALL: [Self; 4] = [Self::Centered, Self::Left, Self::Split, Self::Minimal];

    pub const fn slug(self) -> &'static str {
        match self {
            Self::Centered => "centered",
            Self::Left => "left",
            Self::Split => "split",
            Self::Minimal => "minimal",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Centered => "Centered",
            Self::Left => "Left",
            Self::Split => "Split",
            Self::Minimal => "Minimal",
        }
    }
}

impl fmt::Display for LockScreenLayout {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.slug())
    }
}

impl FromStr for LockScreenLayout {
    type Err = InvalidName;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .into_iter()
            .find(|layout| layout.slug() == text)
            .ok_or_else(|| {
                InvalidName::new(format!(
                    "Invalid lock screen layout '{}'. Expected one of: centered, left, split, minimal.",
                    text.escape_debug()
                ))
            })
    }
}

/// The lock screen's own wallpaper, which stays when the theme or the desktop's wallpaper changes.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LockWallpaper {
    /// The picture to draw when there are no saved pixels.
    pub builtin: Wallpaper,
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
