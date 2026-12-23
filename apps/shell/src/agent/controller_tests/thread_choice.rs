// SPDX-License-Identifier: MIT
use super::*;
use crate::agent::wire::parse_agent_event;
use serde_json::{Value, json};

fn with_request(request: &Value) -> AgentController {
    let mut ctrl = controller_with_two_threads();
    ctrl.handle_event(
        parse_agent_event(&json!({"reply":"resumed","thread":"t-1","working":true,"turns":[
            {"turn":1,"state":"working","message":"Compare them","requests":[request]}]}))
        .unwrap(),
    );
    ctrl
}

fn sent(effects: Vec<AgentEffect>) -> Vec<AgentCommand> {
    effects
        .into_iter()
        .filter_map(|effect| match effect {
            AgentEffect::SendLeverCommand(command) => Some(command),
            _ => None,
        })
        .collect()
}

#[test]
fn one_answer_names_the_chosen_thread_and_no_other_control_can_answer() {
    let waiting = json!({"request":"r-1","kind":"request_thread","title":"Compare it","state":"waiting","choice":{}});
    let answer = |chosen: Option<&str>| AgentIntent::AnswerThread {
        request: "r-1".into(),
        chosen: chosen.map(str::to_owned),
    };
    for chosen in [Some("t-2"), None] {
        let mut ctrl = with_request(&waiting);
        for intent in [
            AgentIntent::AnswerWaiting(0),
            AgentIntent::AnswerRequest {
                request: "r-1".into(),
                answer: "once".into(),
            },
            AgentIntent::TakeBackThread("r-1".into()),
            AgentIntent::AnswerThread {
                request: "r-2".into(),
                chosen: Some("t-2".into()),
            },
        ] {
            assert_eq!(sent(ctrl.handle_intent(intent)), []);
        }
        let commands = sent(ctrl.handle_intent(answer(chosen)));
        let expected = match chosen {
            Some(id) => AgentCommand::AnswerQuestion {
                thread: "t-1".into(),
                request: "r-1".into(),
                responses: std::collections::BTreeMap::from([("thread".into(), id.into())]),
            },
            None => AgentCommand::Answer {
                thread: "t-1".into(),
                request: "r-1".into(),
                answer: "no".into(),
            },
        };
        assert_eq!(commands, [expected]);
        assert_eq!(sent(ctrl.handle_intent(answer(chosen))), []);
    }
}

#[test]
fn a_thread_is_taken_back_once_and_only_while_the_agent_can_read_it() {
    let settled = |readable: bool| {
        json!({"request":"r-1","kind":"request_thread","title":"Compare it","state":"answered","answer":"once",
            "choice":{"chosen":{"thread_id":"t-2","title":"Draft"},"readable":readable}})
    };
    let back = || AgentIntent::TakeBackThread("r-1".into());
    assert_eq!(sent(with_request(&settled(false)).handle_intent(back())), []);
    let mut ctrl = with_request(&settled(true));
    let taken = AgentCommand::Answer {
        thread: "t-1".into(),
        request: "r-1".into(),
        answer: "take-back".into(),
    };
    assert_eq!(sent(ctrl.handle_intent(back())), [taken]);
    assert_eq!(sent(ctrl.handle_intent(back())), []);
    ctrl.handle_event(
        parse_agent_event(&json!({"reply":"error","code":"no-request","message":"Gone","request":"r-1"})).unwrap(),
    );
    assert!(ctrl.state().error().is_none());
    assert_eq!(sent(ctrl.handle_intent(back())), []);
}
