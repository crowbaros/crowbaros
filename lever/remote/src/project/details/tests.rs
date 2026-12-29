// SPDX-License-Identifier: MIT

use super::*;
use crate::project;
use proptest::prelude::*;
use serde_json::{Value, from_value, json};

fn work<'a>(rows: &'a [wire::Row], id: &str) -> &'a wire::Work {
    let nested = |row: &'a wire::Row| match row {
        wire::Row::Work { work, .. } => vec![work],
        wire::Row::Subagent { items, .. } => items
            .iter()
            .filter_map(|item| match item {
                wire::SubagentItem::Work { work } => Some(work),
                wire::SubagentItem::Message { .. } => None,
            })
            .collect(),
        _ => vec![],
    };
    rows.iter().flat_map(nested).find(|work| work.id == id).unwrap()
}

#[test]
fn an_act_shows_the_newest_decision_about_it_and_never_one_that_waits() {
    let ask = |state: &str, answer: Option<&str>| json!({"request":"r","act":"a","state":state,"answer":answer});
    for (state, requests, expected) in [
        ("working", vec![], None),
        ("working", vec![ask("waiting", None)], None),
        ("interrupted", vec![ask("waiting", None)], Some(Outcome::Withdrawn)),
        ("done", vec![ask("withdrawn", None)], Some(Outcome::Withdrawn)),
        ("done", vec![ask("answered", Some("once"))], Some(Outcome::Allowed)),
        (
            "done",
            vec![ask("answered", Some("always"))],
            Some(Outcome::AlwaysAllowed),
        ),
        ("done", vec![ask("answered", Some("no"))], Some(Outcome::Declined)),
        ("done", vec![ask("answered", Some("never"))], Some(Outcome::Declined)),
        (
            "done",
            vec![ask("answered", Some("a-later-word"))],
            Some(Outcome::Answered),
        ),
        ("done", vec![ask("answered", None)], Some(Outcome::Answered)),
        ("done", vec![ask("a-later-word", None)], None),
        (
            "working",
            vec![ask("answered", Some("no")), ask("answered", Some("once"))],
            Some(Outcome::Allowed),
        ),
        ("working", vec![ask("answered", Some("no")), ask("waiting", None)], None),
    ] {
        let record = from_value(json!({
            "turn":1,"message":"Go","state":state,"acts":[{"act":"a"},{"act":"b"}],
            "subagents":[{"subagent":"s","acts":[{"act":"a"}]}],"requests":requests
        }))
        .unwrap();
        let turn = project::turn("t", &record, None);
        assert_eq!(work(&turn.rows[..1], "a").outcome, expected, "{requests:?}");
        assert_eq!(work(&turn.rows[1..2], "b").outcome, None);
        assert_eq!(work(&turn.rows[2..], "a").outcome, None);
    }
}

#[test]
fn a_decision_inside_a_subagent_stays_there_and_a_question_or_secret_shows_none() {
    let record = from_value(json!({
        "turn":1,"message":"Go","acts":[{"act":"a"},{"act":"q"},{"act":"p"}],
        "subagents":[{"subagent":"s","acts":[{"act":"a"}]}],
        "requests":[
            {"request":"1","act":"a","subagent":"s","state":"answered","answer":"no"},
            {"request":"2","act":"q","kind":"question","state":"answered","answer":"once"},
            {"request":"3","act":"p","kind":"request_secret","state":"answered","answer":"provided"}
        ]
    }))
    .unwrap();
    let rows = project::turn("t", &record, None).rows;
    assert!(["a", "q", "p"].iter().all(|id| work(&rows[..3], id).outcome.is_none()));
    assert_eq!(work(&rows[3..], "a").outcome, Some(Outcome::Declined));
}

#[test]
fn a_compaction_keeps_its_place_and_says_how_it_ended() {
    let states = ["in-progress", "completed", "failed", "cancelled", "a-later-word"];
    let compactions: Vec<_> = states
        .iter()
        .enumerate()
        .map(|(n, state)| json!({"compaction":state,"state":state,"at":2,"order":n + 2,"started":5,"ended":9}))
        .collect();
    let record = from_value(json!({
        "turn":1,"message":"Go","answer":"Done","compactions":compactions,
        "acts":[{"act":"before","at":2,"order":1},{"act":"after","at":2,"order":9}]
    }))
    .unwrap();
    let rows = project::turn("t", &record, None).rows;
    assert!(matches!(&rows[0], wire::Row::Work { work, .. } if work.id == "before"));
    assert!(matches!(&rows[6], wire::Row::Work { work, .. } if work.id == "after"));
    let expected = [
        State::Running,
        State::Done,
        State::Failed,
        State::Stopped,
        State::Interrupted,
    ];
    for ((row, id), state) in rows[1..6].iter().zip(states).zip(expected) {
        assert_eq!(
            *row,
            wire::Row::Compaction {
                at: 2,
                id: id.into(),
                state,
                started: Some(5),
                ended: Some(9)
            }
        );
    }
}

#[test]
fn a_thread_shows_its_harness_as_long_as_the_instance_is_on() {
    let summary =
        from_value(json!({"thread":"t","instance":"h","harness_name":"Example","state":"failed","finished":true}))
            .unwrap();
    let on: local::RemoteStatus = from_value(json!({"roots":[],"shares":[],"prompts":{},"harnesses":[
        {"id":"other","name":"Other","kind":"opencode","accent":"#000000"},
        {"id":"h","name":"Example","kind":"codex","accent":"#123456"}
    ]}))
    .unwrap();
    let details = thread(&summary, &on, None);
    assert_eq!(details.last_turn, Some(State::Failed));
    assert_eq!(details.harness.as_deref(), Some("Example"));
    assert_eq!(
        details.mark,
        Some(wire::HarnessMark {
            kind: "codex".into(),
            accent: "#123456".into()
        })
    );
    assert!(details.finished && details.switches.is_none());
    let off = thread(&summary, &local::RemoteStatus::default(), None);
    assert_eq!(off.mark, None);
    assert_eq!(off.harness, details.harness);
    let new = from_value(json!({"thread":"t"})).unwrap();
    assert_eq!(thread(&new, &on, None).last_turn, None);
}

#[test]
fn a_move_is_offered_with_a_retry_exactly_where_lever_takes_one() {
    let parent = |access: &str, independent: bool| json!({"parent":{"access":access,"independent":independent,"thread":"p","turn":1,"group":"g","task":"k"}});
    let side = |independent: bool| json!({"side":{"thread":"p","turn":1,"independent":independent,"context":"native"}});
    let delegate = json!({"access":"files-only","instance":"h","model":"m","effort":"high"});
    for (thread, delegate, moves) in [
        (json!({}), Value::Null, true),
        (json!({}), delegate, false),
        (parent("parent", false), Value::Null, false),
        (parent("parent", true), Value::Null, true),
        (parent("files-only", true), Value::Null, false),
        (side(false), Value::Null, false),
        (side(true), Value::Null, true),
    ] {
        let mut summary = json!({"thread":"t"});
        summary
            .as_object_mut()
            .unwrap()
            .extend(thread.as_object().unwrap().clone());
        let summary: local::ThreadSummary = from_value(summary).unwrap();
        assert_eq!(summary.parent.is_some() || summary.side.is_some(), thread != json!({}));
        let record = from_value(
            json!({"turn":1,"message":"Go","state":"interrupted","delegate":delegate,
            "retry":{"ask":"“Tests” ran.","leaves_out_shares":true}}),
        )
        .unwrap();
        assert_eq!(
            turn(&record, Some(&summary)).retry,
            Some(wire::Retry {
                warning: Some("“Tests” ran.".into()),
                leaves_out: Some("Retry leaves out what you shared with this message.".into()),
                choose_model: moves
            }),
            "{thread} {delegate}"
        );
    }
}

const PRIVATE: &str = "/private/place";

fn word(words: &'static [&'static str]) -> impl Strategy<Value = &'static str> {
    prop::sample::select(words)
}

proptest! {
    #[test]
    fn a_failure_names_no_path_answer_or_unlisted_cause(
        cause in word(&["unreachable", "not-signed-in", "usage-limit", "rate-limited", "model-unavailable",
            "harness-missing", "harness-stopped", PRIVATE]),
        state in word(&["working", "done", "failed", "stopped", "interrupted", PRIVATE]),
        asked in word(&["waiting", "answered", "withdrawn", PRIVATE]),
        offers in any::<bool>(),
        resets in proptest::option::of(any::<i64>()),
    ) {
        let record = from_value(json!({
            "turn":1,"message":"Go","state":state,"error":PRIVATE,
            "failure":{"cause":cause,"harness":"Example","instance":PRIVATE,"offers_sign_in":offers,"resets_at":resets},
            "acts":[{"act":"a"}],
            "requests":[{"request":"r","act":"a","title":PRIVATE,"detail":PRIVATE,"path":PRIVATE,"state":asked,"answer":PRIVATE}],
            "compactions":[{"compaction":"c","state":asked}]
        })).unwrap();
        let turn = project::turn("t", &record, None);
        let shown = serde_json::to_string(&(&turn.details, &turn.rows)).unwrap();
        prop_assert!(!shown.contains(PRIVATE), "{}", shown);
        let failure = turn.details.unwrap().failure.unwrap();
        prop_assert_eq!(failure.cause == Cause::Other, cause == PRIVATE);
        prop_assert_eq!(failure.reason.is_none(), cause == PRIVATE);
        prop_assert_eq!((failure.sign_in, failure.resets_at), (offers, resets));
        if cause != PRIVATE {
            prop_assert_eq!(serde_json::to_value(failure.cause).unwrap(), cause.replace('-', "_"));
        }
    }

    #[test]
    fn a_suggestion_is_a_short_line_or_nothing(text in "\\PC{0,20}|[ -~]{230,250}|[a\\n\\t ]{0,5}") {
        let fits = text.chars().count() <= 240 && !text.chars().any(char::is_control) && !text.trim().is_empty();
        prop_assert_eq!(suggestion(7, &text), fits.then_some(wire::Suggestion { turn: TurnId(7), text }));
    }
}
