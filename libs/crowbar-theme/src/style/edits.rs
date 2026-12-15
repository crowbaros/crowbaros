// SPDX-License-Identifier: MIT

use super::{Border, Corners, Density, Effects, Opacity, Shadow, Size, Style, StyleSettings};
use serde::{Deserialize, Deserializer, Serialize};

/// One independent setting for conflict detection, selective Undo and inspection.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum StyleField {
    Style,
    Density,
    BarHeight,
    DockIcons,
    FrameBorder,
    Corners,
    Shadow,
    Opacity,
    Effects,
}

impl StyleField {
    pub const ALL: [Self; 9] = [
        Self::Style,
        Self::Density,
        Self::BarHeight,
        Self::DockIcons,
        Self::FrameBorder,
        Self::Corners,
        Self::Shadow,
        Self::Opacity,
        Self::Effects,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Style => "Style",
            Self::Density => "Density",
            Self::BarHeight => "Bar height",
            Self::DockIcons => "Dock icons",
            Self::FrameBorder => "Frame border",
            Self::Corners => "Corners",
            Self::Shadow => "Shadow",
            Self::Opacity => "Opacity",
            Self::Effects => "Effects",
        }
    }

    pub fn value(self, settings: StyleSettings) -> &'static str {
        match self {
            Self::Style => match settings.style {
                Style::Crowbar => "Crowbar",
                Style::Minimal => "Minimal",
                Style::Glass => "Glass",
                Style::Sharp => "Sharp",
                Style::Soft => "Soft",
                Style::Classic => "Classic",
            },
            Self::Density => match settings.density {
                Density::Compact => "Compact",
                Density::Comfortable => "Comfortable",
                Density::Spacious => "Spacious",
            },
            Self::BarHeight => match settings.bar_height {
                Size::Inherit => "Inherit",
                Size::Small => "Small",
                Size::Medium => "Medium",
                Size::Large => "Large",
            },
            Self::DockIcons => match settings.dock_icons {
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
            Self::Shadow => match settings.shadow {
                Shadow::Inherit => "Inherit",
                Shadow::None => "None",
                Shadow::Soft => "Soft",
                Shadow::Deep => "Deep",
            },
            Self::Opacity => match settings.opacity {
                Opacity::Inherit => "Inherit",
                Opacity::Opaque => "Opaque",
                Opacity::Tinted => "Tinted",
                Opacity::Glass => "Glass",
            },
            Self::Effects => match settings.effects {
                Effects::Automatic => "Automatic",
                Effects::Full => "Full",
                Effects::Minimal => "Minimal",
            },
        }
    }
}

fn present<'de, D: Deserializer<'de>, T: Deserialize<'de>>(deserializer: D) -> Result<Option<T>, D::Error> {
    T::deserialize(deserializer).map(Some)
}

/// Only settings named by an action or changed by a draft are written.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct StyleEdits {
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "present")]
    pub style: Option<Style>,
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "present")]
    pub density: Option<Density>,
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "present")]
    pub bar_height: Option<Size>,
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "present")]
    pub dock_icons: Option<Size>,
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "present")]
    pub frame_border: Option<Border>,
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "present")]
    pub corners: Option<Corners>,
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "present")]
    pub shadow: Option<Shadow>,
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "present")]
    pub opacity: Option<Opacity>,
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "present")]
    pub effects: Option<Effects>,
}

impl StyleEdits {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    pub fn fields(self) -> impl Iterator<Item = StyleField> {
        [
            self.style.map(|_| StyleField::Style),
            self.density.map(|_| StyleField::Density),
            self.bar_height.map(|_| StyleField::BarHeight),
            self.dock_icons.map(|_| StyleField::DockIcons),
            self.frame_border.map(|_| StyleField::FrameBorder),
            self.corners.map(|_| StyleField::Corners),
            self.shadow.map(|_| StyleField::Shadow),
            self.opacity.map(|_| StyleField::Opacity),
            self.effects.map(|_| StyleField::Effects),
        ]
        .into_iter()
        .flatten()
    }

    pub(crate) fn between(from: StyleSettings, to: StyleSettings) -> Self {
        Self {
            style: (from.style != to.style).then_some(to.style),
            density: (from.density != to.density).then_some(to.density),
            bar_height: (from.bar_height != to.bar_height).then_some(to.bar_height),
            dock_icons: (from.dock_icons != to.dock_icons).then_some(to.dock_icons),
            frame_border: (from.frame_border != to.frame_border).then_some(to.frame_border),
            corners: (from.corners != to.corners).then_some(to.corners),
            shadow: (from.shadow != to.shadow).then_some(to.shadow),
            opacity: (from.opacity != to.opacity).then_some(to.opacity),
            effects: (from.effects != to.effects).then_some(to.effects),
        }
    }

    pub fn apply(self, target: &mut StyleSettings) {
        if let Some(value) = self.style {
            target.style = value;
        }
        if let Some(value) = self.density {
            target.density = value;
        }
        if let Some(value) = self.bar_height {
            target.bar_height = value;
        }
        if let Some(value) = self.dock_icons {
            target.dock_icons = value;
        }
        if let Some(value) = self.frame_border {
            target.frame_border = value;
        }
        if let Some(value) = self.corners {
            target.corners = value;
        }
        if let Some(value) = self.shadow {
            target.shadow = value;
        }
        if let Some(value) = self.opacity {
            target.opacity = value;
        }
        if let Some(value) = self.effects {
            target.effects = value;
        }
    }

    pub(crate) fn with_defaults(self, other: Self) -> Self {
        Self {
            style: self.style.or(other.style),
            density: self.density.or(other.density),
            bar_height: self.bar_height.or(other.bar_height),
            dock_icons: self.dock_icons.or(other.dock_icons),
            frame_border: self.frame_border.or(other.frame_border),
            corners: self.corners.or(other.corners),
            shadow: self.shadow.or(other.shadow),
            opacity: self.opacity.or(other.opacity),
            effects: self.effects.or(other.effects),
        }
    }

    pub(crate) fn exclude_overlaps(&mut self, other: Self) -> Vec<StyleField> {
        let mut conflicts = Vec::new();
        if other.style.is_some() && self.style.take().is_some() {
            conflicts.push(StyleField::Style);
        }
        if other.density.is_some() && self.density.take().is_some() {
            conflicts.push(StyleField::Density);
        }
        if other.bar_height.is_some() && self.bar_height.take().is_some() {
            conflicts.push(StyleField::BarHeight);
        }
        if other.dock_icons.is_some() && self.dock_icons.take().is_some() {
            conflicts.push(StyleField::DockIcons);
        }
        if other.frame_border.is_some() && self.frame_border.take().is_some() {
            conflicts.push(StyleField::FrameBorder);
        }
        if other.corners.is_some() && self.corners.take().is_some() {
            conflicts.push(StyleField::Corners);
        }
        if other.shadow.is_some() && self.shadow.take().is_some() {
            conflicts.push(StyleField::Shadow);
        }
        if other.opacity.is_some() && self.opacity.take().is_some() {
            conflicts.push(StyleField::Opacity);
        }
        if other.effects.is_some() && self.effects.take().is_some() {
            conflicts.push(StyleField::Effects);
        }
        conflicts
    }
}
