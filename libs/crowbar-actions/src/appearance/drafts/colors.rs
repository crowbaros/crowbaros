// SPDX-License-Identifier: MIT

use super::{Draft, DraftSummary, Original};
use crate::ActionError;
use crowbar_theme::{
    Appearance,
    color::Rgb,
    editing::{ColorPlan, ContrastTargets, Link, Role, Vision, measurements},
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// A single reversible color operation on the working design.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "kebab-case", deny_unknown_fields)]
pub enum ColorChange {
    Set { role: Role, value: Rgb },
    Lock { role: Role },
    Unlock { role: Role },
    Relink { role: Role },
    Companion {},
    Correct {},
}

impl Draft {
    /// Contrast constraints for the role being edited in the active tone.
    pub fn contrast_targets(&self, role: Role, vision: Vision) -> ContrastTargets {
        self.plan.contrast_targets(
            self.variant,
            role,
            vision,
            self.study,
            self.accent,
            self.original.as_ref().map(Original::palette),
        )
    }

    pub fn correction(&self) -> Option<ColorPlan> {
        self.plan
            .correction(self.variant, |plan| self.colors_with(self.variant, plan))
    }

    pub fn change_color(&mut self, change: ColorChange) -> Result<(), ActionError> {
        match change {
            ColorChange::Set { role, value } => self
                .plan
                .set(self.variant, role, value)
                .map_err(ActionError::invalid_input)?,
            ColorChange::Lock { role } => self.plan.lock(role, &self.colors()),
            ColorChange::Unlock { role } => self.plan.unlock(role),
            ColorChange::Relink { role } => self
                .plan
                .relink(self.variant, role)
                .map_err(ActionError::invalid_input)?,
            ColorChange::Companion {} => self.variant = self.plan.companion(self.variant),
            ColorChange::Correct {} => {
                self.plan = self
                    .correction()
                    .ok_or_else(|| ActionError::invalid_input("No correction available with these locks."))?;
            }
        }
        Ok(())
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub struct RoleColor {
    pub value: Rgb,
    pub link: Link,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub correction: Option<Rgb>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ColorReport {
    pub roles: BTreeMap<Role, RoleColor>,
    pub partner: Option<Appearance>,
    pub failing: usize,
    pub remaining: usize,
}

impl DraftSummary {
    /// Resolve a saved tone from the manifest alone, including linked colors and overrides.
    pub fn colors_for(&self, tone: Appearance) -> crowbar_theme::ThemeColors {
        self.colors_with(tone, &self.plan)
    }

    fn colors_with(&self, tone: Appearance, plan: &ColorPlan) -> crowbar_theme::ThemeColors {
        plan.palette(
            tone,
            self.info.study,
            self.info.accent,
            self.original.as_ref().map(Original::palette),
        )
    }

    pub(super) fn report(&self) -> ColorReport {
        let tone = self.info.variant;
        let resolve = |plan: &ColorPlan| self.colors_with(tone, plan);
        let colors = resolve(&self.plan);
        let preview = self.plan.correction(tone, resolve).as_ref().map(resolve);
        let roles = Role::ALL
            .iter()
            .map(|&role| {
                let value = Rgb::from_color(role.rgb(&colors));
                let correction = preview
                    .as_ref()
                    .map(|after| Rgb::from_color(role.rgb(after)))
                    .filter(|v| *v != value);
                (
                    role,
                    RoleColor {
                        value,
                        link: self.plan.link(tone, role),
                        correction,
                    },
                )
            })
            .collect();
        let failures = |c| measurements(c).iter().filter(|pair| !pair.contrast.passes()).count();
        ColorReport {
            roles,
            partner: self.plan.partner(tone),
            failing: failures(&colors),
            remaining: failures(preview.as_ref().unwrap_or(&colors)),
        }
    }
}
