// SPDX-License-Identifier: MIT

use crate::{
    ThemeColors, contrast_ratio,
    editing::{oklch_to_rgb, rgb_to_oklch},
    ensure_contrast,
};

const CONTRAST: f64 = 4.5;
const APART: f64 = 0.15;
const GRAY: f64 = 0.02;
const HUES: [f64; 4] = [335., 285., 55., 150.];

fn apart(a: u32, b: u32) -> f64 {
    let point = |rgb| {
        let [lightness, chroma, hue] = rgb_to_oklch(rgb);
        let (sin, cos) = hue.to_radians().sin_cos();
        [lightness, chroma * cos, chroma * sin]
    };
    let ([l, a, b], [m, c, d]) = (point(a), point(b));
    (l - m).hypot((a - c).hypot(b - d))
}

pub(crate) fn color(colors: &ThemeColors) -> u32 {
    let tone =
        |lightness, chroma, hue| ensure_contrast(oklch_to_rgb(lightness, chroma, hue).rgb, colors.canvas, CONTRAST);
    if [colors.accent, colors.focus].iter().all(|&c| rgb_to_oklch(c)[1] < GRAY) {
        let between = f64::midpoint(rgb_to_oklch(colors.focus)[0], rgb_to_oklch(colors.line)[0]);
        return tone(between, 0., 0.);
    }
    let dark = contrast_ratio(0xffffff, colors.canvas) >= contrast_ratio(0, colors.canvas);
    let (lightness, chroma) = if dark { (0.74, 0.16) } else { (0.48, 0.19) };
    let choices = HUES.map(|hue| {
        let choice = tone(lightness, chroma, hue);
        let nearest = [colors.accent, colors.focus, colors.line]
            .map(|other| apart(choice, other))
            .into_iter()
            .fold(f64::INFINITY, f64::min);
        (choice, nearest)
    });
    choices
        .iter()
        .find(|(_, nearest)| *nearest >= APART)
        .or_else(|| choices.iter().max_by(|a, b| a.1.total_cmp(&b.1)))
        .map_or(colors.text, |(choice, _)| *choice)
}
