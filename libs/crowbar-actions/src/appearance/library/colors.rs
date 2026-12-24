// SPDX-License-Identifier: MIT

use super::WorkingTheme;
use crate::ActionError;
use crowbar_theme::{
    ThemeColors,
    color::Rgb,
    editing::{ColorPlan, ContrastTargets, Link, Role, Vision, measurements},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

/// A single color operation on an open theme.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "kebab-case", deny_unknown_fields)]
pub enum ColorChange {
    Set { role: Role, value: Rgb },
    Relink { role: Role },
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

impl WorkingTheme {
    /// Set every color, whatever the palette they were derived from.
    pub fn set_colors(&mut self, colors: &RoleColors) {
        for (&role, &value) in &colors.0 {
            self.plan.set(role, value);
        }
    }

    /// Contrast constraints for the role being edited.
    pub fn contrast_targets(&self, role: Role, vision: Vision) -> ContrastTargets {
        self.choices().contrast_targets(&self.base(), role, vision)
    }

    /// The plan that repairs every pair it can, or none if nothing would improve.
    pub fn correction(&self) -> Option<ColorPlan> {
        self.choices().correction(self.appearance, &self.base())
    }

    pub fn change_color(&mut self, change: ColorChange) -> Result<(), ActionError> {
        match change {
            ColorChange::Set { role, value } => self.plan.set(role, value),
            ColorChange::Relink { role } => self.plan.relink(role),
            ColorChange::Correct {} => {
                self.plan = self
                    .correction()
                    .ok_or_else(|| ActionError::invalid_input("No correction would improve these colors."))?;
            }
        }
        Ok(())
    }

    fn corrected(&self) -> Option<ThemeColors> {
        Some(self.correction()?.resolve(&self.base()))
    }

    /// The pairs of colors below their target, and how many a correction would leave.
    pub fn contrast(&self) -> ContrastReport {
        let pairs = failing(&self.colors());
        ContrastReport {
            failing: pairs.len(),
            remaining: self.corrected().map_or(pairs.len(), |after| failing(&after).len()),
            pairs,
        }
    }

    /// Every color, whether it follows another and what a correction would make of it.
    pub fn roles(&self) -> BTreeMap<Role, RoleColor> {
        let colors = self.colors();
        let preview = self.corrected();
        Role::ALL
            .iter()
            .map(|&role| {
                let value = Rgb::from_color(role.rgb(&colors));
                let correction = preview
                    .as_ref()
                    .map(|after| Rgb::from_color(role.rgb(after)))
                    .filter(|corrected| *corrected != value);
                (
                    role,
                    RoleColor {
                        value,
                        link: self.link(role),
                        correction,
                    },
                )
            })
            .collect()
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub struct RoleColor {
    pub value: Rgb,
    pub link: Link,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub correction: Option<Rgb>,
}

/// A pair of roles whose contrast is below its target, with the ratio rounded down.
#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub struct FailingPair {
    pub foreground: Role,
    pub background: Role,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub selected: bool,
    pub ratio: f64,
    pub minimum: f64,
}

/// The pairs below target, and how many a correction would leave.
#[derive(Debug, PartialEq, Serialize, Deserialize)]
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
