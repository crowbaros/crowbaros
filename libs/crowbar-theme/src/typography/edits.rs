// SPDX-License-Identifier: MIT

use super::{Font, Interface, Monospace, Pairing, Size, Typography, Weight};
use serde::{Deserialize, Deserializer, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Reset {
    Interface,
    Monospace,
    Both,
}

fn present<'de, D: Deserializer<'de>, T: Deserialize<'de>>(deserializer: D) -> Result<Option<T>, D::Error> {
    T::deserialize(deserializer).map(Some)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct FontEdits {
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "present")]
    pub pairing: Option<Pairing>,
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "present")]
    pub reset: Option<Reset>,
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "present")]
    pub interface_family: Option<Interface>,
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "present")]
    pub interface_size: Option<Size>,
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "present")]
    pub interface_weight: Option<Weight>,
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "present")]
    pub monospace_family: Option<Monospace>,
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "present")]
    pub monospace_size: Option<Size>,
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "present")]
    pub monospace_weight: Option<Weight>,
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "present")]
    pub lock_interface: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "present")]
    pub lock_monospace: Option<bool>,
}

impl FontEdits {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    pub(crate) fn edits_interface(self) -> bool {
        self.pairing.is_some()
            || matches!(self.reset, Some(Reset::Interface | Reset::Both))
            || self.interface_family.is_some()
            || self.interface_size.is_some()
            || self.interface_weight.is_some()
    }

    pub(crate) fn edits_monospace(self) -> bool {
        self.pairing.is_some()
            || matches!(self.reset, Some(Reset::Monospace | Reset::Both))
            || self.monospace_family.is_some()
            || self.monospace_size.is_some()
            || self.monospace_weight.is_some()
    }

    pub fn apply(self, fonts: &mut Typography) {
        let local = &mut fonts.adjustment;
        if matches!(self.reset, Some(Reset::Interface | Reset::Both)) {
            local.interface = None;
        }
        if matches!(self.reset, Some(Reset::Monospace | Reset::Both)) {
            local.monospace = None;
        }
        if let Some(pair) = self.pairing {
            local.pair(pair);
        }
        adjust(
            &mut local.interface,
            self.interface_family,
            self.interface_size,
            self.interface_weight,
        );
        adjust(
            &mut local.monospace,
            self.monospace_family,
            self.monospace_size,
            self.monospace_weight,
        );
        if let Some(lock) = self.lock_interface
            && (!lock || self.edits_interface() || fonts.locked.interface.is_none())
        {
            fonts.locked.interface = lock.then(|| local.interface.unwrap_or_default());
        }
        if let Some(lock) = self.lock_monospace
            && (!lock || self.edits_monospace() || fonts.locked.monospace.is_none())
        {
            fonts.locked.monospace = lock.then(|| local.monospace.unwrap_or_default());
        }
    }
}

fn adjust<F: Default>(local: &mut Option<Font<F>>, family: Option<F>, size: Option<Size>, weight: Option<Weight>) {
    if let Some(family) = family {
        local.get_or_insert_default().family = family;
    }
    if let Some(size) = size {
        local.get_or_insert_default().size = size;
    }
    if let Some(weight) = weight {
        local.get_or_insert_default().weight = weight;
    }
}
