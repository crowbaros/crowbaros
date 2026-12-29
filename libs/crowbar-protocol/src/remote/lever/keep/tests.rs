// SPDX-License-Identifier: MIT

use super::*;
use crate::remote::{Cursor, Frame, lever::Request};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

const V1: &str = include_str!("../../../../fixtures/remote/v1/lever.json");
const FEATURES: [(Feature, &str); Feature::ALL.len()] = [
    (
        Feature::Details,
        include_str!("../../../../fixtures/remote/v1/details.json"),
    ),
    (
        Feature::Commands,
        include_str!("../../../../fixtures/remote/v1/commands.json"),
    ),
    (
        Feature::History,
        include_str!("../../../../fixtures/remote/v1/history.json"),
    ),
    (
        Feature::Delegation,
        include_str!("../../../../fixtures/remote/v1/delegation.json"),
    ),
    (
        Feature::Diffs,
        include_str!("../../../../fixtures/remote/v1/diffs.json"),
    ),
    (
        Feature::Attachments,
        include_str!("../../../../fixtures/remote/v1/attachments.json"),
    ),
    (
        Feature::Projects,
        include_str!("../../../../fixtures/remote/v1/projects.json"),
    ),
];

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Examples {
    requests: BTreeMap<String, Vec<Request>>,
    replies: Vec<Reply>,
    events: Vec<Event>,
}

fn shapes(value: &Value, path: &str, found: &mut BTreeSet<String>) {
    match value {
        Value::Object(fields) => {
            let kind = fields.get("type").and_then(Value::as_str).unwrap_or_default();
            for (name, value) in fields {
                let path = format!("{path}<{kind}>.{name}");
                shapes(value, &path, found);
                found.insert(path);
            }
        }
        Value::Array(items) => items.iter().for_each(|item| shapes(item, path, found)),
        _ => {}
    }
}

fn shape(value: impl Serialize) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    shapes(&serde_json::to_value(value).unwrap(), "", &mut found);
    found
}

fn event(event: Event, features: Features) -> Event {
    let mut frame = Frame::Event {
        cursor: Cursor::start().unwrap(),
        event,
    };
    frame.keep(features);
    let Frame::Event { event, .. } = frame else { panic!() };
    event
}

#[test]
fn each_feature_adds_to_v1_only_for_a_session_that_reads_it() {
    let golden: Examples = serde_json::from_str(V1).unwrap();
    let replies = shape(&golden.replies);
    let turns = golden.replies.iter().filter_map(|reply| match reply {
        Reply::Turns { turns, .. } => Some(turns),
        _ => None,
    });
    let turns = turns.flatten().map(|turn| Event::Turn {
        turn: Box::new(turn.clone()),
    });
    let events = shape(golden.events.iter().cloned().chain(turns).collect::<Vec<_>>());
    let v1 = |reply: &Reply| {
        golden
            .replies
            .iter()
            .any(|known| std::mem::discriminant(known) == std::mem::discriminant(reply))
    };
    for (feature, json) in FEATURES {
        let examples: Examples = serde_json::from_str(json).unwrap();
        assert_eq!(
            serde_json::to_value(&examples).unwrap(),
            serde_json::from_str::<Value>(json).unwrap()
        );
        for (scope, requests) in &examples.requests {
            for request in requests {
                assert_eq!(request.required_scope().as_str(), scope);
                let mut extra = serde_json::to_value(request).unwrap();
                extra["surface"] = true.into();
                assert!(serde_json::from_value::<Request>(extra).is_err());
            }
        }
        for example in examples.replies {
            let mut kept = example.clone();
            kept.keep(Features::from_iter([feature]));
            assert_eq!(kept, example);
            kept.keep(Features::default());
            if v1(&kept) {
                assert!(shape(&kept).is_subset(&replies), "{kept:?}");
            }
        }
        for example in examples.events {
            assert_eq!(event(example.clone(), Features::from_iter([feature])), example);
            let kept = event(example, Features::default());
            assert!(shape(&kept).is_subset(&events), "{kept:?}");
        }
    }
}

#[test]
fn a_session_without_delegation_keeps_its_place_and_gets_no_waits() {
    let json = FEATURES
        .iter()
        .find(|(feature, _)| *feature == Feature::Delegation)
        .unwrap()
        .1;
    let golden: Examples = serde_json::from_str(json).unwrap();
    let mut waits = None;
    for example in golden.events {
        let hidden = !matches!(example, Event::Threads { .. });
        if let Event::Waits { waits: listed, .. } = &example {
            waits = Some(listed.clone());
        }
        let empty = Event::Threads {
            threads: Vec::new(),
            removed: Vec::new(),
        };
        assert_eq!(event(example, Features::default()) == empty, hidden);
    }
    let mut frame = Frame::Resync {
        cursor: Cursor::start().unwrap(),
        snapshot: Snapshot {
            waits,
            ..Snapshot::default()
        },
    };
    let json = serde_json::to_string(&frame).unwrap();
    assert_eq!(crate::remote::decode::<Frame>(json.as_bytes()).unwrap(), frame);
    frame.keep(Features::default());
    let snapshot = &serde_json::to_value(&frame).unwrap()["snapshot"];
    assert_eq!(*snapshot, serde_json::json!({"projects":[],"threads":[],"turns":[]}));
}

fn with_an_extra_field(value: &Value) -> Vec<Value> {
    match value {
        Value::Object(fields) => {
            let mut found = Vec::new();
            for (name, inner) in fields {
                for changed in with_an_extra_field(inner) {
                    let mut copy = fields.clone();
                    copy.insert(name.clone(), changed);
                    found.push(Value::Object(copy));
                }
            }
            let mut extra = fields.clone();
            extra.insert("unlisted".into(), Value::Object(Default::default()));
            found.push(Value::Object(extra));
            found
        }
        Value::Array(items) => (0..items.len())
            .flat_map(|at| {
                with_an_extra_field(&items[at]).into_iter().map(move |changed| {
                    let mut copy = items.clone();
                    copy[at] = changed;
                    Value::Array(copy)
                })
            })
            .collect(),
        _ => Vec::new(),
    }
}

#[test]
fn no_record_of_a_feature_reads_a_field_the_contract_does_not_list() {
    for (_, json) in FEATURES {
        let examples: Value = serde_json::from_str(json).unwrap();
        let requests = examples["requests"].as_object().unwrap().values();
        for request in requests.flat_map(|list| list.as_array().unwrap()) {
            for changed in with_an_extra_field(request) {
                assert!(serde_json::from_value::<Request>(changed.clone()).is_err(), "{changed}");
            }
        }
        for reply in examples["replies"].as_array().unwrap() {
            for changed in with_an_extra_field(reply) {
                assert!(serde_json::from_value::<Reply>(changed.clone()).is_err(), "{changed}");
            }
        }
        for event in examples["events"].as_array().unwrap() {
            for changed in with_an_extra_field(event) {
                assert!(serde_json::from_value::<Event>(changed.clone()).is_err(), "{changed}");
            }
        }
    }
}
