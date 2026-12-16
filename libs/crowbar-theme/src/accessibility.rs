// SPDX-License-Identifier: MIT

use crate::{
    Appearance, ThemeColors, builtin, contrast_ratio, ensure_contrast,
    personalization::{Accent, Accents, Resolved, Source},
    review,
};
use serde::{Deserialize, Serialize};

/// How the displayed palette differs from the selected design.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ContrastMode {
    #[default]
    Standard,
    Adjusted,
}

/// Live colors and their source, separate from the author's palette and personal edits.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DisplayColors {
    pub colors: ThemeColors,
    pub accent: Resolved<Accent>,
    pub contrast: ContrastMode,
}

impl DisplayColors {
    pub fn resolve(appearance: Appearance, colors: &ThemeColors, accents: Accents, studio: bool) -> Self {
        let mut accent = accents.resolve(colors, studio);
        let requested = accents.colors(colors, studio);
        let colors = repair(requested.clone()).unwrap_or_else(|| {
            let safe = if appearance.is_dark() {
                builtin::nullkeel_dark()
            } else {
                builtin::nullkeel_light()
            };
            accents.colors(&safe.colors, false)
        });
        if colors.accent != accent.value.rgb() {
            accent.value = Accent::from_color(colors.accent);
            accent.source = Source::Accessibility;
        }
        Self {
            contrast: if colors == requested {
                ContrastMode::Standard
            } else {
                ContrastMode::Adjusted
            },
            colors,
            accent,
        }
    }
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

fn repair(mut colors: ThemeColors) -> Option<ThemeColors> {
    let surfaces = [colors.canvas, colors.surface, colors.surface_elevated];
    colors.line = ink(colors.line, &surfaces, 3.)?;
    colors.accent = ink(colors.accent, &surfaces, 4.5)?;
    colors.on_accent = ensure_contrast(colors.on_accent, colors.accent, 4.5);
    colors.focus = ink(colors.focus, &surfaces, 4.5)?;
    let rows = surfaces.map(|ground| [ground, review::selection(&colors, ground)]);
    let rows = rows.as_flattened();
    if rows.iter().any(|&bg| contrast_ratio(colors.focus, bg) < 4.5) {
        return None;
    }
    colors.text = ink(colors.text, rows, 4.5)?;
    colors.muted = ink(colors.muted, rows, 4.5)?;
    colors.danger = ink(colors.danger, rows, 4.5)?;
    colors.warning = ink(colors.warning, rows, 4.5)?;
    colors.success = ink(colors.success, rows, 4.5)?;
    for entry in &mut colors.ansi {
        *entry = ensure_contrast(*entry, colors.canvas, 4.5);
    }
    Some(colors)
}
