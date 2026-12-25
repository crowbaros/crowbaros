// SPDX-License-Identifier: MIT

use crate::{
    json::{present, readable},
    names::{self, ShortName},
};
use serde::{Deserialize, Deserializer, Serialize};
use std::fmt;

/// The family name of a font, as its files give it. Such a name is text from outside, so it holds
/// only what every settings file CrowbarOS writes can carry on one line without quoting.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct FontName(ShortName);

const fn bundled(name: &str) -> FontName {
    match ShortName::new(name) {
        Some(name) => FontName(name),
        None => panic!("a bundled font has a short name"),
    }
}

impl FontName {
    /// The interface font CrowbarOS ships and falls back to.
    pub const INTERFACE: Self = bundled("Manrope");
    /// The monospace font CrowbarOS ships and falls back to.
    pub const MONOSPACE: Self = bundled("IBM Plex Mono");
    /// The most bytes a name may take.
    pub const MAX_BYTES: usize = names::MAX_BYTES;

    pub fn new(name: &str) -> Result<Self, InvalidFontName> {
        let plain = |ch: char| ch.is_alphanumeric() || " -_.+()".contains(ch);
        let edges = name.starts_with(char::is_alphanumeric) && !name.ends_with(' ');
        if !edges || name.contains("  ") || !name.chars().all(plain) {
            return Err(InvalidFontName);
        }
        ShortName::new(name).map(Self).ok_or(InvalidFontName)
    }

    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }

    /// Whether CrowbarOS carries this font itself.
    pub fn is_bundled(&self) -> bool {
        [Self::INTERFACE, Self::MONOSPACE].contains(self)
    }
}

impl fmt::Debug for FontName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl fmt::Display for FontName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl TryFrom<String> for FontName {
    type Error = InvalidFontName;

    fn try_from(name: String) -> Result<Self, Self::Error> {
        Self::new(&name)
    }
}

impl From<FontName> for String {
    fn from(name: FontName) -> Self {
        name.as_str().to_owned()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InvalidFontName;

impl fmt::Display for InvalidFontName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("A font name has 1 to 63 bytes of letters, digits, spaces and . - _ + ( ).")
    }
}

impl std::error::Error for InvalidFontName {}

/// The person's body text size in pixels. Every other text size keeps its proportion to it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "u8", into = "u8")]
pub struct TextSize(u8);

impl TextSize {
    pub const DEFAULT: Self = Self(13);
    pub const STOPS: [Self; 8] = [
        Self(11),
        Self(12),
        Self::DEFAULT,
        Self(14),
        Self(15),
        Self(16),
        Self(18),
        Self(20),
    ];
    const SMALLEST_SCALED: f32 = 9.;

    pub fn new(px: u8) -> Option<Self> {
        Self::STOPS.into_iter().find(|stop| stop.0 == px)
    }

    pub const fn px(self) -> u8 {
        self.0
    }

    pub fn is_default(&self) -> bool {
        *self == Self::DEFAULT
    }

    pub fn larger(self) -> Option<Self> {
        Self::STOPS.into_iter().find(|stop| *stop > self)
    }

    pub fn smaller(self) -> Option<Self> {
        Self::STOPS.into_iter().rev().find(|stop| *stop < self)
    }

    /// Position among the stops, from 0 at the smallest to 1 at the largest.
    pub fn fraction(self) -> f32 {
        let index = Self::STOPS.iter().position(|stop| *stop == self).unwrap_or_default();
        index as f32 / (Self::STOPS.len() - 1) as f32
    }

    /// Scale a size designed beside the default body text, to a whole pixel.
    pub fn scale(self, designed: f32) -> f32 {
        if self.is_default() {
            return designed;
        }
        let scaled = (designed * f32::from(self.0) / f32::from(Self::DEFAULT.0)).round();
        scaled.max(designed.min(Self::SMALLEST_SCALED))
    }

    /// A measure that holds text: wider or taller beside larger text, never smaller than designed.
    pub fn grow(self, designed: f32) -> f32 {
        self.scale(designed).max(designed)
    }
}

impl Default for TextSize {
    fn default() -> Self {
        Self::DEFAULT
    }
}

impl TryFrom<u8> for TextSize {
    type Error = InvalidTextSize;

    fn try_from(px: u8) -> Result<Self, Self::Error> {
        Self::new(px).ok_or(InvalidTextSize)
    }
}

impl From<TextSize> for u8 {
    fn from(size: TextSize) -> Self {
        size.0
    }
}

impl std::str::FromStr for TextSize {
    type Err = InvalidTextSize;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        text.parse::<u8>().ok().and_then(Self::new).ok_or(InvalidTextSize)
    }
}

impl fmt::Display for TextSize {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} px", self.0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InvalidTextSize;

impl fmt::Display for InvalidTextSize {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Text size must be 11, 12, 13, 14, 15, 16, 18 or 20.")
    }
}

impl std::error::Error for InvalidTextSize {}

/// The fonts of the desktop, by name. A name whose font is missing stays saved.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Typography {
    #[serde(deserialize_with = "interface")]
    pub interface: FontName,
    #[serde(deserialize_with = "monospace")]
    pub monospace: FontName,
}

fn interface<'de, D: Deserializer<'de>>(deserializer: D) -> Result<FontName, D::Error> {
    readable(deserializer).map(|name| name.unwrap_or(FontName::INTERFACE))
}

fn monospace<'de, D: Deserializer<'de>>(deserializer: D) -> Result<FontName, D::Error> {
    readable(deserializer).map(|name| name.unwrap_or(FontName::MONOSPACE))
}

impl Default for Typography {
    fn default() -> Self {
        Self {
            interface: FontName::INTERFACE,
            monospace: FontName::MONOSPACE,
        }
    }
}

impl Typography {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct FontEdits {
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "present")]
    pub interface: Option<FontName>,
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "present")]
    pub monospace: Option<FontName>,
}

impl FontEdits {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    pub fn apply(self, fonts: &mut Typography) {
        if let Some(name) = self.interface {
            fonts.interface = name;
        }
        if let Some(name) = self.monospace {
            fonts.monospace = name;
        }
    }
}
