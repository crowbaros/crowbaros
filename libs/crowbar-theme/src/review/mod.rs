// SPDX-License-Identifier: MIT
//! Static desktop specimens and the color pairs to check before visual review.
mod scenes;

pub use crate::details::Syntax;
pub use scenes::{Frame, NOTIFICATION, SCENES, Sample, Scene};

use crate::{ThemeColors, contrast_ratio, mix};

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

/// A still of a notification over whatever is behind it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Overlay {
    pub name: &'static str,
    pub instant: bool,
    pub on_light: Contrast,
    pub on_dark: Contrast,
}

/// The midpoint of a notification's surface transition, and its only state when motion is off.
pub fn overlays(c: &ThemeColors) -> [Overlay; 2] {
    let still = |name, instant, surface| {
        let over = |behind| mix(behind, surface, 0.9);
        Overlay {
            name,
            instant,
            on_light: Contrast::text(name, c.text, "light content", over(LIGHT_CONTENT)),
            on_dark: Contrast::text(name, c.text, "dark content", over(DARK_CONTENT)),
        }
    };
    [
        still("Full motion", false, mix(c.surface, c.surface_elevated, 0.5)),
        still("Reduced motion", true, c.surface_elevated),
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
