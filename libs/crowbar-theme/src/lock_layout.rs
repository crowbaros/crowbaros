// SPDX-License-Identifier: MIT

use crate::names::InvalidName;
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
