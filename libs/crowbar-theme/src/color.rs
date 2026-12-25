// SPDX-License-Identifier: MIT
//! Color conversion, hex serialization, and WCAG 2.1 contrast utilities.

use serde::{Deserialize, Deserializer, Serialize, Serializer, de};
use std::sync::LazyLock;

/// A 24-bit sRGB color serialized as a six-digit hex color.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Rgb(#[serde(with = "hex_rgb")] u32);

impl std::str::FromStr for Rgb {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        crate::parse_hex(text).map(Self)
    }
}

impl std::fmt::Display for Rgb {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&crate::hex(self.0))
    }
}

impl Rgb {
    pub const fn from_color(rgb: u32) -> Self {
        Self(mask_rgb(rgb))
    }

    pub const fn from_rgb(red: u8, green: u8, blue: u8) -> Self {
        Self(crate::from_rgb(red, green, blue))
    }

    pub const fn rgb(self) -> u32 {
        self.0
    }
}

/// Mask a color to 24-bit RGB (`0xRRGGBB`).
#[inline]
pub const fn mask_rgb(color: u32) -> u32 {
    color & 0x00ff_ffff
}

/// Extract `(r, g, b)` components from a `0xRRGGBB` color.
#[inline]
pub const fn rgb_components(color: u32) -> (u8, u8, u8) {
    (
        ((color >> 16) & 0xff) as u8,
        ((color >> 8) & 0xff) as u8,
        (color & 0xff) as u8,
    )
}

/// Pack `(r, g, b)` components into a `0xRRGGBB` color.
#[inline]
pub const fn from_rgb(r: u8, g: u8, b: u8) -> u32 {
    ((r as u32) << 16) | ((g as u32) << 8) | (b as u32)
}

/// Format a `0xRRGGBB` color as a lowercase `"#rrggbb"` string.
pub fn hex(color: u32) -> String {
    format!("#{:06x}", mask_rgb(color))
}

/// Format a `0xRRGGBB` color as a lowercase 6-digit hex string without `#` (for Foot INI).
pub fn hex_bare(color: u32) -> String {
    format!("{:06x}", mask_rgb(color))
}

/// Parse a `"#rrggbb"` or `"rrggbb"` hex string (case-insensitive) into `0xRRGGBB`.
pub fn parse_hex(input: &str) -> Result<u32, String> {
    let trimmed = input.trim();
    let digits = trimmed.strip_prefix('#').unwrap_or(trimmed);
    if digits.len() != 6 || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(format!(
            "Invalid hex color '{input}': expected 6 hex digits like #rrggbb."
        ));
    }
    u32::from_str_radix(digits, 16).map_err(|e| format!("Invalid hex color '{input}': {e}"))
}

/// Convert `0xRRGGBB` to `(hue_deg [0, 360), saturation [0, 1], lightness [0, 1])`.
pub fn rgb_to_hsl(color: u32) -> (f64, f64, f64) {
    let (r, g, b) = rgb_components(color);
    let rf = f64::from(r) / 255.0;
    let gf = f64::from(g) / 255.0;
    let bf = f64::from(b) / 255.0;

    let max = rf.max(gf).max(bf);
    let min = rf.min(gf).min(bf);
    let delta = max - min;
    let l = f64::midpoint(max, min);

    if delta <= 1e-9 {
        return (0.0, 0.0, l);
    }

    let s = if l < 0.5 {
        delta / (max + min)
    } else {
        delta / (2.0 - max - min)
    };

    let mut h = if (max - rf).abs() <= 1e-9 {
        ((gf - bf) / delta) % 6.0
    } else if (max - gf).abs() <= 1e-9 {
        (bf - rf) / delta + 2.0
    } else {
        (rf - gf) / delta + 4.0
    };
    h *= 60.0;
    if h < 0.0 {
        h += 360.0;
    }

    (h, s.clamp(0.0, 1.0), l.clamp(0.0, 1.0))
}

/// Convert HSL (`hue_deg`, `saturation`, `lightness`) to `0xRRGGBB`.
pub fn hsl_to_rgb(h: f64, s: f64, l: f64) -> u32 {
    let h = h.rem_euclid(360.0);
    let s = s.clamp(0.0, 1.0);
    let l = l.clamp(0.0, 1.0);

    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let m = l - c * 0.5;

    let (r1, g1, b1) = match h {
        h if h < 60.0 => (c, x, 0.0),
        h if h < 120.0 => (x, c, 0.0),
        h if h < 180.0 => (0.0, c, x),
        h if h < 240.0 => (0.0, x, c),
        h if h < 300.0 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };

    let to_u8 = |v: f64| ((v + m).clamp(0.0, 1.0) * 255.0).round() as u8;
    from_rgb(to_u8(r1), to_u8(g1), to_u8(b1))
}

/// Linearly blend two RGB colors (`t = 0.0` returns `a`, `t = 1.0` returns `b`).
pub fn mix(a: u32, b: u32, t: f64) -> u32 {
    let t = t.clamp(0.0, 1.0);
    let (ar, ag, ab) = rgb_components(a);
    let (br, bg, bb) = rgb_components(b);
    let blend = |x: u8, y: u8| {
        (f64::from(x) + (f64::from(y) - f64::from(x)) * t)
            .round()
            .clamp(0.0, 255.0) as u8
    };
    from_rgb(blend(ar, br), blend(ag, bg), blend(ab, bb))
}

/// Alpha channel of the focus tint drawn behind a selected row.
pub const SELECTION_ALPHA: u8 = 0x24;

pub fn selection_background(ground: u32, focus: u32) -> u32 {
    mix(ground, focus, f64::from(SELECTION_ALPHA) / 255.)
}

static LINEAR_CHANNELS: LazyLock<[f64; 256]> = LazyLock::new(|| {
    std::array::from_fn(|channel| {
        let s = channel as f64 / 255.;
        if s <= 0.04045 {
            s / 12.92
        } else {
            ((s + 0.055) / 1.055).powf(2.4)
        }
    })
});

pub(crate) fn linear_rgb(color: u32) -> [f64; 3] {
    let (r, g, b) = rgb_components(color);
    let channels = &*LINEAR_CHANNELS;
    [r, g, b].map(|c| channels[usize::from(c)])
}

/// Compute WCAG 2.1 relative luminance in `[0.0, 1.0]`.
pub fn relative_luminance(color: u32) -> f64 {
    let [r, g, b] = linear_rgb(color);
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

/// Choose dark (`0x080d12`) or light (`0xf4f7f9`) foreground ink for `bg`
/// using sRGB luma threshold `0.45`.
pub fn contrast_fg(bg: u32) -> u32 {
    let channel = |shift: u32| ((bg >> shift) & 0xff) as f32 / 255.0;
    let lum = 0.2126 * channel(16) + 0.7152 * channel(8) + 0.0722 * channel(0);
    if lum > 0.45 { 0x080d12 } else { 0xf4f7f9 }
}

/// Compute WCAG 2.1 contrast ratio in `[1.0, 21.0]`.
pub fn contrast_ratio(a: u32, b: u32) -> f64 {
    luminance_ratio(relative_luminance(a), relative_luminance(b))
}

pub(crate) fn luminance_ratio(la: f64, lb: f64) -> f64 {
    let (lighter, darker) = if la >= lb { (la, lb) } else { (lb, la) };
    (lighter + 0.05) / (darker + 0.05)
}

/// OKLCH lightness, chroma and hue in degrees. Gray has no hue and returns zero.
pub fn oklch(rgb: u32) -> [f64; 3] {
    let [r, g, b] = linear_rgb(rgb);
    let l = (0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b).cbrt();
    let m = (0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b).cbrt();
    let s = (0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b).cbrt();
    let lightness = 0.2104542553 * l + 0.793617785 * m - 0.0040720468 * s;
    let a = 1.9779984951 * l - 2.428592205 * m + 0.4505937099 * s;
    let b = 0.0259040371 * l + 0.7827717662 * m - 0.808675766 * s;
    let chroma = a.hypot(b);
    if chroma < 1e-7 {
        [lightness, 0., 0.]
    } else {
        [lightness, chroma, b.atan2(a).to_degrees().rem_euclid(360.)]
    }
}

/// Adjust `fg` (preserving hue as much as possible) until `contrast_ratio(result, bg) >= min_ratio`.
///
/// If `fg` already satisfies `min_ratio`, returns `fg` unchanged (masked to 24-bit RGB).
/// If `min_ratio` exceeds the theoretical maximum achievable against `bg`, returns the
/// extreme (`#ffffff` or `#000000`) with the highest contrast against `bg`.
pub fn ensure_contrast(fg: u32, bg: u32, min_ratio: f64) -> u32 {
    let fg = mask_rgb(fg);
    let bg = mask_rgb(bg);
    if contrast_ratio(fg, bg) >= min_ratio {
        return fg;
    }

    let bg_lum = relative_luminance(bg);
    let fg_lum = relative_luminance(fg);
    let white_ratio = contrast_ratio(0x00ff_ffff, bg);
    let black_ratio = contrast_ratio(0x0000_0000, bg);

    // Preserve fg/bg polarity when that extreme meets min_ratio; otherwise pick the higher-contrast extreme.
    let go_lighter = if fg_lum >= bg_lum {
        if white_ratio >= min_ratio {
            true
        } else {
            white_ratio >= black_ratio
        }
    } else if black_ratio >= min_ratio {
        false
    } else {
        white_ratio > black_ratio
    };

    let target_extreme = if go_lighter { 0x00ff_ffff } else { 0x0000_0000 };
    let max_possible = if go_lighter { white_ratio } else { black_ratio };
    if max_possible < min_ratio {
        return target_extreme;
    }

    // Binary search lightness along fg's hue/saturation first so hue stays intact.
    let (h, s, l) = rgb_to_hsl(fg);
    let mut lo = if go_lighter { l } else { 0.0 };
    let mut hi = if go_lighter { 1.0 } else { l };
    let mut best = target_extreme;

    for _ in 0..24 {
        let mid = f64::midpoint(lo, hi);
        let candidate = hsl_to_rgb(h, s, mid);
        if contrast_ratio(candidate, bg) >= min_ratio {
            best = candidate;
            if go_lighter {
                hi = mid;
            } else {
                lo = mid;
            }
        } else if go_lighter {
            lo = mid;
        } else {
            hi = mid;
        }
    }

    if contrast_ratio(best, bg) >= min_ratio {
        return best;
    }

    let mut lo = 0.0_f64;
    let mut hi = 1.0_f64;
    let mut best_mix = target_extreme;
    for _ in 0..24 {
        let mid = f64::midpoint(lo, hi);
        let candidate = mix(fg, target_extreme, mid);
        if contrast_ratio(candidate, bg) >= min_ratio {
            best_mix = candidate;
            hi = mid;
        } else {
            lo = mid;
        }
    }
    best_mix
}

/// Serde helper for single `u32` RGB fields serialized as `"#rrggbb"`.
pub(crate) mod hex_rgb {
    use super::*;

    pub(crate) fn serialize<S: Serializer>(value: &u32, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&hex(*value))
    }

    pub(crate) fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u32, D::Error> {
        let s = String::deserialize(deserializer)?;
        parse_hex(&s).map_err(de::Error::custom)
    }
}

/// Serde helper for `[u32; 16]` ANSI palettes serialized as 16 `"#rrggbb"` strings.
pub(crate) mod hex_ansi {
    use super::*;
    use serde::ser::SerializeSeq;

    pub(crate) fn serialize<S: Serializer>(values: &[u32; 16], serializer: S) -> Result<S::Ok, S::Error> {
        let mut seq = serializer.serialize_seq(Some(16))?;
        for &c in values {
            seq.serialize_element(&hex(c))?;
        }
        seq.end()
    }

    pub(crate) fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<[u32; 16], D::Error> {
        let raw = Vec::<String>::deserialize(deserializer)?;
        if raw.len() != 16 {
            return Err(de::Error::custom(format!(
                "Expected 16 ANSI colors, found {}.",
                raw.len()
            )));
        }
        let mut out = [0u32; 16];
        for (slot, item) in out.iter_mut().zip(&raw) {
            *slot = parse_hex(item).map_err(de::Error::custom)?;
        }
        Ok(out)
    }
}
