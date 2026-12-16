// SPDX-License-Identifier: MIT

use super::{ColorPlan, Group, Link, Role, Vision};
use crate::{
    Appearance, ThemeColors,
    color::Rgb,
    preferences::AppearancePreferences,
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
    /// Propose one edit that keeps every lock and every passing pair intact.
    pub fn correction(&self, tone: Appearance, resolve: impl Fn(&Self) -> ThemeColors) -> Option<Self> {
        let colors = resolve(self);
        let before = failing(&colors);
        if before.is_empty() {
            return None;
        }
        let safe = AppearancePreferences::default()
            .display_colors(tone, &colors, Default::default())
            .colors;
        let choices = || {
            Role::ALL.iter().copied().filter_map(|role| {
                let value = role.rgb(&safe);
                (self.link(tone, role) != Link::Locked && value != role.rgb(&colors))
                    .then_some((role, Rgb::from_color(value)))
            })
        };
        let mut all = self.clone();
        for (role, value) in choices() {
            if role.rgb(&resolve(&all)) != value.rgb() {
                all.set(tone, role, value).ok()?;
            }
        }
        let after = failing(&resolve(&all));
        if after.is_subset(&before) {
            return (after.len() < before.len()).then_some(all);
        }
        let mut partial = self.clone();
        let mut remaining = before.clone();
        for (role, value) in choices() {
            let mut trial = partial.clone();
            trial.set(tone, role, value).ok()?;
            let failed = failing(&resolve(&trial));
            if failed.len() < remaining.len() && failed.is_subset(&remaining) {
                partial = trial;
                remaining = failed;
            }
        }
        (remaining.len() < before.len()).then_some(partial)
    }
}
