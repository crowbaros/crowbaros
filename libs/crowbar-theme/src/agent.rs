// SPDX-License-Identifier: MIT

use crate::{
    ThemeColors, contrast_ratio,
    editing::{oklch_to_rgb, rgb_to_oklch},
};

const ON_CANVAS: f64 = 4.5;
const ON_SURFACE: f64 = 3.;
const APART: f64 = 0.15;
const GRAYS_APART: f64 = 0.09;
const GRAY: f64 = 0.02;
const TINT: f64 = 0.08;
const HUES: [f64; 4] = [335., 285., 55., 150.];

struct Choice {
    rgb: u32,
    canvas: f64,
    surfaces: f64,
    apart: f64,
}

impl Choice {
    fn new(rgb: u32, colors: &ThemeColors) -> Self {
        let others = [colors.accent, colors.focus, colors.line];
        Self {
            rgb,
            canvas: contrast_ratio(rgb, colors.canvas),
            surfaces: contrast_ratio(rgb, colors.surface).min(contrast_ratio(rgb, colors.surface_elevated)),
            apart: others
                .map(|other| apart(rgb, other))
                .into_iter()
                .fold(f64::INFINITY, f64::min),
        }
    }

    fn readable(&self) -> bool {
        self.canvas >= ON_CANVAS && self.surfaces >= ON_SURFACE
    }
}

fn apart(a: u32, b: u32) -> f64 {
    let point = |rgb| {
        let [lightness, chroma, hue] = rgb_to_oklch(rgb);
        let (sin, cos) = hue.to_radians().sin_cos();
        [lightness, chroma * cos, chroma * sin]
    };
    let ([l, a, b], [m, c, d]) = (point(a), point(b));
    (l - m).hypot((a - c).hypot(b - d))
}

fn nearest_first<T>(mut tones: Vec<T>, lightness: impl Fn(&T) -> f64, middle: f64) -> Vec<T> {
    tones.sort_by(|a, b| {
        let away = |tone| (lightness(tone) - middle).abs();
        away(a).total_cmp(&away(b))
    });
    tones
}

fn tints(chroma: f64, middle: f64) -> impl Iterator<Item = u32> {
    let steps = (0..=100).map(|step| f64::from(step) / 100.).chain([middle]).collect();
    let tones = nearest_first(steps, |tone| *tone, middle);
    HUES.into_iter()
        .flat_map(move |hue| {
            tones
                .clone()
                .into_iter()
                .map(move |tone| oklch_to_rgb(tone, chroma, hue).rgb)
        })
        .filter(|rgb| rgb_to_oklch(*rgb)[1] >= TINT)
}

fn grays(middle: f64) -> Vec<u32> {
    let all = (0..=255).map(|gray| gray * 0x010101).collect();
    nearest_first(all, |rgb| rgb_to_oklch(*rgb)[0], middle)
}

pub(crate) fn color(colors: &ThemeColors) -> u32 {
    let gray = [colors.accent, colors.focus].iter().all(|&c| rgb_to_oklch(c)[1] < GRAY);
    let dark = contrast_ratio(0xffffff, colors.canvas) >= contrast_ratio(0, colors.canvas);
    let (tones, least) = if gray {
        let middle = f64::midpoint(rgb_to_oklch(colors.focus)[0], rgb_to_oklch(colors.line)[0]);
        (grays(middle), GRAYS_APART)
    } else {
        let (middle, chroma) = if dark { (0.74, 0.16) } else { (0.48, 0.19) };
        (tints(chroma, middle).chain(grays(middle)).collect(), APART)
    };
    let choices: Vec<Choice> = tones.into_iter().map(|rgb| Choice::new(rgb, colors)).collect();
    let farthest = || {
        choices
            .iter()
            .filter(|choice| choice.readable())
            .max_by(|a, b| a.apart.total_cmp(&b.apart))
    };
    let clearest = || {
        choices
            .iter()
            .filter(|choice| choice.canvas >= ON_CANVAS)
            .max_by(|a, b| a.surfaces.total_cmp(&b.surfaces))
    };
    choices
        .iter()
        .find(|choice| choice.readable() && choice.apart >= least)
        .or_else(farthest)
        .or_else(clearest)
        .map_or(colors.text, |choice| choice.rgb)
}
