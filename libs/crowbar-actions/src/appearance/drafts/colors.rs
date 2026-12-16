// SPDX-License-Identifier: MIT

use super::Draft;
use crate::ActionError;
use crowbar_theme::{
    color::Rgb,
    editing::{ColorPlan, Role},
};
use serde::{Deserialize, Serialize};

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
    pub fn correction(&self) -> Option<ColorPlan> {
        self.plan.correction(self.variant, |plan| self.colors_with(plan))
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
