// SPDX-License-Identifier: MIT

use super::{Group, Role, formats::retone};
use crate::{Appearance, ThemeColors, accessibility, color::Rgb, contrast_ratio, ensure_contrast, extract::Study, mix};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Link {
    Linked,
    Custom,
}

impl Link {
    pub fn label(self) -> &'static str {
        match self {
            Self::Linked => "Linked",
            Self::Custom => "Custom",
        }
    }
}

/// The colors chosen by hand. Every other role follows the palette it is resolved against.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ColorPlan {
    custom: BTreeMap<Role, Rgb>,
    opened: BTreeSet<Role>,
}

pub(super) fn on_accent(accent: u32) -> u32 {
    if contrast_ratio(0, accent) >= 4.5 { 0 } else { 0xffffff }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct LinkedFocus {
    accent: u32,
    text: u32,
    line: u32,
    surfaces: [u32; 3],
    selection: Option<Rgb>,
}

impl LinkedFocus {
    pub(super) fn of(colors: &ThemeColors) -> Self {
        Self {
            accent: colors.accent,
            text: colors.text,
            line: colors.line,
            surfaces: [colors.canvas, colors.surface, colors.surface_elevated],
            selection: colors.details.selection,
        }
    }

    pub(super) fn tint(&self, base: &ThemeColors) -> u32 {
        if base.focus == base.accent {
            self.accent
        } else {
            mix(self.accent, self.text, 0.2)
        }
    }

    pub(super) fn resolve(&self, tint: u32, fallback: u32) -> u32 {
        accessibility::focus_ink(ensure_contrast(tint, self.line, 3.), &self.surfaces, self.selection)
            .unwrap_or(fallback)
    }
}

impl ColorPlan {
    /// Keep a theme's explicit details, and every color that is not the one its link would give, as
    /// choices. The palette is left with the linked colors beneath them, which relinking reveals.
    pub fn from_palette(colors: &mut ThemeColors) -> Self {
        let authored = colors.clone();
        let mut custom: BTreeMap<Role, Rgb> = Role::ALL
            .iter()
            .filter_map(|&role| Some((role, role.take_detail(colors)?)))
            .collect();
        for role in derived() {
            if let Some(linked) = replaced_link(role, &authored) {
                custom.insert(role, Rgb::from_color(role.rgb(&authored)));
                role.write(colors, Rgb::from_color(linked));
            }
        }
        let mut plan = Self {
            custom,
            opened: BTreeSet::new(),
        };
        let shown = plan.resolve(colors);
        for role in derived() {
            let color = role.rgb(&authored);
            if role.rgb(&shown) != color {
                plan.custom.insert(role, Rgb::from_color(color));
            }
        }
        plan.opened = plan.custom.keys().copied().collect();
        plan
    }

    /// Only the colors chosen since the palette was opened, for a base in the other tone.
    pub fn since_opened(&self) -> Self {
        let mut plan = Self::default();
        for (&role, &color) in &self.custom {
            if !self.opened.contains(&role) {
                plan.set(role, color);
            }
        }
        plan
    }

    pub fn is_empty(&self) -> bool {
        self.custom.is_empty()
    }

    pub fn link(&self, role: Role) -> Link {
        if self.custom.contains_key(&role) {
            Link::Custom
        } else {
            Link::Linked
        }
    }

    /// The role that an automatic color follows.
    pub fn follows(&self, role: Role) -> Option<Role> {
        source(role).filter(|_| self.link(role) == Link::Linked)
    }

    pub fn set(&mut self, role: Role, color: Rgb) {
        self.custom.insert(role, color);
        self.opened.remove(&role);
    }

    pub fn relink(&mut self, role: Role) {
        self.custom.remove(&role);
        self.opened.remove(&role);
    }

    pub fn resolve(&self, base: &ThemeColors) -> ThemeColors {
        let mut colors = base.clone();
        for (&role, &value) in &self.custom {
            role.write(&mut colors, value);
        }
        if colors.accent != base.accent && self.link(Role::OnAccent) == Link::Linked {
            colors.on_accent = on_accent(colors.accent);
        }
        let focus = LinkedFocus::of(&colors);
        if focus != LinkedFocus::of(base) && self.link(Role::Focus) == Link::Linked {
            colors.focus = focus.resolve(focus.tint(base), base.focus);
        }
        for slot in Group::Terminal.roles() {
            if let Some(source) = self.follows(slot) {
                let ink = source.rgb(&colors);
                if ink != source.rgb(base) || colors.canvas != base.canvas {
                    let ink = Rgb::from_color(terminal_ink(ink, colors.canvas));
                    slot.write(&mut colors, ink);
                }
            }
        }
        colors
    }
}

pub(super) fn terminal_ink(ink: u32, canvas: u32) -> u32 {
    ensure_contrast(ink, canvas, 4.5)
}

fn derived() -> impl Iterator<Item = Role> {
    Group::Terminal.roles().chain([Role::OnAccent, Role::Focus])
}

fn source(role: Role) -> Option<Role> {
    Some(match role {
        Role::OnAccent | Role::Focus | Role::Hover | Role::Pressed | Role::Ansi6 | Role::Ansi14 => Role::Accent,
        Role::Keyword | Role::Selection => Role::Focus,
        Role::Comment | Role::Punctuation | Role::Ansi8 => Role::Muted,
        Role::String | Role::Ansi2 | Role::Ansi10 => Role::Success,
        Role::Number | Role::Ansi3 | Role::Ansi11 => Role::Warning,
        Role::Ansi1 | Role::Ansi9 => Role::Danger,
        Role::Ansi7 | Role::Ansi15 => Role::Text,
        _ => return None,
    })
}

fn replaced_link(role: Role, colors: &ThemeColors) -> Option<u32> {
    let color = role.rgb(colors);
    let (linked, copied) = match role {
        Role::OnAccent => (on_accent(colors.accent), false),
        Role::Focus => {
            let focus = LinkedFocus::of(colors);
            let from = |tint| focus.resolve(tint, color);
            let linked = from(mix(colors.accent, colors.text, 0.2));
            (linked, color == colors.accent || color == from(colors.accent))
        }
        _ => {
            let ink = source(role)?.rgb(colors);
            (terminal_ink(ink, colors.canvas), color == ink)
        }
    };
    (color != linked && !copied).then_some(linked)
}

/// The same design in the opposite tone: its hues at the lightness that tone needs, and readable.
pub fn counterpart(colors: &ThemeColors, from: Appearance) -> ThemeColors {
    let tone = from.opposite();
    let target = Study::Natural.palette(colors.accent, tone);
    let mut plan = ColorPlan::default();
    for &role in Role::ALL {
        let follows = role == Role::Accent || role == Role::OnAccent || role.detail(colors) == Some(None);
        if !follows {
            plan.set(role, retone(role.rgb(colors), role.rgb(&target)));
        }
    }
    accessibility::display_colors(tone, &plan.resolve(&target)).colors
}
