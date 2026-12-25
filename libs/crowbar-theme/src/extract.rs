// SPDX-License-Identifier: MIT
//! Deterministic dominant colors and accessible semantic palettes from RGBA pixels.
use crate::{
    Appearance, ThemeColors,
    color::{oklch, selection_background},
    contrast_ratio, ensure_contrast, from_rgb, hsl_to_rgb, mix, rgb_to_hsl,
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

const CHOICES: usize = 8;
const GRAY: f64 = 0.03;
const NOTICED: f64 = 0.003;

/// Up to eight colors of a picture that a person can tell apart, the most telling first: vivid
/// hues, each once, ranked by how strong they are and how much they cover, then grays. A detail too
/// small to notice is left out unless there is nothing else. Ties use RGB order, so identical pixels
/// always produce identical colors. Transparent pixels contribute nothing. Input is bounded to the
/// wallpaper limit.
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
    let total: u64 = bins.values().map(|(weight, _)| weight).sum();
    if total == 0 {
        return Err("The image is entirely transparent.".into());
    }
    let mut shades: Vec<_> = bins
        .into_values()
        .map(|(weight, sum)| {
            let [r, g, b] = sum.map(|channel| (channel / weight) as u8);
            let color = from_rgb(r, g, b);
            let [_, chroma, hue] = oklch(color);
            (weight as f64 / total as f64, color, (chroma, hue))
        })
        .collect();
    let strength = |share: f64, chroma: f64| {
        if chroma < GRAY {
            share * 1e-6
        } else {
            share * chroma * chroma
        }
    };
    let first = |a: f64, b: f64, one: u32, other: u32| b.total_cmp(&a).then(one.cmp(&other));
    shades.sort_by(|a, b| first(strength(a.0, a.2.0), strength(b.0, b.2.0), a.1, b.1));
    let mut found: Vec<(f64, u32, (f64, f64))> = Vec::new();
    for &(_, color, look) in &shades {
        if !found.iter().any(|(_, _, other)| one_hue(*other, look)) {
            let cover: f64 = shades
                .iter()
                .filter(|shade| one_hue(shade.2, look))
                .map(|shade| shade.0)
                .sum();
            found.push((cover, color, look));
        }
    }
    if found.iter().any(|(cover, ..)| *cover >= NOTICED) {
        found.retain(|(cover, ..)| *cover >= NOTICED);
    }
    let rank = |cover: f64, chroma: f64| {
        if chroma < GRAY {
            cover * 1e-6
        } else {
            cover.cbrt() * chroma
        }
    };
    found.sort_by(|a, b| first(rank(a.0, a.2.0), rank(b.0, b.2.0), a.1, b.1));
    Ok(found.into_iter().take(CHOICES).map(|(_, color, _)| color).collect())
}

fn one_hue((a, from): (f64, f64), (b, to): (f64, f64)) -> bool {
    let turn = (from - to).abs();
    a.max(b) < GRAY || (a.min(b) >= GRAY && turn.min(360. - turn) < 20.)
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
    let ground = |low, high| hsl_to_rgb(hue, ground_saturation, if dark { low } else { high });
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
    fn a_small_vivid_streak_leads_a_dark_picture_and_near_shades_count_once() {
        let mut pixels = Vec::new();
        for (count, [r, g, b]) in [
            (880, [4, 7, 10]),
            (60, [6, 40, 52]),
            (40, [10, 90, 112]),
            (20, [70, 215, 235]),
        ] {
            pixels.extend([r, g, b, 255].repeat(count));
        }
        let colors = dominant_colors(&pixels).unwrap();
        assert_eq!(colors[0], 0x46d7eb);
        assert_eq!(colors.len(), 2, "{colors:06x?}");
    }

    proptest::proptest! {
        #[test]
        fn the_colors_of_a_picture_come_from_it_and_never_look_alike(
            pixels in proptest::collection::vec(proptest::array::uniform4(0u8..), 1..200),
        ) {
            let solid = pixels.iter().any(|pixel| pixel[3] > 0);
            let found = dominant_colors(pixels.as_flattened());
            proptest::prop_assert_eq!(found.is_ok(), solid);
            let looks: Vec<_> = found.unwrap_or_default().into_iter().map(|color| {
                let [_, chroma, hue] = oklch(color);
                (chroma, hue)
            }).collect();
            proptest::prop_assert!(looks.len() <= CHOICES && looks.is_empty() != solid);
            for (index, look) in looks.iter().enumerate() {
                proptest::prop_assert!(!looks[..index].iter().any(|other| one_hue(*other, *look)));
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
                    let displayed = crate::accessibility::display_colors(appearance, &c);
                    assert_eq!(displayed.colors, c, "{appearance:?} {study:?} {accent:06x}");
                }
            }
        }
    }
}
