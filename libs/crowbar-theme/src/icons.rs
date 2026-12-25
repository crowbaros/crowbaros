// SPDX-License-Identifier: MIT

use crate::{
    json::{present, readable},
    names::ShortName,
};
use serde::{Deserialize, Deserializer, Serialize};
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

/// The folder name of an icon theme, as `~/.local/share/icons` and `/usr/share/icons` hold them.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PackName(ShortName);

impl PackName {
    /// Every icon theme falls back to this one, so it is no choice of its own.
    pub const FALLBACK: &str = "hicolor";

    pub fn new(name: &str) -> Result<Self, InvalidPackName> {
        let plain = |byte: u8| byte.is_ascii_alphanumeric() || b" -_.+".contains(&byte);
        if !name.starts_with(|first: char| first.is_ascii_alphanumeric())
            || name.ends_with(' ')
            || !name.bytes().all(plain)
            || [Self::FALLBACK, AppIcons::OWN].contains(&name)
        {
            return Err(InvalidPackName);
        }
        ShortName::new(name).map(Self).ok_or(InvalidPackName)
    }

    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

impl fmt::Debug for PackName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl fmt::Display for PackName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InvalidPackName;

impl fmt::Display for InvalidPackName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Choose own, or the folder name of an installed icon pack.")
    }
}

impl std::error::Error for InvalidPackName {}

/// Which icons other apps wear in the launcher, the dock and the switcher.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub enum AppIcons {
    /// The icon each app brings along.
    #[default]
    Own,
    /// The icons of a pack, and the app's own where the pack has none.
    Pack(PackName),
}

impl AppIcons {
    pub const OWN: &str = "own";

    pub fn pack(&self) -> Option<PackName> {
        match self {
            Self::Own => None,
            Self::Pack(name) => Some(*name),
        }
    }
}

impl std::str::FromStr for AppIcons {
    type Err = InvalidPackName;

    fn from_str(name: &str) -> Result<Self, Self::Err> {
        if name == Self::OWN {
            Ok(Self::Own)
        } else {
            PackName::new(name).map(Self::Pack)
        }
    }
}

impl TryFrom<String> for AppIcons {
    type Error = InvalidPackName;

    fn try_from(name: String) -> Result<Self, Self::Error> {
        name.parse()
    }
}

impl From<AppIcons> for String {
    fn from(icons: AppIcons) -> Self {
        icons.to_string()
    }
}

impl fmt::Display for AppIcons {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Own => f.write_str(Self::OWN),
            Self::Pack(name) => name.fmt(f),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct IconStyle {
    pub treatment: Treatment,
    pub folder: FolderColor,
    #[serde(deserialize_with = "apps")]
    pub apps: AppIcons,
}

fn apps<'de, D: Deserializer<'de>>(deserializer: D) -> Result<AppIcons, D::Error> {
    readable(deserializer).map(Option::unwrap_or_default)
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
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "present")]
    pub apps: Option<AppIcons>,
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
        if let Some(apps) = self.apps {
            icons.apps = apps;
        }
    }
}
