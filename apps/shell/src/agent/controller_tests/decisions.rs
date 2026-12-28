// SPDX-License-Identifier: MIT

use super::{recovery::parent, requests::no_navigation, *};
use crate::agent::{controller::ReadingPlace, wire::parse_agent_event};
use crowbar_protocol::lever::{DecisionLink, DecisionTarget, StartNeed};
use serde_json::{Value, json};

fn held() -> DecisionLink {
    DecisionLink {
        thread: "parent".into(),
        turn: 1,
        target: DecisionTarget::Recovery {
            group: "check".into(),
            revision: 4,
        },
    }
}

fn source(link: &DecisionLink, record: Value) -> AgentEvent {
    parse_agent_event(&json!({"reply":"decision-source","link":link,"source":record})).unwrap()
}

fn listing(link: &DecisionLink) -> AgentEvent {
    parse_agent_event(&json!({"event":"threads","threads":[
        {"thread":"t-1","title":"Notes","turns":4},
        {"thread":"parent","state":"done","turns":2,"result_on_hold":true,
            "decisions":[{"link":link,"origin":"delegate","reason":"interrupted","project":"book",
                "project_name":"Book","goal":{"thread":"top","goal":"goal-one","revision":2,"text":"Check the index"}}]}
    ]}))
    .unwrap()
}

fn waiting() -> AgentController {
    let mut ctrl = controller_with_two_threads();
    ctrl.handle_intent(AgentIntent::DraftChanged("Keep this note".into()));
    ctrl.handle_event(AgentEvent::Activity {
        working: vec![],
        waiting: vec![],
    });
    no_navigation(&ctrl.handle_event(listing(&held())));
    assert_eq!(ctrl.state().mark(), Mark::Waiting);
    assert!(!ctrl.state().mark_shows_stop());
    ctrl
}

#[test]
fn a_held_decision_follows_its_group_even_before_the_loaded_turns_and_returns_to_the_reader() {
    for earlier in [false, true] {
        let mut ctrl = waiting();
        let place = ReadingPlace {
            message: None,
            turn: 4,
            offset: -128,
            distance: 3,
            height: 50,
            at_bottom: false,
            composer: false,
        };
        ctrl.handle_intent(AgentIntent::RememberPlace {
            thread: "t-1".into(),
            place,
        });
        let link = held();
        let opening = act(&mut ctrl, ThreadAction::OpenDecision(link.clone()));
        no_navigation(&opening);
        assert!(opening.contains(&AgentEffect::SendLeverCommand(AgentCommand::OpenDecision(link.clone()))));
        let mut record = parent();
        if earlier {
            record["earlier_tasks"] = record["turns"][0]["tasks"].take();
            record["turns"] = json!([{"turn":2,"message":"Keep going","state":"done"}]);
            record["more"] = json!(true);
        }
        let opened = ctrl.handle_event(source(&link, record));
        assert!(opened.contains(&AgentEffect::Focus(FocusTarget::TaskDecision)));
        assert!(!has_command(&opened, |cmd| matches!(
            cmd,
            AgentCommand::RecoverTasks(_) | AgentCommand::Answer { .. }
        )));
        let shown = ctrl.render_snapshot();
        assert_eq!(shown.decision.unwrap().link, link);
        assert_eq!(shown.place.unwrap().turn, if earlier { 2 } else { 1 });
        let ended = parse_agent_event(&json!({"event":"thread-changes","removed":[],
            "threads":[{"thread":"parent","state":"done","turns":2}]}))
        .unwrap();
        ctrl.handle_event(ended);
        assert!(ctrl.render_snapshot().decision.is_none());
        assert_ne!(ctrl.state().mark(), Mark::Waiting);
        let back = act(&mut ctrl, ThreadAction::BackFromVisit);
        assert!(back.contains(&AgentEffect::Focus(FocusTarget::Surface)));
        assert_eq!(ctrl.current_draft(), "Keep this note");
        assert_eq!(ctrl.render_snapshot().place, Some(place));
        assert_eq!(ctrl.state().thread(), Some("t-1"));
    }
}

#[test]
fn no_part_of_a_stale_recovery_visit_can_replace_or_submit_the_current_draft() {
    let link = held();
    for wrong in [
        "owner",
        "turn",
        "revision",
        "kind",
        "group",
        "stopped",
        "withdrawn",
        "dismiss",
        "typing",
        "absent",
    ] {
        let mut ctrl = waiting();
        let mut record = parent();
        let opening = act(&mut ctrl, ThreadAction::OpenDecision(link.clone()));
        no_navigation(&opening);
        assert!(ctrl.opening_request());
        match wrong {
            "owner" => record["thread"] = json!("other"),
            "turn" => record["turns"][0]["tasks"][1]["turn"] = json!(2),
            "revision" => record["turns"][0]["tasks"][1]["recovery"]["revision"] = json!(5),
            "kind" => {
                for task in record["turns"][0]["tasks"].as_array_mut().unwrap() {
                    task["state"] = json!("done");
                    task["recovery"]["state"] = json!("held");
                }
            }
            "group" => {
                for task in record["turns"][0]["tasks"].as_array_mut().unwrap() {
                    task["group"] = json!("elsewhere");
                }
            }
            "stopped" => record["turns"][0]["tasks"][2]["group_stopped"] = json!(true),
            "withdrawn" => {
                ctrl.handle_event(requests::threads(&[]));
                assert!(act(&mut ctrl, ThreadAction::OpenDecision(link.clone())).is_empty());
            }
            "dismiss" => {
                ctrl.handle_intent(AgentIntent::Dismiss);
            }
            "typing" => {
                ctrl.handle_intent(AgentIntent::DraftChanged("Keep typing".into()));
            }
            "absent" => record = Value::Null,
            _ => unreachable!(),
        }
        no_navigation(&ctrl.handle_event(source(&link, record)));
        assert_eq!(ctrl.state().thread(), Some("t-1"), "{wrong}");
        assert!(!ctrl.render_snapshot().back_from_visit, "{wrong}");
        assert_eq!(
            ctrl.current_draft(),
            if wrong == "typing" {
                "Keep typing"
            } else {
                "Keep this note"
            }
        );
    }
}

#[test]
fn changing_one_groups_revision_cancels_the_pending_visit_and_refreshes_the_mark() {
    let mut ctrl = waiting();
    let before = ctrl.mark_revision();
    let link = held();
    act(&mut ctrl, ThreadAction::OpenDecision(link.clone()));
    let mut fresh = held();
    fresh.target = DecisionTarget::Recovery {
        group: "check".into(),
        revision: 5,
    };
    no_navigation(&ctrl.handle_event(listing(&fresh)));
    assert!(!ctrl.opening_request());
    assert_ne!(ctrl.mark_revision(), before);
    no_navigation(&ctrl.handle_event(source(&link, parent())));
    assert!(act(&mut ctrl, ThreadAction::OpenDecision(link)).is_empty());
    assert_eq!(ctrl.state().thread(), Some("t-1"));
    assert_eq!(ctrl.current_draft(), "Keep this note");
}

#[test]
fn a_new_connection_needs_a_live_listing_before_it_can_offer_a_held_decision_again() {
    let mut ctrl = waiting();
    let link = held();
    act(&mut ctrl, ThreadAction::OpenDecision(link.clone()));
    ctrl.handle_event(AgentEvent::Disconnected);
    ctrl.handle_event(AgentEvent::Connected {
        status: status(true, true),
        resumed: None,
        preserved_thread: Some("t-1".into()),
        resume_error: None,
    });
    assert_ne!(ctrl.state().mark(), Mark::Waiting);
    assert!(!ctrl.opening_request());
    assert!(!ctrl.state().decision_waits(&link));
    no_navigation(&ctrl.handle_event(source(&link, parent())));
    assert_eq!(ctrl.state().thread(), Some("t-1"));
    assert_eq!(ctrl.current_draft(), "Keep this note");
    no_navigation(&ctrl.handle_event(listing(&link)));
    assert_eq!(ctrl.state().mark(), Mark::Waiting);
    assert!(ctrl.state().decision_waits(&link));
}

#[test]
fn a_task_waiting_to_start_needs_the_same_group_task_and_reason_on_arrival() {
    let link = DecisionLink {
        thread: "parent".into(),
        turn: 1,
        target: DecisionTarget::Start {
            group: "check".into(),
            task: "second".into(),
            need: StartNeed::Message,
        },
    };
    for (id, group, need, valid) in [
        ("second", "check", "message", true),
        ("first", "check", "message", false),
        ("second", "more", "message", false),
        ("second", "check", "unlock", false),
    ] {
        let mut ctrl = controller_with_two_threads();
        ctrl.handle_event(
            parse_agent_event(&json!({"event":"threads","threads":[
            {"thread":"t-1","turns":4}, {"thread":"parent","turns":1,"waiting":true,
             "decisions":[{"link":link,"origin":"thread","reason":"task-start"}]}]}))
            .unwrap(),
        );
        ctrl.handle_event(AgentEvent::Activity {
            working: vec![],
            waiting: vec!["parent".into()],
        });
        act(&mut ctrl, ThreadAction::OpenDecision(link.clone()));
        assert!(ctrl.opening_request());
        let mut record = parent();
        let mut task = record["turns"][0]["tasks"][0].take();
        task["id"] = json!(id);
        task["group"] = json!(group);
        task["state"] = json!("starting");
        task["needs"] = json!(need);
        record["turns"][0]["tasks"] = json!([task]);
        let effects = ctrl.handle_event(source(&link, record));
        assert_eq!(effects.contains(&AgentEffect::Focus(FocusTarget::TaskDecision)), valid);
        assert_eq!(ctrl.state().thread(), Some(if valid { "parent" } else { "t-1" }));
    }
}

#[test]
fn decision_holds_leave_active_window_use_and_capture_visible() {
    use crate::compositor::{ActiveCaptureStream, ActiveWindowUse};
    let mut ctrl = waiting();
    let show = |ctrl: &mut AgentController, using: bool, looking: bool| {
        ctrl.handle_intent(AgentIntent::SharesState {
            allowances: vec![],
            active_uses: if using {
                vec![ActiveWindowUse {
                    thread: "t-1".into(),
                    window: "0x4".into(),
                }]
            } else {
                vec![]
            },
            active_streams: if looking {
                vec![ActiveCaptureStream {
                    thread: "t-1".into(),
                    kind: "display".into(),
                    target: "DP-1".into(),
                }]
            } else {
                vec![]
            },
            stopped: false,
        });
    };
    show(&mut ctrl, true, true);
    assert_eq!(ctrl.state().mark(), Mark::Using);
    assert!(ctrl.state().mark_shows_stop());
    show(&mut ctrl, false, true);
    assert_eq!(ctrl.state().mark(), Mark::Looking);
    show(&mut ctrl, false, false);
    assert_eq!(ctrl.state().mark(), Mark::Waiting);
    assert!(!ctrl.state().mark_shows_stop());
}

#[test]
fn a_decision_cannot_reopen_a_new_composer_in_a_project_that_left_the_list() {
    for hidden in [
        json!([]),
        json!([{"id":"one","name":"Work","primary":"/work"}]),
        json!([{"id":"one","name":"Work","primary":"/work","archive":"archive-one"}]),
    ] {
        for text in ["", "/review Check my notes"] {
            let mut ctrl = waiting();
            ctrl.handle_event(
                parse_agent_event(&json!({"event":"projects","projects":[
                    {"id":"one","name":"Work","primary":"/work"}
                ]}))
                .unwrap(),
            );
            act(&mut ctrl, ThreadAction::NewInProject("one".into()));
            ctrl.handle_intent(AgentIntent::DraftChanged(text.into()));
            assert_eq!(ctrl.selected_project(), Some("one"));
            act(&mut ctrl, ThreadAction::OpenDecision(held()));
            ctrl.handle_event(source(&held(), parent()));
            assert_eq!(ctrl.state().thread(), Some("parent"));
            ctrl.handle_event(parse_agent_event(&json!({"event":"projects","projects":[],"hidden":hidden})).unwrap());
            let effects = act(&mut ctrl, ThreadAction::BackFromVisit);
            assert!(ctrl.state().list_view(), "{hidden}, {text}");
            assert!(ctrl.state().draft_project().is_none());
            assert!(!ctrl.render_snapshot().back_from_list);
            assert!(!has_command(&effects, |cmd| matches!(
                cmd,
                AgentCommand::Send { .. } | AgentCommand::Select { .. }
            )));
        }
    }
}
