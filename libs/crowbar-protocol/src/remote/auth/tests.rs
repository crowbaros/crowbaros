// SPDX-License-Identifier: MIT

use super::*;
use serde_json::{Value, json};

const GOLDEN: &str = include_str!("../../../fixtures/remote/v1/auth.json");

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Examples {
    pairing_grant: PairingGrant,
    exchange_request: ExchangeRequest,
    proof_header: ProofHeader,
    exchange_proof_claims: ExchangeProofClaims,
    proof_claims: ProofClaims,
    upgrade_proof_claims: ProofClaims,
    session: Session,
    ticket: Ticket,
    device_list: DeviceList,
    revoke_request: RevokeRequest,
}

#[test]
fn v1_auth_messages_round_trip_without_exposing_credentials_in_debug_output() {
    let examples: Examples = serde_json::from_str(GOLDEN).unwrap();
    let encoded = serde_json::to_vec(&examples).unwrap();
    assert_eq!(serde_json::from_slice::<Examples>(&encoded).unwrap(), examples);
    assert_eq!(
        serde_json::to_value(&examples).unwrap(),
        serde_json::from_str::<Value>(GOLDEN).unwrap()
    );
    let debug = format!("{examples:?}");
    for credential in [
        examples.pairing_grant.grant,
        examples.exchange_request.grant,
        examples.session.access_token,
        examples.ticket.ticket,
    ] {
        assert!(!debug.contains(credential.as_str()));
    }
}

#[test]
fn proofs_require_public_p256_keys_and_the_token_hash_only_after_exchange() {
    let examples: Value = serde_json::from_str(GOLDEN).unwrap();
    for (path, invalid) in [
        ("/alg", json!("none")),
        ("/alg", json!({"ES256": null})),
        ("/typ", json!("JWT")),
        ("/jwk/kty", json!("oct")),
        ("/jwk/crv", json!("P-384")),
    ] {
        let mut header = examples["proof_header"].clone();
        *header.pointer_mut(path).unwrap() = invalid;
        assert!(serde_json::from_value::<ProofHeader>(header).is_err(), "{path}");
    }
    let mut header = examples["proof_header"].clone();
    header["jwk"]["d"] = json!("unsupported");
    assert!(serde_json::from_value::<ProofHeader>(header).is_err());
    assert!(serde_json::from_value::<ProofClaims>(examples["exchange_proof_claims"].clone()).is_err());
    assert!(serde_json::from_value::<ExchangeProofClaims>(examples["proof_claims"].clone()).is_err());
}

#[test]
fn sessions_cannot_downgrade_to_bearer_or_grant_reserved_scopes() {
    let examples: Value = serde_json::from_str(GOLDEN).unwrap();
    for (field, invalid) in [("token_type", json!("Bearer")), ("scopes", json!(["os:operate"]))] {
        let mut session = examples["session"].clone();
        session[field] = invalid;
        assert!(serde_json::from_value::<Session>(session).is_err(), "{field}");
    }
}

#[test]
fn device_management_and_exchange_reject_extra_fields() {
    let mut examples: Value = serde_json::from_str(GOLDEN).unwrap();
    examples["exchange_request"]["access_token"] = json!("unexpected");
    examples["revoke_request"]["all"] = json!(true);
    examples["device_list"]["devices"][0]["access_token"] = json!("unexpected");
    assert!(serde_json::from_value::<ExchangeRequest>(examples["exchange_request"].take()).is_err());
    assert!(serde_json::from_value::<RevokeRequest>(examples["revoke_request"].take()).is_err());
    assert!(serde_json::from_value::<DeviceList>(examples["device_list"].take()).is_err());
}
