// SPDX-License-Identifier: MIT

pub use crate::icons::Treatment as Family;
use crate::preferences::present;
use serde::{Deserialize, Serialize};
use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(into = "u8", try_from = "u8")]
pub struct Size(u8);

impl Size {
    pub const ALL: [Self; 5] = [Self(20), Self(24), Self(32), Self(40), Self(48)];

    pub const fn pixels(self) -> u8 {
        self.0
    }
}

impl Default for Size {
    fn default() -> Self {
        Self(24)
    }
}

impl TryFrom<u8> for Size {
    type Error = &'static str;

    fn try_from(pixels: u8) -> Result<Self, Self::Error> {
        Self::ALL
            .into_iter()
            .find(|size| size.0 == pixels)
            .ok_or("Choose a cursor size of 20, 24, 32, 40 or 48 px.")
    }
}

impl From<Size> for u8 {
    fn from(size: Size) -> Self {
        size.0
    }
}

impl fmt::Display for Size {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} px", self.0)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Cursor {
    pub family: Family,
    pub size: Size,
}

impl Cursor {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CursorEdits {
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "present")]
    pub family: Option<Family>,
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "present")]
    pub size: Option<Size>,
}

impl CursorEdits {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    pub fn apply(self, cursor: &mut Cursor) {
        if let Some(family) = self.family {
            cursor.family = family;
        }
        if let Some(size) = self.size {
            cursor.size = size;
        }
    }
}
