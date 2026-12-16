// SPDX-License-Identifier: MIT

use crate::{
    Appearance, ThemeColors, builtin,
    color::{Rgb, selection_background},
    contrast_ratio, ensure_contrast, mix,
    personalization::{Accent, Field, Resolved, Source},
    style::{StyleSettings, SurfaceStyle},
};
use serde::{Deserialize, Serialize};

/// How the displayed palette differs from the selected design.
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
            Self::Standard => None,
            Self::Adjusted => Some("Contrast adjusted"),
            Self::High => Some("High contrast"),
        }
    }

    pub fn surface_style(self, settings: StyleSettings, translucent: bool) -> SurfaceStyle {
        let mut style = settings.resolve(translucent);
        if self == Self::High {
            style.opacity.value = 100;
            style.opacity.source = Source::Accessibility;
            style.frame_border = 2;
            style.shadow = 0;
        }
        style
    }
}

/// Live colors and their source, separate from the author's palette and personal edits.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DisplayColors {
    pub is_dark: bool,
    pub colors: ThemeColors,
    pub accent: Resolved<Accent>,
    pub contrast: ContrastMode,
}

impl DisplayColors {
    pub(crate) fn resolve(
        appearance: Appearance,
        colors: &ThemeColors,
        input: Field<Accent>,
        studio: bool,
        high_contrast: bool,
    ) -> Self {
        let mut accent = input.requested_accent(colors, studio);
        let (mut colors, contrast) = if high_contrast {
            (ThemeColors::high_contrast(appearance, studio), ContrastMode::High)
        } else if studio {
            (ThemeColors::studio_neutral(), ContrastMode::Standard)
        } else {
            let mut requested = colors.clone();
            requested.accent = accent.readable_on(colors).value.rgb();
            if requested.accent != colors.accent {
                requested.on_accent = ensure_contrast(colors.on_accent, requested.accent, 4.5);
            }
            let repaired = if has_visible_ink(colors) {
                repair(requested.clone())
            } else {
                None
            };
            match repaired {
                Some(fixed) if fixed == requested => (fixed, ContrastMode::Standard),
                Some(fixed) => (fixed, ContrastMode::Adjusted),
                None => {
                    let mut safe = if appearance.is_dark() {
                        builtin::nullkeel_dark()
                    } else {
                        builtin::nullkeel_light()
                    }
                    .colors;
                    let readable = accent.value.readable(&safe);
                    if accent.source != Source::Author || readable == accent.value {
                        safe.accent = readable.rgb();
                        safe.on_accent = ensure_contrast(safe.on_accent, safe.accent, 4.5);
                    }
                    (safe, ContrastMode::Adjusted)
                }
            }
        };
        if accent.source == Source::Protected {
            colors.accent = accent.value.rgb();
            colors.on_accent = ensure_contrast(colors.on_accent, colors.accent, 4.5);
        } else if high_contrast || colors.accent != accent.value.rgb() {
            accent.value = Accent::from_color(colors.accent);
            accent.source = Source::Accessibility;
        }
        Self {
            is_dark: studio || appearance.is_dark(),
            colors,
            accent,
            contrast,
        }
    }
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

fn repair(mut colors: ThemeColors) -> Option<ThemeColors> {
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
