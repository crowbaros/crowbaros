// SPDX-License-Identifier: MIT

use super::*;
use serde_json::{Value, json};

const GOLDEN: &str = include_str!("../../../fixtures/remote/v1/lever.json");

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Examples {
    requests: BTreeMap<String, Vec<Request>>,
    replies: Vec<Reply>,
    events: Vec<Event>,
}

#[test]
fn lever_examples_round_trip_at_their_declared_scopes() {
    let examples: Examples = serde_json::from_str(GOLDEN).unwrap();
    assert_eq!(
        serde_json::to_value(&examples).unwrap(),
        serde_json::from_str::<Value>(GOLDEN).unwrap()
    );
    assert!(!format!("{examples:?}").contains("fixture-only"));
    for (scope, requests) in examples.requests {
        for request in requests {
            assert_eq!(request.required_scope().as_str(), scope);
            let mut extra = serde_json::to_value(request).unwrap();
            extra["surface"] = json!(true);
            assert!(serde_json::from_value::<Request>(extra).is_err());
        }
    }
}

#[test]
fn local_controls_and_unlisted_arguments_have_no_remote_request() {
    for invalid in [
        json!({"type":"drawer_thread","thread":"t1"}),
        json!({"type":"answer_share","thread":"t1","request":"r","answer":"once"}),
        json!({"type":"answer_root","thread":"t1","answer":"yes"}),
        json!({"type":"stop_all"}),
        json!({"type":"delete","thread":"t1","end":true}),
        json!({"type":"answer_closing","thread":"t1","revision":"1","end":true}),
        json!({"type":"retry","thread":"t1","turn":"1","repeat":false,"move_to":{"instance":"i"}}),
        json!({"type":"remote_pair"}),
        json!({"type":"fleet","action":"list"}),
        json!({"type":"recheck","thread":"t1","task":"d1","text":"Look again"}),
        json!({"type":"recover_tasks","thread":"t1"}),
        json!({"type":"end_wait","wait":"w-1"}),
        json!({"type":"delegate_targets","thread":"t1","cwd":"/"}),
        json!({"type":"send","target":{"type":"thread","thread":"t1","shares":[]},"text":"Hi"}),
        json!({"type":"send","target":{"type":"new","instance":"i","model":"m","mode":"ask","cwd":"/"},"text":"Hi"}),
        json!({"type":"send","target":{"type":"new","project":"p","instance":"i","model":"m","mode":"ask","place":{"type":"folder","folder":"/"}},"text":"Hi"}),
        json!({"type":"prepare_copy","project":"p","key":"k","start":{"type":"current"},"folder":"/"}),
        json!({"type":"run_action","project":"p","action":"a","revision":"r","setup":true}),
        json!({"type":"update_project","project":"p","scripts":[]}),
        json!({"type":"read_text","thread":"t1","turn":"1","source":{"type":"message","path":"x"},"offset":0}),
        json!({"type":"read_image","thread":"t1","image":"i","path":"x"}),
        json!({"type":"answer","thread":"t1","prompt":"p","answer":"once","responses":{},"values":{}}),
        json!({"type":"answer_secret","thread":"t1","prompt":"p","answer":{"type":"decline","values":{}}}),
    ] {
        assert!(serde_json::from_value::<Request>(invalid.clone()).is_err(), "{invalid}");
    }
}

#[test]
fn turn_ids_preserve_levers_full_range_in_javascript() {
    let message = json!({"type":"stop","thread":"t","turn":"18446744073709551615"});
    let request: Request = serde_json::from_value(message.clone()).unwrap();
    assert!(matches!(
        request,
        Request::Stop {
            turn: TurnId(u64::MAX),
            ..
        }
    ));
    assert_eq!(serde_json::to_value(request).unwrap(), message);
    assert!(serde_json::from_value::<Request>(json!({"type":"stop","thread":"t","turn":1})).is_err());
}

#[test]
fn thread_sort_keys_preserve_signed_precision_and_reject_ambiguous_decimals() {
    for value in [i64::MIN, -1, 0, i64::MAX] {
        let encoded = serde_json::to_value(SortKey(value)).unwrap();
        assert_eq!(encoded, value.to_string());
        assert_eq!(serde_json::from_value::<SortKey>(encoded).unwrap(), SortKey(value));
    }
    for invalid in [
        json!("-0"),
        json!("01"),
        json!("+1"),
        json!("9223372036854775808"),
        json!(1),
    ] {
        assert!(serde_json::from_value::<SortKey>(invalid).is_err());
    }
}
