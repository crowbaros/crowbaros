// SPDX-License-Identifier: MIT
//! Deterministic dominant colors and accessible semantic palettes from RGBA pixels.
use crate::{
    Appearance, ThemeColors, color::selection_background, contrast_ratio, ensure_contrast, from_rgb, hsl_to_rgb, mix,
    rgb_to_hsl,
};
use std::collections::BTreeMap;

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
    let dark = appearance.is_dark();
    let (hue, saturation, _) = rgb_to_hsl(accent);
    let ground = |low, high| hsl_to_rgb(hue, saturation.min(0.18), if dark { low } else { high });
    let canvas = ground(0.045, 0.97);
    let surface = ground(0.085, 0.94);
    let surface_elevated = ground(0.13, 0.90);
    let text = if dark { 0xffffff } else { 0 };
    let tint = |color| {
        let (h, s, _) = rgb_to_hsl(color);
        hsl_to_rgb(h, s, if dark { 0.75 } else { 0.25 })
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
    fn every_candidate_and_mode_meets_contrast_contract() {
        for appearance in Appearance::ALL {
            for accent in (0..=0xffffff)
                .step_by(8191)
                .chain([0xffffff, 0xff0000, 0x00ff00, 0x0000ff])
            {
                let c = palette_from_accent(accent, appearance);
                for bg in [c.canvas, c.surface, c.surface_elevated] {
                    for fg in [c.text, c.muted, c.accent, c.danger, c.warning, c.success] {
                        assert!(contrast_ratio(fg, bg) >= 4.5, "{fg:x} on {bg:x}");
                    }
                    assert!(contrast_ratio(c.line, bg) >= 3.0);
                    assert!(contrast_ratio(c.focus, bg) >= 3.0);
                }
                assert!(contrast_ratio(c.on_accent, c.accent) >= 4.5);
                for pair in crate::review::checks(&c) {
                    assert!(pair.passes(), "{appearance:?} {accent:06x} {pair}");
                }
                let displayed = crate::preferences::AppearancePreferences::default().display_colors(
                    appearance,
                    &c,
                    Default::default(),
                );
                assert_eq!(displayed.colors, c);
            }
        }
    }
}
