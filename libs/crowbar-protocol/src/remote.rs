// SPDX-License-Identifier: MIT

pub mod auth;
pub mod control;
mod cursor;
mod features;
pub mod lever;
mod scopes;

pub use crate::lever::SecretValue as Secret;
pub use cursor::{Cursor, Resume};
pub use features::{Feature, Features};
pub use scopes::{Scope, Scopes};

use serde::{Deserialize, Serialize};

/// Decode one JSON object at the HTTP, DPoP or WebSocket boundary.
pub fn decode<'de, T: Deserialize<'de>>(bytes: &'de [u8]) -> serde_json::Result<T> {
    let mut json = serde_json::Deserializer::from_slice(bytes);
    let message = object(&mut json)?;
    json.end()?;
    Ok(message)
}

fn object<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(deserializer: D) -> Result<T, D::Error> {
    use serde::de::{MapAccess, Visitor, value::MapAccessDeserializer};
    use std::marker::PhantomData;

    struct Object<T>(PhantomData<T>);

    impl<'de, T: Deserialize<'de>> Visitor<'de> for Object<T> {
        type Value = T;

        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("a remote message object")
        }

        fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<T, A::Error> {
            T::deserialize(MapAccessDeserializer::new(map))
        }
    }

    deserializer.deserialize_map(Object(PhantomData))
}

#[derive(Deserialize)]
#[serde(transparent, bound(deserialize = "T: Deserialize<'de>"))]
struct Record<T>(#[serde(deserialize_with = "object")] T);

fn records<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(deserializer: D) -> Result<Vec<T>, D::Error> {
    Ok(Vec::<Record<T>>::deserialize(deserializer)?
        .into_iter()
        .map(|item| item.0)
        .collect())
}

fn optional_record<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
    deserializer: D,
) -> Result<Option<T>, D::Error> {
    Ok(Option::<Record<T>>::deserialize(deserializer)?.map(|item| item.0))
}

fn optional_records<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
    deserializer: D,
) -> Result<Option<Vec<T>>, D::Error> {
    Ok(
        Option::<Vec<Record<T>>>::deserialize(deserializer)?
            .map(|items| items.into_iter().map(|item| item.0).collect()),
    )
}

pub mod routes {
    pub const EXCHANGE: &str = "/api/v1/auth/exchange";
    pub const RENEW: &str = "/api/v1/auth/renew";
    pub const NEGOTIATE: &str = "/api/v1/auth/negotiate";
    pub const TICKET: &str = "/api/v1/auth/ticket";
    pub const DEVICES: &str = "/api/v1/auth/devices";
    pub const REVOKE: &str = "/api/v1/auth/revoke";
    pub const LEVER: &str = "/api/v1/lever/request";
    pub const STREAM: &str = "/ws/v1";
    pub const RESERVED_SYSTEM_PREFIX: &str = "/api/v1/system/";
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String")]
struct Identifier(String);

impl Identifier {
    fn generate() -> Result<Self, getrandom::Error> {
        let mut bytes = [0; 16];
        getrandom::fill(&mut bytes)?;
        Ok(Self(format!("{:032x}", u128::from_be_bytes(bytes))))
    }
}

impl TryFrom<String> for Identifier {
    type Error = &'static str;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        if value.len() == 32 && value.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
            Ok(Self(value))
        } else {
            Err("expected 32 lowercase hexadecimal digits")
        }
    }
}

/// Generate once and persist across renames, reconnects and server restarts.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct MachineId(Identifier);

impl MachineId {
    pub fn generate() -> Result<Self, getrandom::Error> {
        Identifier::generate().map(Self)
    }

    pub fn as_str(&self) -> &str {
        &self.0.0
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Machine {
    pub id: MachineId,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Negotiate {
    pub versions: Vec<String>,
    pub scopes: Scopes,
    /// Left out, the session receives v1 records alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub features: Option<Features>,
}

impl Negotiate {
    pub fn select(&self, machine: Machine, granted: Scopes) -> Capabilities {
        if self.versions.iter().any(|v| v == "v1") {
            Capabilities::V1 {
                machine,
                scopes: granted.narrow(self.scopes),
                features: self.features,
            }
        } else {
            Capabilities::Unsupported {}
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "version", rename_all = "snake_case", deny_unknown_fields)]
pub enum Capabilities {
    V1 {
        #[serde(deserialize_with = "object")]
        machine: Machine,
        #[serde(with = "scopes::v1")]
        scopes: Scopes,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        features: Option<Features>,
    },
    Unsupported {},
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Frame {
    Event {
        #[serde(deserialize_with = "object")]
        cursor: Cursor,
        #[serde(deserialize_with = "object")]
        event: lever::Event,
    },
    Resync {
        #[serde(deserialize_with = "object")]
        cursor: Cursor,
        #[serde(deserialize_with = "object")]
        snapshot: lever::Snapshot,
    },
}

impl Frame {
    /// Leave out what a session with these features cannot read.
    pub fn keep(&mut self, features: Features) {
        match self {
            Self::Event { event, .. } => event.keep(features),
            Self::Resync { snapshot, .. } => snapshot.keep(features),
        }
    }
}

mod decimal {
    use serde::{Deserialize, Deserializer, Serializer, de};

    pub(super) fn serialize<S: Serializer>(value: &u64, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(value)
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u64, D::Error> {
        let text = String::deserialize(deserializer)?;
        let value = text.parse::<u64>().map_err(de::Error::custom)?;
        if value.to_string() != text {
            return Err(de::Error::custom("expected canonical unsigned decimal"));
        }
        Ok(value)
    }
}

#[cfg(test)]
mod tests;
