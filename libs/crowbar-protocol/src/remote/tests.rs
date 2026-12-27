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
            scopes: Scopes::READ_ONLY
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
