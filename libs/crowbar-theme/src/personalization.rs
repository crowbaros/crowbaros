// SPDX-License-Identifier: MIT

use serde::{Deserialize, Deserializer, Serialize};

pub(crate) fn present<'de, D: Deserializer<'de>, T: Deserialize<'de>>(deserializer: D) -> Result<Option<T>, D::Error> {
    T::deserialize(deserializer).map(Some)
}

/// The reason for a selected or displayed appearance value.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Source {
    Protected,
    Accessibility,
    Studio,
    Fallback,
    Locked,
    App,
    Profile,
    Adjustment,
    Style,
    Variant,
    Author,
    Default,
}

impl Source {
    pub fn label(self) -> &'static str {
        match self {
            Self::Protected => "Protected surface",
            Self::Accessibility => "Adjusted for contrast",
            Self::Studio => "Studio Mode",
            Self::Fallback => "Display fallback",
            Self::Locked => "Locked across themes",
            Self::App => "App preference",
            Self::Profile => "Profile",
            Self::Adjustment => "This theme",
            Self::Style => "Style",
            Self::Variant => "Variant",
            Self::Author => "Theme default",
            Self::Default => "CrowbarOS default",
        }
    }
}

/// Inputs for one field. Supply a style only for geometry and materials.
#[derive(Clone, Debug, Default)]
pub struct Field<T> {
    pub protected: Option<T>,
    pub accessibility: Option<T>,
    pub studio: Option<T>,
    pub fallback: Option<T>,
    pub locked: Option<T>,
    pub app: Option<T>,
    pub profile: Option<T>,
    pub adjustment: Option<T>,
    pub style: Option<T>,
    pub variant: Option<T>,
    pub author: Option<T>,
}

/// The displayed value and the choice retained beneath any temporary presentation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Resolved<T> {
    pub value: T,
    pub source: Source,
    pub choice: T,
    pub choice_source: Source,
}

impl Resolved<Accent> {
    pub(crate) fn readable_on(mut self, colors: &crate::ThemeColors) -> Self {
        if self.source == self.choice_source && self.source != Source::Author {
            self.value = self.choice.readable(colors);
            if self.value != self.choice {
                self.source = Source::Accessibility;
            }
        }
        self
    }

    pub fn explanation(self) -> String {
        let selected = format!("{} · {}", self.choice, self.choice_source.label());
        if self.source == self.choice_source {
            return selected;
        }
        format!("{} · {} (keeps {selected})", self.value, self.source.label())
    }
}

impl<T: Clone> Field<T> {
    /// Resolve one field without changing any of its inputs.
    pub fn resolve(&self, default: T) -> Resolved<T> {
        let first = |(source, value): (Source, &Option<T>)| value.clone().map(|v| (source, v));
        let display = [
            (Source::Protected, &self.protected),
            (Source::Accessibility, &self.accessibility),
            (Source::Studio, &self.studio),
            (Source::Fallback, &self.fallback),
        ]
        .into_iter()
        .find_map(first);
        let (choice_source, choice) = [
            (Source::Locked, &self.locked),
            (Source::App, &self.app),
            (Source::Profile, &self.profile),
            (Source::Adjustment, &self.adjustment),
            (Source::Style, &self.style),
            (Source::Variant, &self.variant),
            (Source::Author, &self.author),
        ]
        .into_iter()
        .find_map(first)
        .unwrap_or((Source::Default, default));
        let (source, value) = display.unwrap_or_else(|| (choice_source, choice.clone()));
        Resolved {
            value,
            source,
            choice,
            choice_source,
        }
    }
}

/// A 24-bit sRGB accent serialized as a six-digit hex color.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Accent(#[serde(with = "crate::color::hex_rgb")] u32);

impl std::str::FromStr for Accent {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        crate::parse_hex(text).map(Self)
    }
}

impl std::fmt::Display for Accent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&crate::hex(self.0))
    }
}

impl Accent {
    pub fn adjustment_label(adjustment: Option<Self>) -> String {
        let color = adjustment.map_or_else(|| "Inherited".to_owned(), |value| value.to_string());
        format!("This theme: {color}")
    }

    pub(crate) fn from_color(rgb: u32) -> Self {
        Self(rgb)
    }

    pub const fn from_rgb(red: u8, green: u8, blue: u8) -> Self {
        Self(crate::from_rgb(red, green, blue))
    }

    pub fn rgb(self) -> u32 {
        self.0
    }

    pub(crate) fn readable(self, colors: &crate::ThemeColors) -> Self {
        let surfaces = [colors.canvas, colors.surface, colors.surface_elevated];
        let contrast = |ink| {
            surfaces
                .into_iter()
                .map(|bg| crate::contrast_ratio(ink, bg))
                .fold(21., f64::min)
        };
        let mut best = self.0;
        let mut minimum = contrast(best);
        if minimum >= 4.5 {
            return self;
        }
        let repairs = surfaces
            .into_iter()
            .map(|bg| crate::ensure_contrast(self.0, bg, 4.5))
            .chain([colors.accent]);
        let grays = (0..=255).map(|v| crate::from_rgb(v, v, v));
        for ink in repairs.chain(grays) {
            let score = contrast(ink);
            if score >= 4.5 {
                return Self(ink);
            }
            if score > minimum {
                best = ink;
                minimum = score;
            }
        }
        Self(best)
    }
}

/// The selected design's adjustment and the independent cross-theme lock.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Accents {
    pub adjustment: Option<Accent>,
    pub locked: Option<Accent>,
}

impl From<Accents> for Field<Accent> {
    fn from(value: Accents) -> Self {
        Self {
            locked: value.locked,
            adjustment: value.adjustment,
            ..Self::default()
        }
    }
}

impl Field<Accent> {
    pub(crate) fn requested_accent(mut self, colors: &crate::ThemeColors, studio: bool) -> Resolved<Accent> {
        let default = Accent(colors.accent);
        self.author.get_or_insert(default);
        if studio {
            self.studio = Some(Accent(crate::ThemeColors::studio_neutral().accent));
        }
        self.resolve(default)
    }
}

impl Accents {
    pub fn resolve(self, colors: &crate::ThemeColors, studio: bool) -> Resolved<Accent> {
        Field::from(self).requested_accent(colors, studio).readable_on(colors)
    }

    pub fn colors(self, colors: &crate::ThemeColors, studio: bool) -> crate::ThemeColors {
        if studio {
            return crate::ThemeColors::studio_neutral();
        }
        let mut result = colors.clone();
        if self != Self::default() {
            result.accent = self.resolve(colors, false).value.rgb();
            result.on_accent = crate::ensure_contrast(colors.on_accent, result.accent, 4.5);
        }
        result
    }
}
