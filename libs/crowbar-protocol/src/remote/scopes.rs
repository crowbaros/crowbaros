// SPDX-License-Identifier: MIT

use serde::{Deserialize, Deserializer, Serialize, Serializer, de};
use std::str::FromStr;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    LeverRead,
    LeverOperate,
    LeverSecrets,
    RemoteManage,
    OsRead,
    OsOperate,
}

impl Scope {
    const ALL: [Self; 6] = [
        Self::LeverRead,
        Self::LeverOperate,
        Self::LeverSecrets,
        Self::RemoteManage,
        Self::OsRead,
        Self::OsOperate,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::LeverRead => "lever:read",
            Self::LeverOperate => "lever:operate",
            Self::LeverSecrets => "lever:secrets",
            Self::RemoteManage => "remote:manage",
            Self::OsRead => "os:read",
            Self::OsOperate => "os:operate",
        }
    }

    const fn bit(self) -> u8 {
        1 << self as u8
    }

    pub const fn is_reserved(self) -> bool {
        !Scopes::V1.contains(self)
    }
}

impl FromStr for Scope {
    type Err = &'static str;

    fn from_str(name: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .into_iter()
            .find(|scope| scope.as_str() == name)
            .ok_or("unknown scope")
    }
}

impl Serialize for Scope {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for Scope {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer)?.parse().map_err(de::Error::custom)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Scopes(u8);

impl Scopes {
    pub const READ_ONLY: Self = Self(Scope::LeverRead.bit());
    pub const PAIRING: Self = Self(Scope::LeverRead.bit() | Scope::LeverOperate.bit() | Scope::LeverSecrets.bit());
    const V1: Self = Self(Self::PAIRING.0 | Scope::RemoteManage.bit());

    pub const fn contains(self, scope: Scope) -> bool {
        self.0 & scope.bit() != 0
    }

    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    pub const fn intersection(self, other: Self) -> Self {
        Self(self.0 & other.0)
    }

    /// Only scopes both granted and requested that v1 may issue.
    pub const fn narrow(self, requested: Self) -> Self {
        self.intersection(requested).intersection(Self::V1)
    }
}

impl FromIterator<Scope> for Scopes {
    fn from_iter<T: IntoIterator<Item = Scope>>(scopes: T) -> Self {
        Self(scopes.into_iter().fold(0, |bits, scope| bits | scope.bit()))
    }
}

impl Serialize for Scopes {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_seq(Scope::ALL.into_iter().filter(|scope| self.contains(*scope)))
    }
}

impl<'de> Deserialize<'de> for Scopes {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Visitor;

        impl<'de> de::Visitor<'de> for Visitor {
            type Value = Scopes;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("an array of distinct scopes")
            }

            fn visit_seq<A: de::SeqAccess<'de>>(self, mut seq: A) -> Result<Scopes, A::Error> {
                let mut scopes = Scopes::default();
                while let Some(scope) = seq.next_element()? {
                    if scopes.contains(scope) {
                        return Err(de::Error::custom("duplicate scope"));
                    }
                    scopes.0 |= scope.bit();
                }
                Ok(scopes)
            }
        }

        deserializer.deserialize_seq(Visitor)
    }
}

pub(super) mod v1 {
    use super::*;

    fn validate(scopes: Scopes) -> Result<Scopes, &'static str> {
        if scopes == scopes.intersection(Scopes::V1) {
            Ok(scopes)
        } else {
            Err("reserved scope in v1")
        }
    }

    pub(in crate::remote) fn serialize<S: Serializer>(scopes: &Scopes, serializer: S) -> Result<S::Ok, S::Error> {
        validate(*scopes)
            .map_err(serde::ser::Error::custom)?
            .serialize(serializer)
    }

    pub(in crate::remote) fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Scopes, D::Error> {
        validate(Scopes::deserialize(deserializer)?).map_err(de::Error::custom)
    }
}

#[cfg(kani)]
mod proofs;
#[cfg(test)]
mod tests;
