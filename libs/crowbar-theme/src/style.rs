// SPDX-License-Identifier: MIT

mod edits;

pub use edits::{StyleEdits, StyleField};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Style {
    #[default]
    Crowbar,
    Sharp,
    Soft,
    Minimal,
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

/// Desktop geometry, independent of the selected palette.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct StyleSettings {
    pub style: Style,
    pub density: Density,
    pub corners: Corners,
    pub frame_border: Border,
    pub bar_and_dock: Size,
}

/// Logical pixels for ordinary desktop surfaces.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SurfaceStyle {
    pub frame_border: u8,
    pub corners: u8,
    pub shadow: u8,
    pub bar_height: u8,
    pub dock_icon: u8,
    pub gap: u8,
}

impl Default for SurfaceStyle {
    fn default() -> Self {
        StyleSettings::default().resolve()
    }
}

impl SurfaceStyle {
    /// How wide an item of the dock is.
    pub fn dock_slot(self) -> u8 {
        self.dock_icon + 16
    }

    /// How tall an item of the dock is, with the mark under its icon.
    pub fn dock_row(self) -> u8 {
        self.dock_icon + 12
    }

    /// What the dock reserves along the bottom of a display.
    pub fn dock_height(self) -> u8 {
        self.dock_row() + 16
    }
}

impl StyleSettings {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    pub fn resolve(self) -> SurfaceStyle {
        let (frame_border, corners, shadow) = match self.style {
            Style::Crowbar => (1, 8, 0),
            Style::Sharp => (2, 0, 0),
            Style::Soft => (0, 14, 12),
            Style::Minimal => (0, 4, 0),
        };
        let (gap, inherited) = match self.density {
            Density::Compact => (2, Size::Small),
            Density::Comfortable => (4, Size::Medium),
            Density::Spacious => (6, Size::Large),
        };
        let size = match self.bar_and_dock {
            Size::Inherit => inherited,
            chosen => chosen,
        };
        let (bar_height, dock_icon) = match size {
            Size::Small => (20, 16),
            Size::Inherit | Size::Medium => (24, 20),
            Size::Large => (28, 26),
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
            shadow,
            bar_height,
            dock_icon,
            gap,
        }
    }
}
