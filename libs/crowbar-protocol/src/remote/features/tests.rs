// SPDX-License-Identifier: MIT

use super::*;
use crate::remote::{Capabilities, Machine, Negotiate, Scopes, decode};
use proptest::prelude::*;
use serde_json::{Value, json};

const GOLDEN: &str = include_str!("../../../fixtures/remote/v1/features.json");

fn examples() -> (Negotiate, Value, Machine) {
    let mut golden: Value = serde_json::from_str(GOLDEN).unwrap();
    let machine = serde_json::from_value(golden["capabilities"]["machine"].clone()).unwrap();
    let request = decode(golden["negotiate"].to_string().as_bytes()).unwrap();
    (request, golden["capabilities"].take(), machine)
}

#[test]
fn negotiation_answers_with_the_features_both_ends_know() {
    let (mut request, expected, machine) = examples();
    let answer = |request: &Negotiate| serde_json::to_value(request.select(machine.clone(), Scopes::PAIRING)).unwrap();
    assert_eq!(answer(&request), expected);
    assert!(serde_json::from_value::<Capabilities>(expected.clone()).is_ok());
    request.features = Some(Features::default());
    assert_eq!(answer(&request)["features"], json!([]));
    request.features = None;
    assert!(answer(&request).get("features").is_none());
}

proptest! {
    #[test]
    fn any_offer_keeps_exactly_its_known_names(bits in any::<u16>(), strangers in prop::collection::vec("[a-z]{0,12}", 0..6)) {
        let known: Vec<_> = Feature::ALL.into_iter().filter(|feature| bits & feature.bit() != 0).collect();
        let strangers = strangers.iter().map(String::as_str).filter(|name| Feature::ALL.iter().all(|f| f.as_str() != *name));
        let offer: Vec<_> = strangers.chain(known.iter().rev().map(|f| f.as_str())).collect();
        let kept: Features = serde_json::from_value(json!(offer)).unwrap();
        prop_assert_eq!(kept, known.iter().copied().collect::<Features>());
        prop_assert_eq!(kept == Features::ALL, known.len() == Feature::ALL.len());
        let names: Vec<_> = known.iter().map(|f| f.as_str()).collect();
        prop_assert_eq!(serde_json::to_value(kept).unwrap(), json!(names));
    }
}
