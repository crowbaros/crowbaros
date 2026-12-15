// SPDX-License-Identifier: MIT

mod edits;

use crate::personalization::{Field, Resolved};
pub use edits::{StyleEdits, StyleField};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Style {
    #[default]
    Crowbar,
    Minimal,
    Glass,
    Sharp,
    Soft,
    Classic,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Density {
    Compact,
    #[default]
    Comfortable,
    Spacious,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Size {
    #[default]
    Inherit,
    Small,
    Medium,
    Large,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Border {
    #[default]
    Inherit,
    None,
    Thin,
    Bold,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Corners {
    #[default]
    Inherit,
    Square,
    Rounded,
    Soft,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Shadow {
    #[default]
    Inherit,
    None,
    Soft,
    Deep,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Opacity {
    #[default]
    Inherit,
    Opaque,
    Tinted,
    Glass,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Effects {
    #[default]
    Automatic,
    Full,
    Minimal,
}

impl Size {
    fn pixels(self, inherited: u8, sizes: [u8; 3]) -> u8 {
        match self {
            Self::Inherit => inherited,
            Self::Small => sizes[0],
            Self::Medium => sizes[1],
            Self::Large => sizes[2],
        }
    }
}

/// Desktop geometry and materials, independent of the selected palette.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StyleSettings {
    pub style: Style,
    pub density: Density,
    pub bar_height: Size,
    pub dock_icons: Size,
    pub frame_border: Border,
    pub corners: Corners,
    pub shadow: Shadow,
    pub opacity: Opacity,
    #[serde(default)]
    pub effects: Effects,
}

/// Logical pixels for ordinary desktop surfaces. Opacity is a percentage of the background fill.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SurfaceStyle {
    pub frame_border: u8,
    pub corners: u8,
    pub shadow: u8,
    pub opacity: Resolved<u8>,
    pub bar_height: u8,
    pub dock_icon: u8,
    pub gap: u8,
    pub title_height: u8,
}

impl StyleSettings {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    pub fn resolve(self, translucent: bool) -> SurfaceStyle {
        let effects = self.effects != Effects::Minimal;
        let (frame_border, corners, shadow, opacity) = match self.style {
            Style::Crowbar => (1, 8, 0, 100),
            Style::Minimal => (0, 4, 0, 100),
            Style::Glass => (1, 10, 8, 90),
            Style::Sharp => (1, 0, 0, 100),
            Style::Soft => (0, 14, 12, 100),
            Style::Classic => (2, 2, 4, 100),
        };
        let (gap, dock_icon, title_height, bar_height) = match self.density {
            Density::Compact => (2, 16, 24, 20),
            Density::Comfortable => (4, 20, 28, 24),
            Density::Spacious => (6, 24, 32, 24),
        };
        let locked = match self.opacity {
            Opacity::Inherit => None,
            Opacity::Opaque => Some(100),
            Opacity::Tinted => Some(96),
            Opacity::Glass => Some(90),
        };
        SurfaceStyle {
            frame_border: match self.frame_border {
                Border::Inherit => frame_border,
                Border::None => 0,
                Border::Thin => 1,
                Border::Bold => 2,
            },
            corners: match self.corners {
                Corners::Inherit => corners,
                Corners::Square => 0,
                Corners::Rounded => 8,
                Corners::Soft => 14,
            },
            shadow: match self.shadow {
                _ if !effects => 0,
                Shadow::Inherit => shadow,
                Shadow::None => 0,
                Shadow::Soft => 8,
                Shadow::Deep => 12,
            },
            opacity: Field {
                locked,
                style: Some(opacity),
                fallback: (!(translucent && effects) && locked.unwrap_or(opacity) < 100).then_some(100),
                ..Field::default()
            }
            .resolve(100),
            bar_height: self.bar_height.pixels(bar_height, [20, 22, 24]),
            dock_icon: self.dock_icons.pixels(dock_icon, [16, 20, 24]),
            gap,
            title_height,
        }
    }
}
