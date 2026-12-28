// SPDX-License-Identifier: MIT
//! How the lock screen is laid out and what it shows behind the sign-in controls.

use crate::{
    ThemeColors,
    preferences::Wallpaper,
    wallpaper::{Ground, Info, Origin, Setup, Source, Veil},
};
use serde::{Deserialize, Deserializer, Serialize, de};
use std::time::Duration;

pub use crate::lock_layout::LockScreenLayout;

/// How long an idle lock screen keeps the sign-in card visible.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CardTimeout {
    #[default]
    #[serde(rename = "never")]
    Never,
    #[serde(rename = "10s")]
    Seconds10,
    #[serde(rename = "30s")]
    Seconds30,
    #[serde(rename = "1m")]
    Minute,
}

impl CardTimeout {
    pub const ALL: [Self; 4] = [Self::Never, Self::Seconds10, Self::Seconds30, Self::Minute];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Never => "Never",
            Self::Seconds10 => "10 sec",
            Self::Seconds30 => "30 sec",
            Self::Minute => "1 min",
        }
    }

    pub const fn duration(self) -> Option<Duration> {
        let seconds = match self {
            Self::Never => return None,
            Self::Seconds10 => 10,
            Self::Seconds30 => 30,
            Self::Minute => 60,
        };
        Some(Duration::from_secs(seconds))
    }
}

/// Which activity brings the sign-in card back.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CardReveal {
    Keyboard,
    Mouse,
    #[default]
    Both,
}

impl CardReveal {
    pub const ALL: [Self; 3] = [Self::Keyboard, Self::Mouse, Self::Both];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Keyboard => "Keyboard",
            Self::Mouse => "Mouse",
            Self::Both => "Both",
        }
    }
}

/// How much to dim the clock, in percent, subject to its contrast requirements.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(transparent)]
pub struct ClockDim(u8);

impl ClockDim {
    pub const MAX: u8 = 50;

    pub fn new(percent: u8) -> Result<Self, &'static str> {
        (percent <= Self::MAX)
            .then_some(Self(percent))
            .ok_or("Choose a clock dimming percentage from 0 to 50.")
    }

    pub const fn percent(self) -> u8 {
        self.0
    }
}

impl<'de> Deserialize<'de> for ClockDim {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Self::new(u8::deserialize(deserializer)?).map_err(de::Error::custom)
    }
}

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
