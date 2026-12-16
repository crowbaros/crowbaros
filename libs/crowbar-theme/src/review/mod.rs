// SPDX-License-Identifier: MIT
//! Static desktop specimens and the color pairs to check before visual review.
mod scenes;

pub use scenes::{Frame, NOTIFICATION, SCENES, Sample, Scene};

use crate::{Appearance, ThemeColors, builtin_themes, contrast_ratio, mix};

/// A review sample carries the design's tone and original ink without any artwork or paths.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Variant {
    pub name: String,
    pub appearance: Appearance,
    pub colors: ThemeColors,
    pub studio: bool,
}

/// The embedded collection and its neutral override, independent of the installed catalog.
pub fn variants() -> impl Iterator<Item = Variant> {
    builtin_themes()
        .into_iter()
        .map(|theme| Variant {
            name: theme.name,
            appearance: theme.appearance,
            colors: theme.colors,
            studio: false,
        })
        .chain([Variant {
            name: "Studio Mode".into(),
            appearance: Appearance::Dark,
            colors: ThemeColors::studio_neutral(),
            studio: true,
        }])
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Danger,
    Warning,
    Success,
}

impl Status {
    pub fn ink(self, c: &ThemeColors) -> (&'static str, u32) {
        match self {
            Self::Danger => ("Danger", c.danger),
            Self::Warning => ("Warning", c.warning),
            Self::Success => ("Success", c.success),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Syntax {
    Plain,
    Comment,
    Keyword,
    Literal,
    Number,
    Punctuation,
}

impl Syntax {
    pub fn ink(self, c: &ThemeColors) -> (&'static str, u32) {
        match self {
            Self::Plain => ("Code", c.text),
            Self::Comment => ("Comment", c.details.comment.map_or(c.muted, crate::color::Rgb::rgb)),
            Self::Keyword => ("Keyword", c.details.keyword.map_or(c.focus, crate::color::Rgb::rgb)),
            Self::Literal => ("String", c.details.string.map_or(c.success, crate::color::Rgb::rgb)),
            Self::Number => ("Number", c.details.number.map_or(c.warning, crate::color::Rgb::rgb)),
            Self::Punctuation => (
                "Punctuation",
                c.details.punctuation.map_or(c.muted, crate::color::Rgb::rgb),
            ),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Contrast {
    pub role: &'static str,
    pub ground: &'static str,
    pub foreground: u32,
    pub background: u32,
    pub minimum: f64,
}

impl Contrast {
    fn text(role: &'static str, foreground: u32, ground: &'static str, background: u32) -> Self {
        Self {
            role,
            foreground,
            ground,
            background,
            minimum: 4.5,
        }
    }

    fn edge(role: &'static str, foreground: u32, ground: &'static str, background: u32) -> Self {
        Self {
            role,
            foreground,
            ground,
            background,
            minimum: 3.0,
        }
    }

    pub fn ratio(self) -> f64 {
        contrast_ratio(self.foreground, self.background)
    }

    pub fn passes(self) -> bool {
        self.ratio() >= self.minimum
    }
}

impl std::fmt::Display for Contrast {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} on {} · {:.3}:1 (target {:.1}:1)",
            self.role,
            self.ground,
            (self.ratio() * 1000.0).floor() / 1000.0,
            self.minimum
        )
    }
}

/// The focus tint used by native list selections, composited onto the row's actual ground.
pub fn selection(c: &ThemeColors, ground: u32) -> u32 {
    crate::color::selection_background(ground, c.selection_tint())
}

pub fn ansi(c: &ThemeColors) -> [Contrast; 16] {
    let roles = [
        "ANSI 00 black",
        "ANSI 01 red",
        "ANSI 02 green",
        "ANSI 03 yellow",
        "ANSI 04 blue",
        "ANSI 05 magenta",
        "ANSI 06 cyan",
        "ANSI 07 white",
        "ANSI 08 bright black",
        "ANSI 09 bright red",
        "ANSI 10 bright green",
        "ANSI 11 bright yellow",
        "ANSI 12 bright blue",
        "ANSI 13 bright magenta",
        "ANSI 14 bright cyan",
        "ANSI 15 bright white",
    ];
    std::array::from_fn(|i| Contrast::text(roles[i], c.ansi[i], "terminal", c.canvas))
}

pub const LIGHT_CONTENT: u32 = 0xffffff;
pub const DARK_CONTENT: u32 = 0x000000;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Overlay {
    pub name: &'static str,
    pub opaque: bool,
    pub instant: bool,
    pub on_light: Contrast,
    pub on_dark: Contrast,
}

#[derive(Clone, Copy, Default)]
struct Conditions {
    reduced_motion: bool,
    reduced_effects: bool,
    missing_blur: bool,
    high_contrast: bool,
}

impl Conditions {
    fn sample(self, name: &'static str, c: &ThemeColors) -> Overlay {
        let opaque = self.reduced_effects || self.missing_blur || self.high_contrast;
        let instant = self.reduced_motion || self.reduced_effects || self.high_contrast;
        let (text, surface) = if self.high_contrast {
            if contrast_ratio(LIGHT_CONTENT, c.canvas) > contrast_ratio(DARK_CONTENT, c.canvas) {
                (LIGHT_CONTENT, DARK_CONTENT)
            } else {
                (DARK_CONTENT, LIGHT_CONTENT)
            }
        } else if instant {
            (c.text, c.surface_elevated)
        } else {
            (c.text, mix(c.surface, c.surface_elevated, 0.5))
        };
        let over = |behind| if opaque { surface } else { mix(behind, surface, 0.9) };
        Overlay {
            name,
            opaque,
            instant,
            on_light: Contrast::text(name, text, "light content", over(LIGHT_CONTENT)),
            on_dark: Contrast::text(name, text, "dark content", over(DARK_CONTENT)),
        }
    }
}

/// A still at the midpoint of a notification's surface transition, or its final state when motion is off.
pub fn overlays(c: &ThemeColors) -> [Overlay; 5] {
    let full = Conditions::default();
    [
        full.sample("Full effects", c),
        Conditions {
            reduced_motion: true,
            ..full
        }
        .sample("Reduced motion", c),
        Conditions {
            reduced_effects: true,
            ..full
        }
        .sample("Reduced effects", c),
        Conditions {
            missing_blur: true,
            ..full
        }
        .sample("Blur unavailable", c),
        Conditions {
            high_contrast: true,
            ..full
        }
        .sample("High contrast", c),
    ]
}

/// Measure the colors in the scenes, including the terminal’s adjusted selection ink.
pub fn checks(c: &ThemeColors) -> Vec<Contrast> {
    let mut results = Vec::new();
    for (ground, background, selected, editor) in [
        ("canvas", c.canvas, "canvas selection", true),
        ("surface", c.surface, "surface selection", true),
        ("elevated", c.surface_elevated, "elevated selection", false),
    ] {
        let fill = selection(c, background);
        results.extend([
            Contrast::text("Text", c.text, ground, background),
            Contrast::text("Muted", c.muted, ground, background),
            Contrast::edge("Focus", c.focus, ground, background),
            Contrast::edge("Control boundary", c.line, ground, background),
            Contrast::edge("Filled control", c.accent, ground, background),
            Contrast::text("Text", c.text, selected, fill),
            Contrast::text("Muted", c.muted, selected, fill),
            Contrast::edge("Outline", c.focus, selected, fill),
        ]);
        let mut check_ink = |(role, color)| {
            let pair = Contrast::text(role, color, ground, background);
            if !results.contains(&pair) {
                results.push(pair);
            }
        };
        for row in SCENES.iter().flat_map(|scene| scene.rows) {
            match row {
                Sample::Status(status, _) => check_ink(status.ink(c)),
                Sample::Code(tokens) | Sample::ActiveCode(tokens) if editor => {
                    for (syntax, _) in *tokens {
                        check_ink(syntax.ink(c));
                    }
                }
                _ => {}
            }
        }
    }
    results.extend([
        Contrast::text("Filled label", c.on_accent, "accent", c.accent),
        Contrast::edge("Filled focus", c.on_accent, "accent", c.accent),
        Contrast::edge("Meter", c.focus, "track", c.line),
        Contrast::edge("Terminal selection", c.line, "canvas", c.canvas),
        Contrast::text(
            "Selected text",
            c.terminal_selection_text(),
            "terminal selection",
            c.line,
        ),
    ]);
    results.extend(ansi(c));
    for overlay in overlays(c) {
        results.extend([overlay.on_light, overlay.on_dark]);
    }
    results
}

#[cfg(test)]
mod tests;
