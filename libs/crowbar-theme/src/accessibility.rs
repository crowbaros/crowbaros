// SPDX-License-Identifier: MIT

use crate::{
    Appearance, ThemeColors, builtin,
    color::{Rgb, selection_background},
    contrast_ratio, ensure_contrast, mix,
    style::{StyleSettings, SurfaceStyle},
};
use serde::{Deserialize, Serialize};

/// Whether the displayed palette was repaired, and whether it is a high contrast one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ContrastMode {
    #[default]
    Standard,
    Adjusted,
    High,
}

impl ContrastMode {
    pub fn notice(self) -> Option<&'static str> {
        match self {
            Self::Standard | Self::High => None,
            Self::Adjusted => Some("Contrast adjusted"),
        }
    }

    pub fn surface_style(self, settings: StyleSettings) -> SurfaceStyle {
        let mut style = settings.resolve();
        if self == Self::High {
            style.frame_border = 2;
            style.shadow = 0;
        }
        style
    }
}

/// The colors on screen, which leave the theme's own palette as its author wrote it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DisplayColors {
    pub is_dark: bool,
    pub colors: ThemeColors,
    pub contrast: ContrastMode,
}

/// Repair what cannot be read. A palette with no readable repair gives way to
/// Nullkeel in the same tone.
pub fn display_colors(appearance: Appearance, colors: &ThemeColors) -> DisplayColors {
    let shown = readable(colors).unwrap_or_else(|| builtin::nullkeel(appearance).colors);
    let contrast = if is_high_contrast(&shown) {
        ContrastMode::High
    } else if shown == *colors {
        ContrastMode::Standard
    } else {
        ContrastMode::Adjusted
    };
    DisplayColors {
        is_dark: appearance.is_dark(),
        colors: shown,
        contrast,
    }
}

/// The palette with every ink moved as far as reading it takes, or none if its surfaces leave no such ink.
pub fn readable(colors: &ThemeColors) -> Option<ThemeColors> {
    has_visible_ink(colors).then(|| repair(colors.clone())).flatten()
}

fn is_high_contrast(c: &ThemeColors) -> bool {
    [c.canvas, c.surface, c.surface_elevated].into_iter().all(|ground| {
        let reaches = |ink, minimum| contrast_ratio(ink, ground) >= minimum;
        reaches(c.line, 4.5)
            && [c.text, c.muted, c.accent, c.focus, c.danger, c.warning, c.success]
                .into_iter()
                .all(|ink| reaches(ink, 7.))
    })
}

fn has_visible_ink(colors: &ThemeColors) -> bool {
    let inks = [colors.text, colors.muted, colors.accent, colors.focus, colors.line];
    [colors.canvas, colors.surface, colors.surface_elevated]
        .into_iter()
        .any(|ground| inks.iter().any(|&ink| contrast_ratio(ink, ground) >= 3.))
}

fn ink(initial: u32, surfaces: &[u32], minimum: f64) -> Option<u32> {
    let candidate = surfaces
        .iter()
        .fold(initial, |fg, &bg| ensure_contrast(fg, bg, minimum));
    surfaces
        .iter()
        .all(|&bg| contrast_ratio(candidate, bg) >= minimum)
        .then_some(candidate)
}

pub(crate) fn focus_ink(initial: u32, surfaces: &[u32], tint: Option<Rgb>) -> Option<u32> {
    let readable = |focus| {
        surfaces.iter().all(|&ground| {
            contrast_ratio(focus, ground) >= 4.5
                && contrast_ratio(focus, selection_background(ground, tint.map_or(focus, Rgb::rgb))) >= 4.5
        })
    };
    if readable(initial) {
        return Some(initial);
    }
    (1..=255)
        .flat_map(|step| [0, 0xffffff].map(|end| mix(initial, end, f64::from(step) / 255.)))
        .find(|&candidate| readable(candidate))
}

pub(crate) fn repair(mut colors: ThemeColors) -> Option<ThemeColors> {
    let surfaces = [colors.canvas, colors.surface, colors.surface_elevated];
    colors.line = ink(colors.line, &surfaces, 3.)?;
    colors.accent = ink(colors.accent, &surfaces, 4.5)?;
    colors.on_accent = ensure_contrast(colors.on_accent, colors.accent, 4.5);
    colors.details.selection = colors.details.selection.filter(|tint| {
        surfaces
            .iter()
            .all(|&ground| contrast_ratio(tint.rgb(), selection_background(ground, tint.rgb())) >= 3.)
    });
    colors.focus = focus_ink(colors.focus, &surfaces, colors.details.selection)?;
    let rows = surfaces.map(|ground| [ground, selection_background(ground, colors.selection_tint())]);
    let rows = rows.as_flattened();
    colors.text = ink(colors.text, rows, 4.5)?;
    colors.muted = ink(colors.muted, rows, 4.5)?;
    colors.danger = ink(colors.danger, rows, 4.5)?;
    colors.warning = ink(colors.warning, rows, 4.5)?;
    colors.success = ink(colors.success, rows, 4.5)?;
    colors.details.hover = colors.details.hover.filter(|fill| colors.readable_fill(fill.rgb()));
    colors.details.pressed = colors.details.pressed.filter(|fill| colors.readable_fill(fill.rgb()));
    let details = &mut colors.details;
    for choice in [
        &mut details.keyword,
        &mut details.comment,
        &mut details.string,
        &mut details.number,
        &mut details.punctuation,
    ]
    .into_iter()
    .flatten()
    {
        *choice = Rgb::from_color(ink(choice.rgb(), &surfaces[..2], 4.5)?);
    }
    for entry in &mut colors.ansi {
        *entry = ensure_contrast(*entry, colors.canvas, 4.5);
    }
    Some(colors)
}
