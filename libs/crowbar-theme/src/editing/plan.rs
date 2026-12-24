// SPDX-License-Identifier: MIT

use super::{Group, Role, formats::retone};
use crate::{Appearance, ThemeColors, accessibility, color::Rgb, contrast_ratio, ensure_contrast, extract::Study, mix};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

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
}

pub(super) fn on_accent(accent: u32) -> u32 {
    if contrast_ratio(0, accent) >= 4.5 { 0 } else { 0xffffff }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct LinkedFocus {
    accent: u32,
    line: u32,
    surfaces: [u32; 3],
    selection: Option<Rgb>,
    fallback: u32,
}

impl LinkedFocus {
    pub(super) fn new(colors: &ThemeColors, fallback: u32) -> Self {
        Self {
            accent: colors.accent,
            line: colors.line,
            surfaces: [colors.canvas, colors.surface, colors.surface_elevated],
            selection: colors.details.selection,
            fallback,
        }
    }

    pub(super) fn initial(&self, text: u32) -> u32 {
        mix(self.accent, text, 0.2)
    }

    pub(super) fn resolve(&self, initial: u32) -> u32 {
        crate::accessibility::focus_ink(ensure_contrast(initial, self.line, 3.), &self.surfaces, self.selection)
            .unwrap_or(self.fallback)
    }
}

impl ColorPlan {
    /// Keep a theme's explicit details, and every color that is not the one its link would give, as
    /// choices. A later change of the accent then leaves them alone, and relinking reveals their sources.
    pub fn from_palette(colors: &mut ThemeColors) -> Self {
        let mut custom: BTreeMap<Role, Rgb> = Role::ALL
            .iter()
            .filter_map(|&role| Some((role, role.take_detail(colors)?)))
            .collect();
        for role in Group::Terminal.roles().chain([Role::OnAccent, Role::Focus]) {
            if !is_automatic(role, colors) {
                custom.insert(role, Rgb::from_color(role.rgb(colors)));
            }
        }
        Self { custom }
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

    pub(super) fn terminal_ink(&self, colors: &ThemeColors, base: &ThemeColors, slot: Role) -> Option<u32> {
        let source = self.follows(slot)?;
        let ink = source.rgb(colors);
        (ink != source.rgb(base)).then_some(ink)
    }

    pub fn set(&mut self, role: Role, color: Rgb) {
        self.custom.insert(role, color);
    }

    pub fn relink(&mut self, role: Role) {
        self.custom.remove(&role);
    }

    pub fn resolve(&self, base: &ThemeColors) -> ThemeColors {
        let mut colors = base.clone();
        for (&role, &value) in &self.custom {
            role.write(&mut colors, value);
        }
        if colors.accent != base.accent {
            if self.link(Role::OnAccent) == Link::Linked {
                colors.on_accent = on_accent(colors.accent);
            }
            if self.link(Role::Focus) == Link::Linked {
                let focus = LinkedFocus::new(&colors, base.focus);
                colors.focus = focus.resolve(focus.initial(colors.text));
            }
        }
        for slot in Group::Terminal.roles() {
            if let Some(ink) = self.terminal_ink(&colors, base, slot) {
                let value = Rgb::from_color(ensure_contrast(ink, colors.canvas, 4.5));
                slot.write(&mut colors, value);
            }
        }
        colors
    }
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

fn is_automatic(role: Role, colors: &ThemeColors) -> bool {
    let color = role.rgb(colors);
    match role {
        Role::OnAccent => color == on_accent(colors.accent),
        Role::Focus => {
            let focus = LinkedFocus::new(colors, color);
            color == colors.accent || color == focus.resolve(focus.initial(colors.text))
        }
        _ => source(role).is_none_or(|source| {
            let ink = source.rgb(colors);
            color == ink || color == ensure_contrast(ink, colors.canvas, 4.5)
        }),
    }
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
