// SPDX-License-Identifier: MIT

pub use crate::icons::Treatment as Family;
use crate::personalization::{Field, Resolved, present};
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
#[serde(deny_unknown_fields)]
pub struct Choices {
    pub family: Option<Family>,
    pub size: Option<Size>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Cursor {
    pub adjustment: Choices,
    pub locked: Choices,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResolvedCursor {
    pub family: Resolved<Family>,
    pub size: Resolved<Size>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Selection {
    pub family: Family,
    pub size: Size,
}

impl Cursor {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    pub fn resolve(self) -> ResolvedCursor {
        ResolvedCursor {
            family: Field {
                locked: self.locked.family,
                adjustment: self.adjustment.family,
                ..Default::default()
            }
            .resolve(Family::default()),
            size: Field {
                locked: self.locked.size,
                adjustment: self.adjustment.size,
                ..Default::default()
            }
            .resolve(Size::default()),
        }
    }

    pub fn selection(self) -> Selection {
        let resolved = self.resolve();
        Selection {
            family: resolved.family.value,
            size: resolved.size.value,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Reset {
    Family,
    Size,
    Both,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CursorEdits {
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "present")]
    pub family: Option<Family>,
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "present")]
    pub size: Option<Size>,
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "present")]
    pub reset: Option<Reset>,
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "present")]
    pub lock_family: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "present")]
    pub lock_size: Option<bool>,
}

impl CursorEdits {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    pub(crate) fn edits_family(self) -> bool {
        self.family.is_some() || matches!(self.reset, Some(Reset::Family | Reset::Both))
    }

    pub(crate) fn edits_size(self) -> bool {
        self.size.is_some() || matches!(self.reset, Some(Reset::Size | Reset::Both))
    }

    pub fn apply(self, cursor: &mut Cursor) {
        let local = &mut cursor.adjustment;
        if self.edits_family() {
            local.family = self.family;
        }
        if self.edits_size() {
            local.size = self.size;
        }
        if let Some(lock) = self.lock_family
            && (!lock || self.edits_family() || cursor.locked.family.is_none())
        {
            cursor.locked.family = lock.then(|| local.family.unwrap_or_default());
        }
        if let Some(lock) = self.lock_size
            && (!lock || self.edits_size() || cursor.locked.size.is_none())
        {
            cursor.locked.size = lock.then(|| local.size.unwrap_or_default());
        }
    }
}
