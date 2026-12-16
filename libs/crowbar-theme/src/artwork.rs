// SPDX-License-Identifier: MIT
//! Declarative, offline wallpaper studies with a snapshot of the authored palette.

use crate::{ThemeColors, color::Rgb};
use serde::{
    Deserialize, Serialize,
    de::{self, DeserializeSeed},
};
use std::path::Path;

pub const MAX_RECIPE_BYTES: u64 = 1024;
pub const EXTENSION: &str = "cbart";

pub fn is_recipe(path: &Path) -> bool {
    path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case(EXTENSION))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Generator {
    Gradient,
    Geometry,
    Contours,
    Landscape,
    Grain,
    Waves,
    Patterns,
}

impl Generator {
    pub const ALL: [Self; 7] = [
        Self::Gradient,
        Self::Geometry,
        Self::Contours,
        Self::Landscape,
        Self::Grain,
        Self::Waves,
        Self::Patterns,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Gradient => "Gradient",
            Self::Geometry => "Geometry",
            Self::Contours => "Contours",
            Self::Landscape => "Landscape",
            Self::Grain => "Grain",
            Self::Waves => "Waves",
            Self::Patterns => "Patterns",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Composition {
    Left,
    Center,
    Right,
}

impl Composition {
    pub const ALL: [Self; 3] = [Self::Left, Self::Center, Self::Right];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Left => "Left",
            Self::Center => "Center",
            Self::Right => "Right",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Level {
    Low,
    Medium,
    High,
}

impl Level {
    pub const ALL: [Self; 3] = [Self::Low, Self::Medium, Self::High];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Low => "Low",
            Self::Medium => "Medium",
            Self::High => "High",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    pub generator: Generator,
    pub seed: u32,
    pub composition: Composition,
    pub contrast: Level,
    pub complexity: Level,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            generator: Generator::Landscape,
            seed: 37,
            composition: Composition::Right,
            contrast: Level::Medium,
            complexity: Level::Medium,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Inks {
    pub(crate) canvas: Rgb,
    pub(crate) text: Rgb,
    pub(crate) accent: Rgb,
    pub(crate) blue: Rgb,
    pub(crate) magenta: Rgb,
    pub(crate) gold: Rgb,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Recipe {
    version: u8,
    pub settings: Settings,
    pub(crate) colors: Inks,
}

impl<'de> Deserialize<'de> for Recipe {
    fn deserialize<D: de::Deserializer<'de>>(decoder: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Document {
            version: u8,
            settings: Settings,
            colors: Inks,
        }
        let value = crate::json::Unique(&mut String::new()).deserialize(decoder)?;
        if !value["settings"].is_object()
            || !value["colors"].as_object().is_some_and(|colors| {
                colors.values().all(|ink| {
                    ink.as_str()
                        .is_some_and(|text| text.len() == 7 && text.starts_with('#'))
                })
            })
        {
            return Err(de::Error::custom("Expected wallpaper settings and #rrggbb colors."));
        }
        let Document {
            version,
            settings,
            colors,
        } = Document::deserialize(value).map_err(de::Error::custom)?;
        if version != 1 {
            return Err(de::Error::custom("Unsupported wallpaper recipe version."));
        }
        Ok(Self {
            version,
            settings,
            colors,
        })
    }
}

impl Recipe {
    pub const fn new(settings: Settings, palette: &ThemeColors) -> Self {
        Self {
            version: 1,
            settings,
            colors: Inks {
                canvas: Rgb::from_color(palette.canvas),
                text: Rgb::from_color(palette.text),
                accent: Rgb::from_color(palette.accent),
                blue: Rgb::from_color(palette.ansi[4]),
                magenta: Rgb::from_color(palette.ansi[5]),
                gold: Rgb::from_color(palette.warning),
            },
        }
    }

    /// The six captured sRGB inks in canvas, text, accent, blue, magenta and gold order.
    pub fn swatches(&self) -> [u32; 6] {
        let inks = self.colors;
        [inks.canvas, inks.text, inks.accent, inks.blue, inks.magenta, inks.gold].map(Rgb::rgb)
    }

    pub fn encode(&self) -> Result<Vec<u8>, String> {
        serde_json::to_vec(self).map_err(|_| "Cannot encode this wallpaper.".to_owned())
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, String> {
        if bytes.len() as u64 > MAX_RECIPE_BYTES {
            return Err("Wallpaper recipe exceeds 1 KiB.".into());
        }
        serde_json::from_slice(bytes).map_err(|_| "Invalid wallpaper recipe. Choose a version 1 recipe.".to_owned())
    }
}
