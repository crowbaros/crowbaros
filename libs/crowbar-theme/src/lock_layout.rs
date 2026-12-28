// SPDX-License-Identifier: MIT

use crate::names::InvalidName;
use serde::{Deserialize, Deserializer, Serialize, de};
use std::{fmt, str::FromStr, time::Duration};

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

/// How long an idle lock screen keeps the sign-in card visible.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CardTimeout {
    #[serde(rename = "never")]
    Never,
    #[serde(rename = "10s")]
    Seconds10,
    #[default]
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
