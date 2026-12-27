// SPDX-License-Identifier: MIT

use super::{signing::Key, verify};
use crate::digest;
use proptest::prelude::*;
use serde_json::{Value, json};
use std::collections::BTreeMap;

const URI: &str = "https://example.org/api/v1/auth/ticket";
const TOKEN: Option<&str> = Some("test-token");

#[test]
fn proof_binds_the_signed_bytes_public_key_and_token() {
    let key = Key::new();
    let other = Key::new();
    let jwt = key.sign("POST", URI, TOKEN, 100, "one");
    let verified = verify(&jwt, "POST", URI, TOKEN, 100).unwrap();
    let sorted: BTreeMap<String, String> = serde_json::from_value(key.header()["jwk"].take()).unwrap();
    assert_eq!(verified.jkt, digest(&serde_json::to_vec(&sorted).unwrap()));
    assert!(verify(&jwt, "GET", URI, TOKEN, 100).is_err());
    assert!(verify(&jwt, "POST", URI, Some("other"), 100).is_err());
    assert!(verify(&jwt, "POST", URI, None, 100).is_err());
    let claims = json!({"htm":"POST", "htu":URI, "iat":100, "jti":"one"});
    let exchange = key.signed(&key.header(), &claims);
    assert!(verify(&exchange, "POST", URI, TOKEN, 100).is_err());
    assert_eq!(
        verify(&exchange, "POST", URI, None, 100).unwrap().replay,
        verified.replay
    );
    let mismatch = other.signed(&key.header(), &claims);
    assert!(verify(&mismatch, "POST", URI, None, 100).is_err());
    let (input, _) = exchange.rsplit_once('.').unwrap();
    for invalid in ["", "x.y.z", &format!("{input}.AA"), &format!("{exchange}.more")] {
        assert!(verify(invalid, "POST", URI, None, 100).is_err());
    }
}

#[test]
fn even_correctly_signed_proofs_require_a_public_p256_key_and_strict_claims() {
    let key = Key::new();
    let claims = json!({"htm":"POST", "htu":URI, "iat":100, "jti":"one"});
    let reject = |header: &Value, body: &Value| {
        assert!(verify(&key.signed(header, body), "POST", URI, None, 100).is_err());
    };
    let mut header = key.header();
    header["jwk"]["d"] = json!("forbidden");
    reject(&header, &claims);
    let mut header = key.header();
    header["alg"] = json!("none");
    reject(&header, &claims);
    let mut blank = claims.clone();
    blank["jti"] = json!("  ");
    reject(&key.header(), &blank);
    reject(&key.header(), &json!(["one", "POST", URI, 100]));
}

#[test]
fn only_the_normalized_https_target_matches() {
    let key = Key::new();
    let accepts = |uri| verify(&key.sign("POST", uri, TOKEN, 100, "one"), "POST", URI, TOKEN, 100).is_ok();
    assert!(accepts("HTTPS://EXAMPLE.ORG:443/api/v1/auth/ticket"));
    for uri in [
        "http://example.org/api/v1/auth/ticket",
        "https://example.org:444/api/v1/auth/ticket",
        "https://example.org/api/v1/auth/renew",
        "https://other.example.org/api/v1/auth/ticket",
        "https://example.org/api/v1/auth/ticket?query",
        "https://example.org/api/v1/auth/ticket#fragment",
        "https://@example.org/api/v1/auth/ticket",
        "https:example.org/api/v1/auth/ticket",
    ] {
        assert!(!accepts(uri), "{uri}");
    }
}

proptest! {
    #[test]
    fn replay_lifetime_covers_every_accepted_clock_offset(iat in 128u64..u64::MAX-128, skew in -120i64..=120) {
        let jwt = Key::new().sign("POST", URI, TOKEN, iat, "one");
        let now = iat.saturating_add_signed(skew);
        let result = verify(&jwt, "POST", URI, TOKEN, now);
        prop_assert_eq!(result.is_ok(), (-60..=60).contains(&skew));
        if let Ok(proof) = result {
            prop_assert!(now < proof.expires_at);
            prop_assert_eq!(proof.expires_at, iat + 61);
        }
    }
}
