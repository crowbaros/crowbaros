// SPDX-License-Identifier: MIT

use super::*;
use proptest::prelude::*;
use serde_json::{Value, json};

const GOLDEN: &str = include_str!("../../fixtures/remote/v1/protocol.json");

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Examples {
    negotiate: Negotiate,
    capabilities: Capabilities,
    unsupported: Capabilities,
    subscribe: Resume,
    resume: Resume,
    event: Frame,
    resync: Frame,
}

#[test]
fn v1_selects_only_offered_and_granted_capabilities() {
    let mut examples: Examples = serde_json::from_str(GOLDEN).unwrap();
    assert_eq!(
        serde_json::to_value(&examples).unwrap(),
        serde_json::from_str::<Value>(GOLDEN).unwrap()
    );
    let Capabilities::V1 { machine, .. } = examples.capabilities.clone() else {
        panic!()
    };
    assert_eq!(
        examples.negotiate.select(machine.clone(), Scopes::PAIRING),
        examples.capabilities
    );
    assert_eq!(
        examples.negotiate.select(machine.clone(), Scopes::READ_ONLY),
        Capabilities::V1 {
            machine: machine.clone(),
            scopes: Scopes::READ_ONLY,
            features: None
        }
    );
    examples.negotiate.versions = vec!["v2".into()];
    assert_eq!(
        examples.negotiate.select(machine, Scopes::PAIRING),
        examples.unsupported
    );
    assert!(serde_json::from_value::<Negotiate>(json!({"versions":["v1"],"scopes":[],"admin":true})).is_err());
}

#[test]
fn resume_requires_a_gapless_stream_in_one_epoch() {
    let examples: Examples = serde_json::from_str(GOLDEN).unwrap();
    assert_eq!(examples.subscribe.after, None);
    let after = examples.resume.after.unwrap();
    let Frame::Event { cursor, .. } = examples.event else {
        panic!()
    };
    let Frame::Resync { cursor: reset, .. } = examples.resync else {
        panic!()
    };
    assert!(cursor.follows(&after));
    assert!(!after.follows(&cursor));
    assert!(!cursor.follows(&cursor));
    assert!(!cursor.next().unwrap().follows(&after));
    let mut other = serde_json::to_value(&after).unwrap();
    other["epoch"] = serde_json::to_value(reset).unwrap()["epoch"].take();
    assert!(!cursor.follows(&serde_json::from_value(other).unwrap()));
}

#[test]
fn unknown_resume_fields_and_ambiguous_cursors_are_rejected() {
    let mut message = serde_json::from_str::<Value>(GOLDEN).unwrap()["resume"].take();
    let mut extra = message.clone();
    extra["token"] = json!("unexpected");
    assert!(serde_json::from_value::<Resume>(extra).is_err());
    for invalid in [
        json!(1),
        json!("01"),
        json!("+1"),
        json!("-1"),
        json!("18446744073709551616"),
    ] {
        message["after"]["sequence"] = invalid;
        assert!(serde_json::from_value::<Resume>(message.clone()).is_err());
    }
    message["after"]["sequence"] = json!("0");
    message["after"]["epoch"] = json!("");
    assert!(serde_json::from_value::<Resume>(message).is_err());
}

#[test]
fn a_rename_preserves_the_generated_machine_id() {
    let id = MachineId::generate().unwrap();
    let machine = Machine {
        id: id.clone(),
        name: "Desktop".into(),
    };
    let mut restored = serde_json::from_slice::<Machine>(&serde_json::to_vec(&machine).unwrap()).unwrap();
    restored.name = "Studio".into();
    assert_eq!(restored.id, id);
    assert_eq!(id.as_str().len(), 32);
    assert_ne!(machine.name, restored.name);
}

proptest! {
    #[test]
    fn only_canonical_machine_ids_round_trip(value in prop_oneof![any::<String>(), "[0-9a-f]{32}", "[0-9A-F]{32}"]) {
        let parsed = serde_json::from_value::<MachineId>(json!(value));
        let valid = value.len() == 32 && value.chars().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase());
        prop_assert_eq!(parsed.is_ok(), valid);
        if let Ok(id) = parsed {
            prop_assert_eq!(serde_json::to_value(id).unwrap(), json!(value));
        }
    }

    #[test]
    fn every_sequence_is_lossless_and_never_wraps(sequence in prop_oneof![any::<u64>(),Just(u64::MAX),Just(0u64)]) {
        let mut wire = serde_json::to_value(Cursor::start().unwrap()).unwrap();
        wire["sequence"] = json!(sequence.to_string());
        let cursor: Cursor = serde_json::from_value(wire.clone()).unwrap();
        prop_assert_eq!(serde_json::to_value(&cursor).unwrap(), wire.clone());
        if let Some(next) = cursor.next() {
            prop_assert!(next.follows(&cursor));
            wire["sequence"] = json!((sequence + 1).to_string());
            prop_assert_eq!(serde_json::to_value(next).unwrap(), wire);
        } else {
            prop_assert_eq!(sequence, u64::MAX);
        }
    }
}

#[test]
fn remote_messages_are_single_objects() {
    assert!(decode::<Negotiate>(br#"[["v1"],["lever:read"]]"#).is_err());
    assert!(decode::<auth::RevokeRequest>(br#"["device-1"]"#).is_err());
    assert!(decode::<Resume>(b"[null]").is_err());
    assert!(decode::<Resume>(br#"{"after":null} {}"#).is_err());
    assert!(decode::<Resume>(br#"{"after":null,"after":null}"#).is_err());
    assert_eq!(decode::<Resume>(br#"{"after":null}"#).unwrap().after, None);
}

#[test]
fn a_read_includes_deltas_through_its_cursor_only() {
    let read = |sequence: &str| {
        let wire = json!({"type":"turns","turns":[],"more":false,
            "cursor":{"epoch":"1123456789abcdef0123456789abcdef","sequence":sequence}});
        let lever::Reply::Turns { cursor, .. } = decode(&serde_json::to_vec(&wire).unwrap()).unwrap() else {
            panic!()
        };
        cursor
    };
    let delta = read("8");
    assert_eq!(delta.is_after(&read("7")), Some(true));
    assert_eq!(delta.is_after(&read("8")), Some(false));
    assert_eq!(delta.is_after(&read("9")), Some(false));
    assert_eq!(delta.is_after(&Cursor::start().unwrap()), None);
}

#[test]
fn nested_request_objects_cannot_be_positional_arrays() {
    assert!(decode::<Resume>(br#"{"after":["1123456789abcdef0123456789abcdef","7"]}"#).is_err());
    assert!(decode::<auth::ProofHeader>(br#"{"typ":"dpop+jwt","alg":"ES256","jwk":["EC","P-256","x","y"]}"#).is_err());
    for message in [
        r#"{"type":"send","target":["thread","t1"],"text":"Hi"}"#,
        r#"{"type":"answer_secret","thread":"t","prompt":"p","answer":["decline"]}"#,
        r#"{"type":"read_text","thread":"t","turn":"1","source":["message"],"offset":0}"#,
    ] {
        assert!(decode::<lever::Request>(message.as_bytes()).is_err(), "{message}");
    }
}

#[test]
fn nested_records_in_responses_and_streams_keep_their_field_names() {
    let mut auth = serde_json::from_str::<Value>(include_str!("../../fixtures/remote/v1/auth.json")).unwrap();
    auth["pairing_grant"]["machine"] = json!(["0123456789abcdef0123456789abcdef", "Desktop"]);
    auth["session"]["cnf"] = json!(["thumbprint"]);
    assert!(serde_json::from_value::<auth::PairingGrant>(auth["pairing_grant"].take()).is_err());
    assert!(serde_json::from_value::<auth::Session>(auth["session"].take()).is_err());
    let mut frame = serde_json::from_str::<Value>(GOLDEN).unwrap()["resync"].take();
    frame["snapshot"]["projects"] = json!([["p1", "Demo"]]);
    assert!(serde_json::from_value::<Frame>(frame).is_err());
}
