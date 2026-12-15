// SPDX-License-Identifier: MIT

mod edits;

use crate::personalization::{Field, Resolved};
pub use edits::{FontEdits, Reset};
use serde::{Deserialize, Serialize};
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

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Size {
    Small,
    #[default]
    Medium,
    Large,
}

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
#[serde(deny_unknown_fields)]
pub struct Font<F> {
    pub family: F,
    pub size: Size,
    pub weight: Weight,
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
        write!(f, "{} · {:?} · {:?}", self.family, self.size, self.weight)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FontPair {
    pub interface: Option<Font<Interface>>,
    pub monospace: Option<Font<Monospace>>,
}

impl FontPair {
    pub fn pair(&mut self, pairing: Pairing) {
        let (interface, monospace) = pairing.families();
        self.interface.get_or_insert_default().family = interface;
        self.monospace.get_or_insert_default().family = monospace;
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Typography {
    pub adjustment: FontPair,
    pub locked: FontPair,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ResolvedFonts {
    pub interface: Resolved<Font<Interface>>,
    pub monospace: Resolved<Font<Monospace>>,
}

impl ResolvedFonts {
    pub fn pairing(self) -> Option<Pairing> {
        let families = (self.interface.choice.family, self.monospace.choice.family);
        Pairing::ALL.into_iter().find(|pair| pair.families() == families)
    }
}

impl Typography {
    pub fn requested(self) -> ResolvedFonts {
        self.resolve(|_, _| true)
    }

    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    pub fn resolve(self, available: impl Fn(&str, Weight) -> bool) -> ResolvedFonts {
        ResolvedFonts {
            interface: resolve(
                self.locked.interface,
                self.adjustment.interface,
                Interface::name,
                &available,
            ),
            monospace: resolve(
                self.locked.monospace,
                self.adjustment.monospace,
                Monospace::name,
                &available,
            ),
        }
    }
}

fn resolve<F: Copy + Default + Eq>(
    locked: Option<Font<F>>,
    adjustment: Option<Font<F>>,
    name: fn(F) -> &'static str,
    available: &impl Fn(&str, Weight) -> bool,
) -> Resolved<Font<F>> {
    let choice = locked.or(adjustment).unwrap_or_default();
    let bundled = F::default();
    let missing = choice.family != bundled && !available(name(choice.family), choice.weight);
    Field {
        locked,
        adjustment,
        fallback: missing.then_some(Font {
            family: bundled,
            ..choice
        }),
        ..Field::default()
    }
    .resolve(Font::default())
}
