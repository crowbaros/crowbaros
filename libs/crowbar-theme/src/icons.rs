// SPDX-License-Identifier: MIT

use crate::preferences::present;
use serde::{Deserialize, Serialize};
use std::fmt;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Treatment {
    #[default]
    Outline,
    Solid,
    Duotone,
}

impl fmt::Display for Treatment {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self:?}")
    }
}

impl Treatment {
    pub const ALL: [Self; 3] = [Self::Outline, Self::Solid, Self::Duotone];
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FolderColor {
    #[default]
    Accent,
    Blue,
    Teal,
    Gold,
    Rose,
    Violet,
    Neutral,
}

impl fmt::Display for FolderColor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self:?}")
    }
}

impl FolderColor {
    pub const ALL: [Self; 7] = [
        Self::Accent,
        Self::Blue,
        Self::Teal,
        Self::Gold,
        Self::Rose,
        Self::Violet,
        Self::Neutral,
    ];
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct IconStyle {
    pub treatment: Treatment,
    pub folder: FolderColor,
}

impl fmt::Display for IconStyle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?} · {:?} folders", self.treatment, self.folder)
    }
}

impl IconStyle {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct IconEdits {
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "present")]
    pub treatment: Option<Treatment>,
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "present")]
    pub folder: Option<FolderColor>,
}

impl IconEdits {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    pub fn apply(self, icons: &mut IconStyle) {
        if let Some(treatment) = self.treatment {
            icons.treatment = treatment;
        }
        if let Some(folder) = self.folder {
            icons.folder = folder;
        }
    }
}
