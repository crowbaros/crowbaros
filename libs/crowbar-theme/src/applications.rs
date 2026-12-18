// SPDX-License-Identifier: MIT

use crate::Theme;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fmt};

/// Programs that can take a palette independently of the desktop.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Application {
    Editor,
    Foot,
    Ghostty,
}

impl Application {
    pub const ALL: [Self; 3] = [Self::Editor, Self::Foot, Self::Ghostty];

    pub fn label(self) -> &'static str {
        match self {
            Self::Editor => "Editor",
            Self::Foot => "Foot",
            Self::Ghostty => "Ghostty",
        }
    }
}

pub type AppChoices = BTreeMap<Application, AppChoice>;

/// A specific theme names both its catalog ID and the origin the person selected.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub enum AppChoice {
    #[default]
    FollowDesktop,
    AlwaysDark,
    AlwaysLight,
    Specific {
        id: String,
        personal: bool,
    },
    LeaveUnchanged,
}

impl TryFrom<String> for AppChoice {
    type Error = &'static str;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Ok(match value.as_str() {
            "follow-desktop" => Self::FollowDesktop,
            "always-dark" => Self::AlwaysDark,
            "always-light" => Self::AlwaysLight,
            "leave-unchanged" => Self::LeaveUnchanged,
            _ => match value.split_once(':') {
                Some((origin @ ("installed" | "personal"), id)) if crate::validate_slug(id).is_ok() => Self::Specific {
                    id: id.to_owned(),
                    personal: origin == "personal",
                },
                _ => {
                    return Err(
                        "Choose follow-desktop, always-dark, always-light, installed:ID, personal:ID or leave-unchanged.",
                    );
                }
            },
        })
    }
}

impl From<AppChoice> for String {
    fn from(choice: AppChoice) -> Self {
        match choice {
            AppChoice::FollowDesktop => "follow-desktop".into(),
            AppChoice::AlwaysDark => "always-dark".into(),
            AppChoice::AlwaysLight => "always-light".into(),
            AppChoice::Specific { id, personal } => {
                let origin = if personal { "personal" } else { "installed" };
                format!("{origin}:{id}")
            }
            AppChoice::LeaveUnchanged => "leave-unchanged".into(),
        }
    }
}

impl fmt::Display for AppChoice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::FollowDesktop => f.write_str("Follow desktop"),
            Self::AlwaysDark => f.write_str("Always dark"),
            Self::AlwaysLight => f.write_str("Always light"),
            Self::Specific { id, personal } => {
                let origin = if *personal { "personal" } else { "installed" };
                write!(f, "Specific theme · {id} ({origin})")
            }
            Self::LeaveUnchanged => f.write_str("Leave unchanged"),
        }
    }
}

/// The catalog result before applying the person's locks and accessibility requirements.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppDesign<'a> {
    Desktop,
    Selected(&'a Theme),
    Unavailable,
    Unchanged,
}

impl AppChoice {
    pub(crate) fn follows_tone(&self) -> bool {
        matches!(self, Self::AlwaysDark | Self::AlwaysLight)
    }

    pub fn specific(theme: &Theme) -> Self {
        Self::Specific {
            id: theme.id.clone(),
            personal: !theme.builtin,
        }
    }
}
