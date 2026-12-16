// SPDX-License-Identifier: MIT

use crate::{
    Appearance, ThemeColors, builtin,
    color::selection_background,
    contrast_ratio, ensure_contrast, mix,
    personalization::{Accent, Field, Resolved, Source},
    preferences::AppearancePreferences,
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

impl AppearancePreferences {
    /// Whether transitions are enabled. A mandatory system policy wins over every choice.
    pub fn motion(&self, mut enabled: Field<bool>) -> Resolved<bool> {
        if self.reduced_motion || self.high_contrast {
            enabled.accessibility = Some(false);
        }
        enabled.resolve(true)
    }

    pub fn skip_transitions(&self) -> bool {
        !self.motion(Field::default()).value
    }

    pub fn display_colors(&self, appearance: Appearance, colors: &ThemeColors, input: Field<Accent>) -> DisplayColors {
        let mut accent = input.accent(colors, self.studio);
        let (mut colors, contrast) = if self.high_contrast {
            (ThemeColors::high_contrast(appearance, self.studio), ContrastMode::High)
        } else if self.studio {
            (ThemeColors::studio_neutral(), ContrastMode::Standard)
        } else {
            let mut requested = colors.clone();
            requested.accent = accent.value.rgb();
            if requested.accent != colors.accent {
                requested.on_accent = ensure_contrast(colors.on_accent, requested.accent, 4.5);
            }
            let repaired = if colors.has_visible_ink() {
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
                    let readable = accent.choice.readable(&safe);
                    if accent.choice_source != Source::Author || readable == accent.choice {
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
        } else if self.high_contrast || colors.accent != accent.value.rgb() {
            accent.value = Accent::from_color(colors.accent);
            accent.source = Source::Accessibility;
        }
        DisplayColors {
            is_dark: self.studio || appearance.is_dark(),
            colors,
            accent,
            contrast,
        }
    }
}

impl ThemeColors {
    fn has_visible_ink(&self) -> bool {
        let inks = [self.text, self.muted, self.accent, self.focus, self.line];
        [self.canvas, self.surface, self.surface_elevated]
            .into_iter()
            .any(|ground| inks.iter().any(|&ink| contrast_ratio(ink, ground) >= 3.))
    }

    pub fn high_contrast(appearance: Appearance, studio: bool) -> Self {
        let dark = studio || appearance.is_dark();
        let mut palette = if dark {
            Self {
                canvas: 0,
                surface: 0x0e0e0e,
                surface_elevated: 0x191919,
                text: 0xffffff,
                muted: 0xe1e1e1,
                line: 0x858585,
                accent: 0x85f5ff,
                on_accent: 0,
                focus: 0xfff477,
                danger: 0xffa7a7,
                warning: 0xffda79,
                success: 0x87f8a8,
                ansi: [
                    0x999999, 0xff9696, 0x78e998, 0xf9d475, 0x85baff, 0xe5adff, 0x6ddce6, 0xe0e0e0, 0xb0b0b0, 0xffbbbb,
                    0xa8ffc1, 0xffee9b, 0xb9dbff, 0xf3ceff, 0xa5faff, 0xffffff,
                ],
            }
        } else {
            Self {
                canvas: 0xffffff,
                surface: 0xf7f7f7,
                surface_elevated: 0xf0f0f0,
                text: 0,
                muted: 0x292929,
                line: 0x6a6a6a,
                accent: 0x003545,
                on_accent: 0xffffff,
                focus: 0x00174d,
                danger: 0x730019,
                warning: 0x572b00,
                success: 0x003e1f,
                ansi: [
                    0, 0x870020, 0x005530, 0x693900, 0x003a87, 0x641972, 0x00515b, 0x404040, 0x202020, 0x630018,
                    0x003818, 0x4a2500, 0x002659, 0x440957, 0x003740, 0x545454,
                ],
            }
        };
        if studio {
            palette.accent = palette.text;
            palette.focus = palette.text;
        }
        palette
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

fn focus_ink(initial: u32, surfaces: &[u32]) -> Option<u32> {
    let readable = |focus| {
        surfaces.iter().all(|&ground| {
            contrast_ratio(focus, ground) >= 4.5 && contrast_ratio(focus, selection_background(ground, focus)) >= 4.5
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
    colors.focus = focus_ink(colors.focus, &surfaces)?;
    let rows = surfaces.map(|ground| [ground, selection_background(ground, colors.focus)]);
    let rows = rows.as_flattened();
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
