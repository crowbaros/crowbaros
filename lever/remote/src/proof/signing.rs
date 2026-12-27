// SPDX-License-Identifier: MIT

use aws_lc_rs::{
    rand::SystemRandom,
    signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, KeyPair},
};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use serde_json::{Value, json};

pub(crate) struct Key(EcdsaKeyPair);

impl Key {
    pub(crate) fn new() -> Self {
        Self(EcdsaKeyPair::generate(&ECDSA_P256_SHA256_FIXED_SIGNING).unwrap())
    }

    pub(crate) fn sign(&self, method: &str, uri: &str, token: Option<&str>, now: u64, jti: &str) -> String {
        let mut claims = json!({"htm": method, "htu": uri, "iat": now, "jti": jti});
        if let Some(token) = token {
            claims["ath"] = json!(crate::digest(token.as_bytes()));
        }
        self.signed(&self.header(), &claims)
    }

    pub(super) fn header(&self) -> Value {
        let point = self.0.public_key().as_ref();
        json!({
            "typ": "dpop+jwt", "alg": "ES256",
            "jwk": {
                "kty": "EC", "crv": "P-256",
                "x": URL_SAFE_NO_PAD.encode(&point[1..33]),
                "y": URL_SAFE_NO_PAD.encode(&point[33..])
            }
        })
    }

    pub(super) fn signed(&self, header: &Value, claims: &Value) -> String {
        let encode = |value: &Value| URL_SAFE_NO_PAD.encode(value.to_string());
        let input = format!("{}.{}", encode(header), encode(claims));
        let signature = self.0.sign(&SystemRandom::new(), input.as_bytes()).unwrap();
        format!("{input}.{}", URL_SAFE_NO_PAD.encode(signature.as_ref()))
    }
}
