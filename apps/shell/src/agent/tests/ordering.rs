use super::*;
use serde_json::{Value, json};

fn overlap() -> AgentState {
    let mut state = connected_state(true);
    for frame in [
        json!({"reply":"resumed","thread":"t-1","turns":[]}),
        json!({"event":"message","thread":"t-1","turn":3,"text":"Compare endings"}),
        json!({"event":"message","thread":"t-1","turn":4,"origin":"harness","text":""}),
        json!({"event":"text","thread":"t-1","turn":4,"text":"Draft reviewed."}),
    ] {
        state.apply(lever_event(frame), true);
    }
    assert_eq!(state.current_turn(), Some(4));
    state
}

fn continue_prompt(state: &mut AgentState) {
    assert!(state.can_stop());
    assert!(state.mode_locked());
    assert_eq!(state.current_turn(), Some(3));
    assert_eq!(state.mark(), Mark::Working);
    for event in [
        json!({"event":"act","thread":"t-1","turn":3,"act":"act-compare","kind":"read","title":"Compare chapters","state":"done"}),
        json!({"event":"text","thread":"t-1","turn":3,"text":"Both endings."}),
    ] {
        state.apply(lever_event(event), true);
    }
    assert_eq!(state.turns()[0].answer, "Both endings.");
    assert_eq!(state.turns()[0].acts[0].title, "Compare chapters");
    assert_eq!(state.turns()[1].answer, "Draft reviewed.");
    assert!(state.turns()[1].acts.is_empty());
    assert!(state.can_stop());
    state.apply(lever_event(json!({"event":"done","thread":"t-1","turn":3})), true);
    assert_eq!(state.current_turn(), None);
    assert!(!state.can_stop());
}

#[test]
fn goal_ordering_drawer_live_stop_and_steps_return_to_the_message_after_a_report() {
    for ending in ["done", "stopped", "interrupted", "failed"] {
        let mut state = overlap();
        state.apply(
            lever_event(json!({"event":ending,"thread":"t-1","turn":4,"message":"Report ended."})),
            true,
        );
        continue_prompt(&mut state);
    }
}

#[test]
fn goal_ordering_drawer_resume_keeps_the_lower_working_turn_and_its_mode_lock() {
    let mut state = connected_state(true);
    state.apply(
        lever_event(json!({"reply":"resumed","thread":"t-1","working":true,"turns":[
            {"turn":3,"message":"Compare endings","state":"working"},
            {"turn":4,"origin":"harness","state":"done","message":"","answer":"Draft reviewed."}
        ]})),
        true,
    );
    continue_prompt(&mut state);
}

#[test]
fn goal_ordering_drawer_keeps_an_interrupted_reports_queue_hold_after_its_prompt_stops() {
    let mut state = overlap();
    state.apply(
        lever_event(json!({"event":"interrupted","thread":"t-1","turn":4})),
        true,
    );
    assert_eq!(state.current_turn(), Some(3));
    state.apply(lever_event(json!({"event":"stopped","thread":"t-1","turn":3})), true);
    assert!(state.queue_waits_for_person());
    state.apply(
        lever_event(json!({"event":"message","thread":"t-1","turn":5,"text":"Continue."})),
        true,
    );
    assert!(!state.queue_waits_for_person());
}

#[test]
fn goal_ordering_drawer_canceling_the_message_first_leaves_the_report_working() {
    let mut state = overlap();
    state.apply(lever_event(json!({"event":"stopped","thread":"t-1","turn":3})), true);
    assert_eq!(state.current_turn(), Some(4));
    assert_eq!(state.mark(), Mark::Working);
    assert!(state.can_stop());
    state.apply(lever_event(json!({"event":"done","thread":"t-1","turn":4})), true);
    assert!(!state.can_stop());
}

fn failed() -> Value {
    json!({"turn":3,"message":"Compare endings","state":"failed","error":"Try later.",
         "failure":{"cause":"usage-limit","harness":"Claude Code"},"retry":{}})
}

#[test]
fn goal_ordering_idle_drawer_keeps_the_continuing_messages_suggestion_until_another_turn() {
    for live in [true, false] {
        let mut state = overlap();
        let hint = json!({"event":"prompt-suggestion","thread":"t-1","turn":3,"text":"Check the ending"});
        if live {
            state.apply(
                lever_event(json!({"event":"failed","thread":"t-1","turn":4,"message":"Report failed."})),
                true,
            );
            state.apply(lever_event(json!({"event":"done","thread":"t-1","turn":3})), true);
            state.apply(lever_event(hint.clone()), true);
        } else {
            state.apply(
                lever_event(
                    json!({"reply":"resumed","thread":"t-1","working":false,"current_turn":3,
                        "suggestion":{"turn":3,"text":"Check the ending"},"turns":[
                        {"turn":3,"state":"done","message":"Compare endings","answer":"Both endings."},
                        {"turn":4,"state":"failed","origin":"harness","message":"","error":"Report failed."}
                    ]}),
                ),
                true,
            );
        }
        assert!(state.can_send());
        assert_eq!(state.suggestion().map(|suggestion| suggestion.turn), Some(3));
        state.apply(
            lever_event(json!({"event":"message","thread":"t-1","turn":5,"text":"","origin":"harness"})),
            true,
        );
        state.apply(lever_event(json!({"event":"done","thread":"t-1","turn":5})), true);
        state.apply(lever_event(hint), true);
        assert!(state.suggestion().is_none());
    }
}

#[test]
fn goal_ordering_drawer_retry_and_queue_hold_follow_the_offered_turn_and_expire_together() {
    for live in [false, true] {
        let mut state = overlap();
        if live {
            state.apply(lever_event(json!({"event":"done","thread":"t-1","turn":4})), true);
            let mut event = failed();
            event["event"] = json!("failed");
            event["thread"] = json!("t-1");
            event["message"] = json!("Try later.");
            state.apply(lever_event(event), true);
        } else {
            state.apply(
                lever_event(json!({"reply":"resumed","thread":"t-1","turns":[failed(),
                    {"turn":4,"origin":"harness","state":"done","message":"","answer":"Draft reviewed."}
                ]})),
                true,
            );
        }
        assert!(state.retry_offer(3).is_some());
        assert!(state.retry_offer(4).is_none());
        assert!(state.queue_waits_for_person());
        state.apply(
            lever_event(json!({"reply":"error","code":"may-repeat","message":"The check may repeat."})),
            true,
        );
        assert_eq!(
            state.retry_offer(3).unwrap().ask.as_deref(),
            Some("The check may repeat.")
        );
        state.apply(
            lever_event(json!({"event":"message","thread":"t-1","turn":5,"text":"Read more"})),
            true,
        );
        assert!(state.retry_offer(3).is_none());
        assert!(!state.queue_waits_for_person());
    }
}
