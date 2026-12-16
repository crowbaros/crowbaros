// SPDX-License-Identifier: MIT

use super::formats::{from_oklch, oklch};
use crate::{Appearance, ThemeColors, mix, preferences::AppearancePreferences};

/// Three warmer interpretations of the same palette and tone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Warmth {
    Honey,
    Clay,
    Rosewood,
}

impl Warmth {
    pub const ALL: [Self; 3] = [Self::Honey, Self::Clay, Self::Rosewood];

    pub fn label(self) -> &'static str {
        match self {
            Self::Honey => "Honey",
            Self::Clay => "Clay",
            Self::Rosewood => "Rosewood",
        }
    }

    /// Tint the surfaces and neutral inks, using the readable fallback if the surfaces need replacing.
    pub fn colors(self, tone: Appearance, source: &ThemeColors, keep_accent: bool) -> ThemeColors {
        let readable = |palette: &ThemeColors| {
            AppearancePreferences::default()
                .display_colors(tone, palette, Default::default())
                .colors
        };
        let surfaces = |p: &ThemeColors| [p.canvas, p.surface, p.surface_elevated];
        let proposal = self.tint(tone, source, keep_accent);
        let displayed = readable(&proposal);
        if surfaces(&displayed) == surfaces(&proposal) {
            displayed
        } else {
            readable(&self.tint(tone, &displayed, keep_accent))
        }
    }

    fn tint(self, tone: Appearance, source: &ThemeColors, keep_accent: bool) -> ThemeColors {
        let (hue, chroma, shift) = match self {
            Self::Honey => (83., 0.037, 0.018),
            Self::Clay => (39., 0.054, -0.008),
            Self::Rosewood => (354., 0.048, -0.042),
        };
        let tint = |rgb, c, delta: f64| {
            let [lightness, _, _] = oklch(rgb);
            let warm = from_oklch((lightness + delta).clamp(0., 1.), c, hue);
            mix(rgb, warm.rgb, 0.85)
        };
        let ground = |rgb| {
            let [l, _, _] = oklch(rgb);
            let midpoint = if tone.is_dark() { 0.24 } else { 0.94 };
            tint(rgb, chroma, shift + (midpoint - l) * 0.25)
        };
        let mut colors = source.clone();
        colors.canvas = ground(source.canvas);
        colors.surface = ground(source.surface);
        colors.surface_elevated = ground(source.surface_elevated);
        colors.text = tint(source.text, 0.018, 0.);
        colors.muted = tint(source.muted, 0.028, 0.);
        colors.line = tint(source.line, chroma, 0.);
        colors.focus = tint(source.focus, 0.09, 0.);
        if !keep_accent {
            colors.accent = tint(source.accent, 0.14, 0.);
            colors.on_accent = tint(source.on_accent, 0.025, 0.);
        }
        colors
    }
}
