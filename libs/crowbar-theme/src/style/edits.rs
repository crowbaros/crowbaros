// SPDX-License-Identifier: MIT

use super::{Border, Corners, Density, Size, Style, StyleSettings};
use crate::json::present;
use serde::{Deserialize, Serialize};

/// One independent setting that a command or a control names.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum StyleField {
    Style,
    Density,
    Corners,
    FrameBorder,
    BarAndDock,
}

impl StyleField {
    pub const ALL: [Self; 5] = [
        Self::Style,
        Self::Density,
        Self::Corners,
        Self::FrameBorder,
        Self::BarAndDock,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Style => "Style",
            Self::Density => "Density",
            Self::Corners => "Corners",
            Self::FrameBorder => "Window borders",
            Self::BarAndDock => "Bar and dock size",
        }
    }

    pub fn value(self, settings: StyleSettings) -> &'static str {
        match self {
            Self::Style => match settings.style {
                Style::Crowbar => "Crowbar",
                Style::Minimal => "Minimal",
                Style::Sharp => "Sharp",
                Style::Soft => "Soft",
            },
            Self::Density => match settings.density {
                Density::Compact => "Compact",
                Density::Comfortable => "Comfortable",
                Density::Spacious => "Spacious",
            },
            Self::BarAndDock => match settings.bar_and_dock {
                Size::Inherit => "Inherit",
                Size::Small => "Small",
                Size::Medium => "Medium",
                Size::Large => "Large",
            },
            Self::FrameBorder => match settings.frame_border {
                Border::Inherit => "Inherit",
                Border::None => "None",
                Border::Thin => "Thin",
                Border::Bold => "Bold",
            },
            Self::Corners => match settings.corners {
                Corners::Inherit => "Inherit",
                Corners::Square => "Square",
                Corners::Rounded => "Rounded",
                Corners::Soft => "Soft",
            },
        }
    }
}

/// Only the settings a change names are written.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct StyleEdits {
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "present")]
    pub style: Option<Style>,
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "present")]
    pub density: Option<Density>,
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "present")]
    pub corners: Option<Corners>,
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "present")]
    pub frame_border: Option<Border>,
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "present")]
    pub bar_and_dock: Option<Size>,
}

impl StyleEdits {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    pub fn apply(self, target: &mut StyleSettings) {
        if let Some(value) = self.style {
            target.style = value;
        }
        if let Some(value) = self.density {
            target.density = value;
        }
        if let Some(value) = self.frame_border {
            target.frame_border = value;
        }
        if let Some(value) = self.corners {
            target.corners = value;
        }
        if let Some(value) = self.bar_and_dock {
            target.bar_and_dock = value;
        }
    }
}
