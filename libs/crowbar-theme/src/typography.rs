// SPDX-License-Identifier: MIT

mod edits;

pub use edits::FontEdits;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::fmt;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Interface {
    #[default]
    Manrope,
    Inter,
    IbmPlexSans,
    SpaceGrotesk,
    #[serde(rename = "source-sans-3")]
    SourceSans3,
}

impl Interface {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Manrope => "Manrope",
            Self::Inter => "Inter",
            Self::IbmPlexSans => "IBM Plex Sans",
            Self::SpaceGrotesk => "Space Grotesk",
            Self::SourceSans3 => "Source Sans 3",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Monospace {
    #[default]
    IbmPlexMono,
    #[serde(rename = "jetbrains-mono")]
    JetBrainsMono,
    SpaceMono,
    SourceCodePro,
}

impl Monospace {
    pub const fn name(self) -> &'static str {
        match self {
            Self::IbmPlexMono => "IBM Plex Mono",
            Self::JetBrainsMono => "JetBrains Mono",
            Self::SpaceMono => "Space Mono",
            Self::SourceCodePro => "Source Code Pro",
        }
    }
}

/// A set of typefaces, each known by the name its font files carry.
pub trait Family: Copy + Default + Eq + 'static {
    const ALL: &'static [Self];

    fn name(self) -> &'static str;
}

impl Family for Interface {
    const ALL: &'static [Self] = &[
        Self::Manrope,
        Self::Inter,
        Self::IbmPlexSans,
        Self::SpaceGrotesk,
        Self::SourceSans3,
    ];

    fn name(self) -> &'static str {
        self.name()
    }
}

impl Family for Monospace {
    const ALL: &'static [Self] = &[
        Self::IbmPlexMono,
        Self::JetBrainsMono,
        Self::SpaceMono,
        Self::SourceCodePro,
    ];

    fn name(self) -> &'static str {
        self.name()
    }
}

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
}

impl TextSize {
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

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Weight {
    #[default]
    Regular,
    Semibold,
    Bold,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Pairing {
    #[default]
    Crowbar,
    Modern,
    Industrial,
    Geometric,
    Traditional,
}

impl Pairing {
    pub const ALL: [Self; 5] = [
        Self::Crowbar,
        Self::Modern,
        Self::Industrial,
        Self::Geometric,
        Self::Traditional,
    ];

    pub fn families(self) -> (Interface, Monospace) {
        match self {
            Self::Crowbar => (Interface::Manrope, Monospace::IbmPlexMono),
            Self::Modern => (Interface::Inter, Monospace::JetBrainsMono),
            Self::Industrial => (Interface::IbmPlexSans, Monospace::IbmPlexMono),
            Self::Geometric => (Interface::SpaceGrotesk, Monospace::SpaceMono),
            Self::Traditional => (Interface::SourceSans3, Monospace::SourceCodePro),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, bound = "F: Family")]
pub struct Font<F> {
    #[serde(with = "by_name")]
    pub family: F,
    pub weight: Weight,
}

/// Families are saved by name. An unfamiliar name reads as the bundled family,
/// so a font can never cost the person the rest of their desktop.
mod by_name {
    use super::{Deserialize, Deserializer, Family, Serializer};

    pub(super) fn serialize<F: Family, S: Serializer>(family: &F, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(family.name())
    }

    pub(super) fn deserialize<'de, F: Family, D: Deserializer<'de>>(deserializer: D) -> Result<F, D::Error> {
        let name = String::deserialize(deserializer)?;
        Ok(F::ALL
            .iter()
            .copied()
            .find(|family| family.name() == name)
            .unwrap_or_default())
    }
}

impl fmt::Display for Interface {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

impl fmt::Display for Monospace {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

impl<F: fmt::Display> fmt::Display for Font<F> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} · {:?}", self.family, self.weight)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Typography {
    pub interface: Font<Interface>,
    pub monospace: Font<Monospace>,
}

impl Typography {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// The shipped pairing whose two families these are.
    pub fn pairing(self) -> Option<Pairing> {
        let families = (self.interface.family, self.monospace.family);
        Pairing::ALL.into_iter().find(|pair| pair.families() == families)
    }

    /// The fonts to draw, with the bundled family wherever `available` misses the chosen one.
    pub fn shown(self, available: impl Fn(&str) -> bool) -> Self {
        Self {
            interface: self.interface.shown(&available),
            monospace: self.monospace.shown(&available),
        }
    }
}

impl<F: Family> Font<F> {
    fn shown(self, available: impl Fn(&str) -> bool) -> Self {
        let bundled = F::default();
        if self.family == bundled || available(self.family.name()) {
            self
        } else {
            Self {
                family: bundled,
                ..self
            }
        }
    }
}
