// SPDX-License-Identifier: MIT

use super::{Draft, DraftSummary, Original};
use crate::ActionError;
use crowbar_theme::{
    Appearance, ThemeColors,
    color::Rgb,
    editing::{ColorPlan, ContrastTargets, Link, Role, Vision, measurements},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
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

/// Exact colors for distinct roles, which take effect together.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "Vec<RoleValue>", into = "Vec<RoleValue>")]
pub struct RoleColors(BTreeMap<Role, Rgb>);

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RoleValue {
    role: String,
    #[serde(default)]
    value: Value,
}

impl TryFrom<Vec<RoleValue>> for RoleColors {
    type Error = String;

    fn try_from(rows: Vec<RoleValue>) -> Result<Self, Self::Error> {
        if rows.is_empty() {
            return Err("Choose at least one color.".into());
        }
        let mut colors = BTreeMap::new();
        for RoleValue { role: name, value } in rows {
            let role: Role = serde_json::from_value(Value::from(name)).map_err(|e| e.to_string())?;
            let color = serde_json::from_value(value).map_err(|e| format!("{role}: {e}"))?;
            if colors.insert(role, color).is_some() {
                return Err(format!("{role}: Set each role once."));
            }
        }
        Ok(Self(colors))
    }
}

impl From<RoleColors> for Vec<RoleValue> {
    fn from(colors: RoleColors) -> Self {
        colors
            .0
            .into_iter()
            .map(|(role, value)| RoleValue {
                role: role.to_string(),
                value: Value::from(value.to_string()),
            })
            .collect()
    }
}

impl Draft {
    /// Set every color in the current tone, or leave the design as it was.
    pub fn set_colors(&mut self, colors: &RoleColors) -> Result<(), ActionError> {
        let mut plan = self.plan.clone();
        for (&role, &value) in &colors.0 {
            plan.set(self.variant, role, value)
                .map_err(|e| ActionError::invalid_input(format!("{role}: {e}")))?;
        }
        self.plan = plan;
        Ok(())
    }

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

/// A pair of roles whose contrast is below its target, with the ratio rounded down.
#[derive(Debug, Serialize, Deserialize)]
pub struct FailingPair {
    pub foreground: Role,
    pub background: Role,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub selected: bool,
    pub ratio: f64,
    pub minimum: f64,
}

/// The saved tone's pairs below target, and how many a correction would leave.
#[derive(Debug, Serialize, Deserialize)]
pub struct ContrastReport {
    pub failing: usize,
    pub remaining: usize,
    pub pairs: Vec<FailingPair>,
}

fn failing(colors: &ThemeColors) -> Vec<FailingPair> {
    measurements(colors)
        .into_iter()
        .filter(|pair| !pair.contrast.passes())
        .map(|pair| FailingPair {
            foreground: pair.ink,
            background: pair.ground,
            selected: pair.selected,
            ratio: (pair.contrast.ratio() * 100.).floor() / 100.,
            minimum: pair.contrast.minimum,
        })
        .collect()
}

impl DraftSummary {
    /// Resolve a saved tone from the manifest alone, including linked colors and overrides.
    pub fn colors_for(&self, tone: Appearance) -> ThemeColors {
        self.colors_with(tone, &self.plan)
    }

    fn colors_with(&self, tone: Appearance, plan: &ColorPlan) -> ThemeColors {
        plan.palette(
            tone,
            self.info.study,
            self.info.accent,
            self.original.as_ref().map(Original::palette),
        )
    }

    fn corrected(&self) -> Option<ThemeColors> {
        let tone = self.info.variant;
        let resolve = |plan: &ColorPlan| self.colors_with(tone, plan);
        self.plan.correction(tone, resolve).as_ref().map(resolve)
    }

    pub(super) fn contrast(&self) -> ContrastReport {
        let pairs = failing(&self.colors_for(self.info.variant));
        ContrastReport {
            failing: pairs.len(),
            remaining: self.corrected().map_or(pairs.len(), |after| failing(&after).len()),
            pairs,
        }
    }

    pub(super) fn report(&self) -> ColorReport {
        let tone = self.info.variant;
        let colors = self.colors_for(tone);
        let preview = self.corrected();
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
        ColorReport {
            roles,
            partner: self.plan.partner(tone),
            failing: failing(&colors).len(),
            remaining: failing(preview.as_ref().unwrap_or(&colors)).len(),
        }
    }
}
