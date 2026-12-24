// SPDX-License-Identifier: MIT

use super::{ColorPlan, Group, Role, Vision};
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

fn failing(colors: &ThemeColors) -> std::collections::BTreeSet<(Role, Role, bool)> {
    measurements(colors)
        .into_iter()
        .filter(|m| !m.contrast.passes())
        .map(|m| (m.ink, m.ground, m.selected))
        .collect()
}

impl ColorPlan {
    /// Propose one edit that keeps every passing pair intact and leaves nothing it could still improve.
    pub fn correction(&self, tone: Appearance, base: &ThemeColors) -> Option<Self> {
        std::iter::successors(self.improvement(tone, base), |plan| plan.improvement(tone, base)).last()
    }

    fn improvement(&self, tone: Appearance, base: &ThemeColors) -> Option<Self> {
        let colors = self.resolve(base);
        let before = failing(&colors);
        if before.is_empty() {
            return None;
        }
        let safe = accessibility::display_colors(tone, &colors).colors;
        let choices = || {
            Role::ALL
                .iter()
                .map(|&role| (role, role.rgb(&safe)))
                .filter(|&(role, value)| value != role.rgb(&colors))
                .map(|(role, value)| (role, Rgb::from_color(value)))
        };
        let mut all = self.clone();
        for (role, value) in choices() {
            if role.rgb(&all.resolve(base)) != value.rgb() {
                all.set(role, value);
            }
        }
        let after = failing(&all.resolve(base));
        if after.is_subset(&before) {
            return (after.len() < before.len()).then_some(all);
        }
        let mut partial = self.clone();
        let mut remaining = before.clone();
        for (role, value) in choices() {
            let mut trial = partial.clone();
            trial.set(role, value);
            let failed = failing(&trial.resolve(base));
            if failed.len() < remaining.len() && failed.is_subset(&remaining) {
                partial = trial;
                remaining = failed;
            }
        }
        (remaining.len() < before.len()).then_some(partial)
    }
}
