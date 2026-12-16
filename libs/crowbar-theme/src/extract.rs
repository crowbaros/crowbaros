// SPDX-License-Identifier: MIT
//! Deterministic dominant colors and accessible semantic palettes from RGBA pixels.
use crate::{
    Appearance, ThemeColors, color::selection_background, contrast_ratio, ensure_contrast, from_rgb, hsl_to_rgb, mix,
    rgb_to_hsl,
};
use std::collections::BTreeMap;

/// The four offline interpretations of one accent sample.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Study {
    #[default]
    Natural,
    Muted,
    Vivid,
    Monochrome,
}

impl Study {
    pub const ALL: [Self; 4] = [Self::Natural, Self::Muted, Self::Vivid, Self::Monochrome];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Natural => "Natural",
            Self::Muted => "Muted",
            Self::Vivid => "Vivid",
            Self::Monochrome => "Monochrome",
        }
    }

    fn saturation(self, s: f64) -> f64 {
        match self {
            Self::Natural => s,
            Self::Muted => s * 0.38,
            Self::Vivid if s > 0. => s + (1. - s) * 0.65,
            Self::Vivid | Self::Monochrome => 0.,
        }
    }

    /// Resolve a study directly from the original sample, independent of earlier choices.
    pub fn palette(self, accent: u32, appearance: Appearance) -> ThemeColors {
        palette(accent, appearance, self)
    }
}

/// Rank up to eight quantized colors by their alpha-weighted coverage. Ties
/// use RGB order, so identical pixels always produce identical candidates.
/// Transparent pixels contribute nothing. Input is bounded to the wallpaper limit.
pub fn dominant_colors(rgba: &[u8]) -> Result<Vec<u32>, String> {
    if rgba.is_empty() || !rgba.len().is_multiple_of(4) || rgba.len() > crate::wallpaper::MAX_PIXELS as usize * 4 {
        return Err("Expected a bounded, nonempty RGBA image.".into());
    }
    let mut bins = BTreeMap::<u32, (u64, [u64; 3])>::new();
    for pixel in rgba.as_chunks::<4>().0 {
        let weight = u64::from(pixel[3]);
        if weight == 0 {
            continue;
        }
        let key = from_rgb(pixel[0] & 0xe0, pixel[1] & 0xe0, pixel[2] & 0xe0);
        let bin = bins.entry(key).or_default();
        bin.0 += weight;
        for (sum, value) in bin.1.iter_mut().zip(pixel) {
            *sum += u64::from(*value) * weight;
        }
    }
    let mut bins: Vec<_> = bins.into_iter().collect();
    bins.sort_by(|a, b| b.1.0.cmp(&a.1.0).then(a.0.cmp(&b.0)));
    let colors = bins
        .into_iter()
        .take(8)
        .map(|(_, (weight, sum))| {
            from_rgb(
                (sum[0] / weight) as u8,
                (sum[1] / weight) as u8,
                (sum[2] / weight) as u8,
            )
        })
        .collect::<Vec<_>>();
    if colors.is_empty() {
        return Err("The image is entirely transparent.".into());
    }
    Ok(colors)
}

/// Derive a palette around the chosen candidate. Text and status colors
/// reach 4.5:1 on plain and selected surfaces, as do terminal colors on
/// the canvas. The focus and track have at least 3:1 contrast.
pub fn palette_from_accent(accent: u32, appearance: Appearance) -> ThemeColors {
    Study::Natural.palette(accent, appearance)
}

fn palette(accent: u32, appearance: Appearance, study: Study) -> ThemeColors {
    let dark = appearance.is_dark();
    let (hue, saturation, _) = rgb_to_hsl(accent);
    let ground_saturation = study.saturation(saturation.min(0.18)).min(0.28);
    let ground = |low, high| match appearance {
        Appearance::Dark => hsl_to_rgb(hue, ground_saturation, low),
        Appearance::Light => hsl_to_rgb(hue, ground_saturation, high),
        Appearance::WarmPaper => hsl_to_rgb(39., study.saturation(0.52), high - 0.02),
    };
    let canvas = ground(0.045, 0.97);
    let surface = ground(0.085, 0.94);
    let surface_elevated = ground(0.13, 0.90);
    let text = if dark { 0xffffff } else { 0 };
    let tint = |color| {
        let (h, s, _) = rgb_to_hsl(color);
        let lightness = match (study, dark) {
            (Study::Monochrome, _) => {
                let tone = crate::relative_luminance(color).sqrt();
                (if dark { 0.66 } else { 0.09 }) + 0.25 * tone
            }
            (Study::Vivid, true) => 0.68,
            (Study::Vivid, false) => 0.32,
            (_, true) => 0.75,
            (_, false) => 0.25,
        };
        hsl_to_rgb(h, study.saturation(s), lightness)
    };
    let accent = ensure_contrast(tint(accent), surface_elevated, 4.5);
    let line = ensure_contrast(surface_elevated, surface_elevated, 3.);
    let focus = ensure_contrast(mix(accent, text, 0.2), line, 3.);
    let selected = selection_background(surface_elevated, focus);
    let ink = |color| ensure_contrast(tint(color), selected, 4.5);
    let muted = ink(surface);
    let danger = ink(0xe05267);
    let warning = ink(0xdca24a);
    let success = ink(0x48a982);
    let blue = ink(0x608ddd);
    let magenta = ink(0xc66cd5);
    let black = ensure_contrast(surface, canvas, 4.5);
    ThemeColors {
        details: crate::details::Details::LINKED,
        canvas,
        surface,
        surface_elevated,
        text,
        muted,
        line,
        accent,
        on_accent: if contrast_ratio(0, accent) >= 4.5 { 0 } else { 0xffffff },
        focus,
        danger,
        warning,
        success,
        ansi: [
            black, danger, success, warning, blue, magenta, accent, text, muted, danger, success, warning, blue,
            magenta, accent, text,
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ranking_is_deterministic_alpha_weighted_and_rejects_invalid_pixels() {
        let pixels = [255, 0, 0, 255, 0, 0, 255, 255, 255, 0, 0, 255, 0, 255, 0, 0];
        assert_eq!(dominant_colors(&pixels).unwrap(), vec![0xff0000, 0x0000ff]);
        assert_eq!(dominant_colors(&pixels), dominant_colors(&pixels));
        assert!(dominant_colors(&[]).is_err());
        assert!(dominant_colors(&[0; 3]).is_err());
        assert!(dominant_colors(&[0; 4]).is_err());
    }
    #[test]
    fn paper_uses_warm_surfaces_or_their_monochrome_tones() {
        for study in Study::ALL {
            let paper = study.palette(0x3489cd, Appearance::WarmPaper);
            let light = study.palette(0x3489cd, Appearance::Light);
            assert_ne!(paper.canvas, light.canvas);
            for color in [paper.canvas, paper.surface, paper.surface_elevated] {
                let (red, green, blue) = crate::rgb_components(color);
                if study == Study::Monochrome {
                    assert_eq!((red, green), (blue, blue));
                } else {
                    assert!(red > green && green > blue);
                }
            }
        }
    }

    #[test]
    fn every_candidate_and_mode_meets_contrast_contract() {
        for appearance in Appearance::ALL {
            for accent in (0..=0xffffff)
                .step_by(8191)
                .chain([0xffffff, 0xff0000, 0x00ff00, 0x0000ff])
            {
                for study in Study::ALL {
                    let c = study.palette(accent, appearance);
                    for bg in [c.canvas, c.surface, c.surface_elevated] {
                        for fg in [c.text, c.muted, c.accent, c.danger, c.warning, c.success] {
                            assert!(contrast_ratio(fg, bg) >= 4.5, "{fg:x} on {bg:x}");
                        }
                        assert!(contrast_ratio(c.line, bg) >= 3.0);
                        assert!(contrast_ratio(c.focus, bg) >= 3.0);
                    }
                    assert!(contrast_ratio(c.on_accent, c.accent) >= 4.5);
                    for pair in crate::review::checks(&c) {
                        assert!(pair.passes(), "{appearance:?} {study:?} {accent:06x} {pair}");
                    }
                    let displayed = crate::preferences::AppearancePreferences::default().display_colors(
                        appearance,
                        &c,
                        Default::default(),
                    );
                    assert_eq!(displayed.colors, c, "{appearance:?} {study:?} {accent:06x}");
                }
            }
        }
    }
}
