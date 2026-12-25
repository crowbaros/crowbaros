// SPDX-License-Identifier: MIT

use super::{ColorPlan, Group, Role, Vision, oklch_to_rgb, rgb_to_oklch};
use crate::{
    Appearance, ThemeColors, accessibility,
    color::Rgb,
    review::{self, Contrast},
};

/// A measured preview pair and the color roles on either side of it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Measurement {
    pub ink: Role,
    pub ground: Role,
    pub selected: bool,
    pub contrast: Contrast,
}

impl Measurement {
    pub fn uses(self, role: Role) -> bool {
        role == self.ink || role == self.ground || (role == Role::Selection && self.selected)
    }

    pub fn simulate(self, vision: Vision) -> Contrast {
        Contrast {
            foreground: vision.show(self.contrast.foreground),
            background: vision.show(self.contrast.background),
            ..self.contrast
        }
    }
}

/// Measure the design's actual colors, including the final tint over each selected row.
pub fn measurements(colors: &ThemeColors) -> Vec<Measurement> {
    use Role::{Accent, Canvas, Elevated, Focus, Hover, Line, Muted, OnAccent, Pressed, Surface, Text};

    let mut pairs = Vec::with_capacity(96);
    let mut pair = |ink: Role, ground: Role, minimum: f64, selected: bool| {
        let background = ground.rgb(colors);
        let contrast = Contrast {
            role: ink.label(),
            ground: match (ground, selected) {
                (Canvas, true) => "selected canvas",
                (Surface, true) => "selected surface",
                (Elevated, true) => "selected elevated",
                _ => ground.label(),
            },
            foreground: ink.rgb(colors),
            background: if selected {
                review::selection(colors, background)
            } else {
                background
            },
            minimum,
        };
        pairs.push(Measurement {
            ink,
            ground,
            selected,
            contrast,
        });
    };
    for ground in [Canvas, Surface, Elevated] {
        for ink in [Text, Muted, Role::Danger, Role::Warning, Role::Success] {
            pair(ink, ground, 4.5, false);
            pair(ink, ground, 4.5, true);
        }
        pair(Accent, ground, 4.5, false);
        pair(Hover, ground, 3., false);
        pair(Pressed, ground, 3., false);
        pair(Line, ground, 3., false);
        pair(Focus, ground, if ground == Surface { 4.5 } else { 3. }, false);
        pair(Focus, ground, 3., true);
        pair(Role::Selection, ground, 3., true);
        if ground != Elevated {
            for ink in Group::Syntax.roles() {
                pair(ink, ground, 4.5, false);
            }
        }
    }
    for fill in [Accent, Hover, Pressed] {
        pair(OnAccent, fill, 4.5, false);
    }
    for slot in Group::Terminal.roles() {
        pair(slot, Canvas, 4.5, false);
    }
    pairs
}

/// The readable palette nearest to this one. Surfaces keep their hue and move toward the tone's end
/// only as far as it takes for one ink to read on all three.
fn nearest_readable(tone: Appearance, colors: &ThemeColors) -> Option<ThemeColors> {
    const STEPS: u32 = 50;
    (0..=STEPS).find_map(|step| {
        let moved = f64::from(step) / f64::from(STEPS);
        let mut next = colors.clone();
        for ground in [&mut next.canvas, &mut next.surface, &mut next.surface_elevated] {
            let [lightness, chroma, hue] = rgb_to_oklch(*ground);
            let (limit, beyond) = match tone {
                Appearance::Dark => (1. - moved, lightness > 1. - moved),
                Appearance::Light => (moved, lightness < moved),
            };
            if step > 0 && beyond {
                *ground = oklch_to_rgb(limit, chroma, hue).rgb;
            }
        }
        accessibility::repair(next)
    })
}

impl ColorPlan {
    /// Propose one edit after which every pair passes, or none if they all do already. It sets only
    /// the colors that have to change.
    pub fn correction(&self, tone: Appearance, base: &ThemeColors) -> Option<Self> {
        let colors = self.resolve(base);
        if measurements(&colors).iter().all(|pair| pair.contrast.passes()) {
            return None;
        }
        let safe = nearest_readable(tone, &colors)?;
        let mut plan = self.clone();
        let unsettled = |plan: &Self| {
            let now = plan.resolve(base);
            Role::ALL.iter().copied().find(|role| role.rgb(&now) != role.rgb(&safe))
        };
        while let Some(role) = unsettled(&plan) {
            plan.set(role, Rgb::from_color(role.rgb(&safe)));
        }
        Some(plan)
    }
}
