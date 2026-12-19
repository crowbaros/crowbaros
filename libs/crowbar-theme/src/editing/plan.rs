// SPDX-License-Identifier: MIT

use super::{ContrastTargets, Role, Vision, formats::retone};
use crate::extract::Study;
use crate::{Appearance, ThemeColors, color::Rgb, contrast_ratio, ensure_contrast, mix};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Link {
    Linked,
    Custom,
    Locked,
}

impl Link {
    pub fn label(self) -> &'static str {
        match self {
            Self::Linked => "Linked",
            Self::Custom => "Custom",
            Self::Locked => "Locked",
        }
    }
}

/// Each tone keeps its own edits underneath the shared locks.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ColorPlan {
    custom: BTreeMap<Appearance, BTreeMap<Role, Rgb>>,
    locked: BTreeMap<Role, Rgb>,
    primary: Option<Appearance>,
}

pub(super) fn on_accent(accent: u32) -> u32 {
    if contrast_ratio(0, accent) >= 4.5 { 0 } else { 0xffffff }
}

fn opposite(tone: Appearance) -> Appearance {
    if tone.is_dark() {
        Appearance::Light
    } else {
        Appearance::Dark
    }
}

impl ColorPlan {
    /// Keep a duplicate's explicit details editable, so relinking can reveal their sources.
    pub fn from_palette(tone: Appearance, colors: &mut ThemeColors) -> Self {
        let mut plan = Self::default();
        for &role in Role::ALL {
            if let Some(value) = role.take_detail(colors) {
                plan.custom.entry(tone).or_default().insert(role, value);
            }
        }
        plan
    }

    pub fn is_empty(&self) -> bool {
        self.primary.is_none() && self.custom.is_empty() && self.locked.is_empty()
    }

    /// The source tone and its linked companion, in that order.
    pub fn pair(&self) -> Option<(Appearance, Appearance)> {
        self.primary.map(|source| (source, opposite(source)))
    }

    pub fn partner(&self, tone: Appearance) -> Option<Appearance> {
        let (primary, other) = self.pair()?;
        if tone == primary {
            Some(other)
        } else if tone == other {
            Some(primary)
        } else {
            None
        }
    }

    /// Pair this tone with its opposite, or switch sides of an existing pair.
    pub fn companion(&mut self, tone: Appearance) -> Appearance {
        if let Some(other) = self.partner(tone) {
            return other;
        }
        self.primary = Some(tone);
        opposite(tone)
    }

    /// Resolve the source first. A companion borrows its hues at the destination tone.
    pub fn palette(
        &self,
        tone: Appearance,
        study: Study,
        sample: Rgb,
        original: Option<(Appearance, &ThemeColors)>,
    ) -> ThemeColors {
        let base = |variant| {
            if let Some((source, colors)) = original
                && study == Study::Natural
                && variant == source
                && sample.rgb() == colors.accent
            {
                return colors.clone();
            }
            study.palette(sample.rgb(), variant)
        };
        let Some(primary) = self.primary.filter(|&source| tone == opposite(source)) else {
            return self.resolve(tone, base(tone));
        };
        let source = self.resolve(primary, base(primary));
        let target = study.palette(source.accent, tone);
        let mut effective = self.clone();
        for (&role, &color) in self.custom.get(&primary).into_iter().flatten() {
            if role != Role::Accent && self.link(tone, role) == Link::Linked {
                let paired = retone(color.rgb(), role.rgb(&target));
                effective.custom.entry(tone).or_default().insert(role, paired);
            }
        }
        effective.resolve(tone, target)
    }

    pub fn link(&self, tone: Appearance, role: Role) -> Link {
        if self.locked.contains_key(&role) {
            Link::Locked
        } else if self.custom.get(&tone).is_some_and(|row| row.contains_key(&role)) {
            Link::Custom
        } else {
            Link::Linked
        }
    }

    fn companion_source(&self, tone: Appearance, role: Role) -> Option<Appearance> {
        let (primary, companion) = self.pair()?;
        (tone == companion && (role == Role::Accent || self.link(primary, role) == Link::Custom)).then_some(primary)
    }

    /// Measure a pick against the colors the plan will use, including automatically chosen button text.
    pub fn contrast_targets(
        &self,
        tone: Appearance,
        role: Role,
        vision: Vision,
        resolve: impl FnOnce(&Self) -> ThemeColors,
    ) -> ContrastTargets {
        if role == Role::Accent
            && self.link(tone, Role::OnAccent) == Link::Linked
            && self.companion_source(tone, Role::OnAccent).is_none()
        {
            let mut source = self.clone();
            if source.relink(tone, role).is_ok() {
                return ContrastTargets::linked_accent(&resolve(&source), vision);
            }
        }
        ContrastTargets::role(&resolve(self), role, vision)
    }

    /// The role or companion source that an automatic color follows.
    pub fn follows(&self, tone: Appearance, role: Role) -> Option<&'static str> {
        if self.link(tone, role) != Link::Linked {
            return None;
        }
        if let Some(primary) = self.companion_source(tone, role) {
            return Some(primary.label());
        }
        let source = match role {
            Role::OnAccent | Role::Focus | Role::Hover | Role::Pressed | Role::Ansi6 | Role::Ansi14 => Role::Accent,
            Role::Keyword | Role::Selection => Role::Focus,
            Role::Comment | Role::Punctuation | Role::Ansi8 => Role::Muted,
            Role::String | Role::Ansi2 | Role::Ansi10 => Role::Success,
            Role::Number | Role::Ansi3 | Role::Ansi11 => Role::Warning,
            Role::Ansi1 | Role::Ansi9 => Role::Danger,
            Role::Ansi7 | Role::Ansi15 => Role::Text,
            _ => return None,
        };
        Some(source.label())
    }

    fn editable(&self, role: Role) -> Result<(), &'static str> {
        if self.locked.contains_key(&role) {
            return Err("Unlock this color before editing it.");
        }
        Ok(())
    }

    pub fn set(&mut self, tone: Appearance, role: Role, color: Rgb) -> Result<(), &'static str> {
        self.editable(role)?;
        self.custom.entry(tone).or_default().insert(role, color);
        Ok(())
    }

    pub fn relink(&mut self, tone: Appearance, role: Role) -> Result<(), &'static str> {
        self.editable(role)?;
        if let Some(row) = self.custom.get_mut(&tone) {
            row.remove(&role);
            if row.is_empty() {
                self.custom.remove(&tone);
            }
        }
        Ok(())
    }

    pub fn lock(&mut self, role: Role, colors: &ThemeColors) {
        self.locked
            .entry(role)
            .or_insert_with(|| Rgb::from_color(role.rgb(colors)));
    }

    pub fn unlock(&mut self, role: Role) {
        self.locked.remove(&role);
    }

    pub fn resolve(&self, tone: Appearance, base: ThemeColors) -> ThemeColors {
        let mut colors = base.clone();
        for (&role, &value) in self.custom.get(&tone).into_iter().flatten().chain(&self.locked) {
            role.write(&mut colors, value);
        }
        let linked = |role| self.link(tone, role) == Link::Linked;
        if colors.accent != base.accent {
            if linked(Role::OnAccent) {
                colors.on_accent = on_accent(colors.accent);
            }
            if linked(Role::Focus) {
                let target = mix(colors.accent, colors.text, 0.2);
                let surfaces = [colors.canvas, colors.surface, colors.surface_elevated];
                colors.focus = crate::accessibility::focus_ink(
                    ensure_contrast(target, colors.line, 3.),
                    &surfaces,
                    colors.details.selection,
                )
                .unwrap_or(base.focus);
            }
        }
        for (source, first, bright) in [
            (Role::Danger, Role::Ansi1, Role::Ansi9),
            (Role::Success, Role::Ansi2, Role::Ansi10),
            (Role::Warning, Role::Ansi3, Role::Ansi11),
            (Role::Accent, Role::Ansi6, Role::Ansi14),
            (Role::Text, Role::Ansi7, Role::Ansi15),
        ] {
            let ink = source.rgb(&colors);
            if ink != source.rgb(&base) {
                for slot in [first, bright] {
                    if linked(slot) {
                        let value = Rgb::from_color(ensure_contrast(ink, colors.canvas, 4.5));
                        slot.write(&mut colors, value);
                    }
                }
            }
        }
        if colors.muted != base.muted && linked(Role::Ansi8) {
            colors.ansi[8] = ensure_contrast(colors.muted, colors.canvas, 4.5);
        }
        colors
    }
}
