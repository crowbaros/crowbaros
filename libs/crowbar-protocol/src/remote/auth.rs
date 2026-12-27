// SPDX-License-Identifier: MIT

use super::{Machine, Scopes, Secret};
use serde::{Deserialize, Deserializer, Serialize, Serializer, de};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PairingGrant {
    #[serde(deserialize_with = "super::object")]
    pub machine: Machine,
    pub origin: String,
    pub grant: Secret,
    #[serde(with = "super::scopes::v1")]
    pub scopes: Scopes,
    pub expires_at: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExchangeRequest {
    pub grant: Secret,
    pub device_name: String,
    pub scopes: Scopes,
}

macro_rules! literal {
    ($name:ident, $text:literal) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub struct $name;

        impl Serialize for $name {
            fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                serializer.serialize_str($text)
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                if String::deserialize(deserializer)? == $text {
                    Ok(Self)
                } else {
                    Err(de::Error::custom(concat!("expected ", $text)))
                }
            }
        }
    };
}

literal!(ProofType, "dpop+jwt");
literal!(Algorithm, "ES256");
literal!(KeyType, "EC");
literal!(Curve, "P-256");
literal!(TokenType, "DPoP");

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PublicKey {
    pub kty: KeyType,
    pub crv: Curve,
    pub x: String,
    pub y: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProofHeader {
    pub typ: ProofType,
    pub alg: Algorithm,
    #[serde(deserialize_with = "super::object")]
    pub jwk: PublicKey,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExchangeProofClaims {
    pub jti: String,
    pub htm: String,
    pub htu: String,
    pub iat: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProofClaims {
    pub jti: String,
    pub htm: String,
    pub htu: String,
    pub iat: u64,
    pub ath: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Confirmation {
    pub jkt: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Session {
    pub device_id: String,
    pub token_type: TokenType,
    pub access_token: Secret,
    #[serde(deserialize_with = "super::object")]
    pub cnf: Confirmation,
    #[serde(with = "super::scopes::v1")]
    pub scopes: Scopes,
    pub expires_at: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Ticket {
    pub ticket: Secret,
    #[serde(deserialize_with = "super::object")]
    pub cnf: Confirmation,
    pub expires_at: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Device {
    pub device_id: String,
    pub device_name: String,
    #[serde(with = "super::scopes::v1")]
    pub scopes: Scopes,
    pub created_at: u64,
    pub last_used_at: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeviceList {
    #[serde(deserialize_with = "super::records")]
    pub devices: Vec<Device>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RevokeRequest {
    pub device_id: String,
}

#[cfg(test)]
mod tests;
