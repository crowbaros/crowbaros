// SPDX-License-Identifier: MIT

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// A part of the contract that adds requests, or fields and events of v1 records.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Feature {
    Details,
    Commands,
    History,
    Delegation,
    Diffs,
    Attachments,
    Projects,
}

impl Feature {
    pub const ALL: [Self; 7] = [
        Self::Details,
        Self::Commands,
        Self::History,
        Self::Delegation,
        Self::Diffs,
        Self::Attachments,
        Self::Projects,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Details => "details",
            Self::Commands => "commands",
            Self::History => "history",
            Self::Delegation => "delegation",
            Self::Diffs => "diffs",
            Self::Attachments => "attachments",
            Self::Projects => "projects",
        }
    }

    const fn bit(self) -> u16 {
        1 << self as u16
    }
}

/// The features both ends know. Names this host does not know are left out.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Features(u16);

impl Features {
    pub const ALL: Self = Self((1 << Feature::ALL.len()) - 1);

    pub const fn contains(self, feature: Feature) -> bool {
        self.0 & feature.bit() != 0
    }

    pub const fn is_empty(&self) -> bool {
        self.0 == 0
    }
}

impl FromIterator<Feature> for Features {
    fn from_iter<T: IntoIterator<Item = Feature>>(features: T) -> Self {
        Self(features.into_iter().fold(0, |bits, feature| bits | feature.bit()))
    }
}

impl Serialize for Features {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let names = Feature::ALL.into_iter().filter(|feature| self.contains(*feature));
        serializer.collect_seq(names.map(Feature::as_str))
    }
}

impl<'de> Deserialize<'de> for Features {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let names = Vec::<String>::deserialize(deserializer)?;
        Ok(Feature::ALL
            .into_iter()
            .filter(|feature| names.iter().any(|name| name == feature.as_str()))
            .collect())
    }
}

#[cfg(test)]
mod tests;
