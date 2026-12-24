// SPDX-License-Identifier: MIT

use super::{Interface, Monospace, Pairing, Typography, Weight};
use crate::preferences::present;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct FontEdits {
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "present")]
    pub pairing: Option<Pairing>,
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "present")]
    pub interface_family: Option<Interface>,
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "present")]
    pub interface_weight: Option<Weight>,
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "present")]
    pub monospace_family: Option<Monospace>,
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "present")]
    pub monospace_weight: Option<Weight>,
}

impl FontEdits {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// A family named beside a pairing wins over the pairing's own.
    pub fn apply(self, fonts: &mut Typography) {
        if let Some(pairing) = self.pairing {
            (fonts.interface.family, fonts.monospace.family) = pairing.families();
        }
        if let Some(family) = self.interface_family {
            fonts.interface.family = family;
        }
        if let Some(weight) = self.interface_weight {
            fonts.interface.weight = weight;
        }
        if let Some(family) = self.monospace_family {
            fonts.monospace.family = family;
        }
        if let Some(weight) = self.monospace_weight {
            fonts.monospace.weight = weight;
        }
    }
}
