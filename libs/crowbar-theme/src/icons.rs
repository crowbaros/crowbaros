// SPDX-License-Identifier: MIT

use crate::personalization::present;
use crate::personalization::{Field, Resolved};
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
#[serde(deny_unknown_fields)]
pub struct IconStyle {
    pub treatment: Treatment,
    pub folder: FolderColor,
}

impl fmt::Display for IconStyle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?} · {:?} folders", self.treatment, self.folder)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Adjustments {
    pub treatment: Option<Treatment>,
    pub folder: Option<FolderColor>,
}

impl Adjustments {
    pub fn style(self) -> IconStyle {
        IconStyle {
            treatment: self.treatment.unwrap_or_default(),
            folder: self.folder.unwrap_or_default(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Icons {
    pub adjustment: Adjustments,
    pub locked: Option<IconStyle>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResolvedIcons {
    pub treatment: Resolved<Treatment>,
    pub folder: Resolved<FolderColor>,
}

impl Icons {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    pub fn resolve(self, studio: bool) -> ResolvedIcons {
        ResolvedIcons {
            treatment: Field {
                locked: self.locked.map(|style| style.treatment),
                adjustment: self.adjustment.treatment,
                ..Default::default()
            }
            .resolve(Treatment::default()),
            folder: Field {
                locked: self.locked.map(|style| style.folder),
                adjustment: self.adjustment.folder,
                studio: studio.then_some(FolderColor::Neutral),
                ..Default::default()
            }
            .resolve(FolderColor::default()),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Reset {
    Treatment,
    Folder,
    Both,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct IconEdits {
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "present")]
    pub treatment: Option<Treatment>,
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "present")]
    pub folder: Option<FolderColor>,
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "present")]
    pub reset: Option<Reset>,
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "present")]
    pub lock: Option<bool>,
}

impl IconEdits {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    pub(crate) fn edits_treatment(self) -> bool {
        self.treatment.is_some() || matches!(self.reset, Some(Reset::Treatment | Reset::Both))
    }

    pub(crate) fn edits_folder(self) -> bool {
        self.folder.is_some() || matches!(self.reset, Some(Reset::Folder | Reset::Both))
    }

    pub fn apply(self, icons: &mut Icons) {
        if self.edits_treatment() {
            icons.adjustment.treatment = self.treatment;
        }
        if self.edits_folder() {
            icons.adjustment.folder = self.folder;
        }
        if let Some(lock) = self.lock {
            let local = icons.adjustment.style();
            let mut style = icons.locked.unwrap_or(local);
            if self.edits_treatment() {
                style.treatment = local.treatment;
            }
            if self.edits_folder() {
                style.folder = local.folder;
            }
            icons.locked = lock.then_some(style);
        }
    }
}
