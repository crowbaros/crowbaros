// SPDX-License-Identifier: MIT
use super::*;
use crate::agent::wire::parse_agent_event;
use crowbar_protocol::lever::{MAX_SECRET_FIELD_BYTES, SecretValue};
use serde_json::json;
use std::collections::BTreeMap;

fn waiting() -> AgentController {
    let mut ctrl = controller_with_two_threads();
    ctrl.handle_event(
        parse_agent_event(&json!({
            "reply":"resumed","thread":"t-1","working":true,"turns":[{
                "turn":1,"state":"working","message":"Sign in","requests":[{
                    "request":"first","kind":"request_secret","title":"Example sign-in","state":"waiting",
                    "secret":{
                        "reason":"Connect", "url":"https://example.org/sign-in", "ttl_seconds":86400,
                        "expires_at":4102444800_i64,
                        "fields":[{"name":"login","label":"Login","secret":false},
                            {"name":"password","label":"Password"},{"name":"code","label":"Code","optional":true}]
                    }
                }]
            }]
        }))
        .unwrap(),
    );
    ctrl.handle_event(
        parse_agent_event(&json!({"event":"threads","threads":[
            {"thread":"t-1","working":true,"waiting":true,"pending":[
                {"link":{"thread":"t-1","turn":1,"request":"first","share":false},"title":"Example sign-in"}
            ]}
        ]}))
        .unwrap(),
    );
    ctrl.handle_event(AgentEvent::Activity {
        working: vec!["t-1".into()],
        waiting: vec!["t-1".into()],
    });
    ctrl
}

fn submit(password: &str) -> AgentIntent {
    AgentIntent::AnswerSecret {
        request: "first".into(),
        values: Some(BTreeMap::from([
            ("login".into(), SecretValue::new("visible-fixture")),
            ("password".into(), SecretValue::new(password)),
        ])),
    }
}

fn private_commands(effects: &[AgentEffect]) -> Vec<&AgentCommand> {
    effects
        .iter()
        .filter_map(|effect| match effect {
            AgentEffect::SendLeverCommand(command @ AgentCommand::AnswerSecret { .. }) => Some(command),
            _ => None,
        })
        .collect()
}

#[test]
fn private_fields_only_leave_the_controller_in_a_single_private_command() {
    let mut ctrl = waiting();
    assert_eq!(ctrl.state().mark(), Mark::Waiting);
    let ask = ctrl.pending_ask().unwrap();
    assert_eq!(ask.link.request, "first");
    assert!(ctrl.state().request_waits(&ask.link));
    ctrl.handle_intent(AgentIntent::DraftChanged("Keep this draft".into()));
    for invalid in ["", "two\nlines", "two\rlines", &"x".repeat(MAX_SECRET_FIELD_BYTES + 1)] {
        assert!(private_commands(&ctrl.handle_intent(submit(invalid))).is_empty());
    }
    let answer = "private-fixture";
    let intent = submit(answer);
    assert!(!format!("{intent:?}").contains(answer));
    let effects = ctrl.handle_intent(intent);
    assert!(!format!("{effects:?}").contains(answer));
    assert!(!effects.iter().any(|e| matches!(e, AgentEffect::LogRequestAnswer(_))));
    assert!(matches!(private_commands(&effects).as_slice(),
        [AgentCommand::AnswerSecret {thread, request, values:Some(values)}]
        if thread=="t-1" && request=="first" && values.len()==2 && values["password"].as_str()==answer));
    assert!(private_commands(&ctrl.handle_intent(submit(answer))).is_empty());
    assert_eq!(ctrl.current_draft(), "Keep this draft");
    let request = &ctrl.state().turns()[0].requests[0];
    let rendered = serde_json::to_string(request).unwrap();
    assert!(!rendered.contains(answer) && !rendered.contains("visible-fixture"));
    ctrl.handle_event(AgentEvent::Error {
        code: "invalid-answer".into(),
        message: "Enter the required fields.".into(),
        request: Some("first".into()),
    });
    assert!(ctrl.pending_ask().unwrap().private_request().is_some());
    let effects = ctrl.handle_intent(AgentIntent::AnswerSecret {
        request: "first".into(),
        values: None,
    });
    assert!(matches!(
        private_commands(&effects).as_slice(),
        [AgentCommand::AnswerSecret { values: None, .. }]
    ));
}

#[test]
fn only_the_active_expanded_private_request_can_open_its_url_or_submit() {
    let mut ctrl = waiting();
    let opens = |ctrl: &mut AgentController, request: &str| {
        ctrl.handle_intent(AgentIntent::OpenSecretUrl(request.into()))
            .contains(&AgentEffect::OpenUrl("https://example.org/sign-in".into()))
    };
    assert!(!opens(&mut ctrl, "stale"));
    let mut ordinary = waiting();
    let mut command = ordinary.state().turns()[0].requests[0].clone();
    command.kind = "command".into();
    ordinary.handle_event(AgentEvent::Request {
        thread: "t-1".into(),
        turn: 1,
        request: command,
    });
    assert!(ordinary.pending_ask().is_some());
    assert!(!opens(&mut ordinary, "first"));
    assert!(opens(&mut ctrl, "first"));
    ctrl.handle_intent(AgentIntent::AskToggleCollapsed);
    assert!(!opens(&mut ctrl, "first"));
    assert!(private_commands(&ctrl.handle_intent(submit("private-fixture"))).is_empty());
    ctrl.handle_intent(AgentIntent::AskToggleCollapsed);
    assert!(opens(&mut ctrl, "first"));
    let effects = ctrl.handle_intent(submit(&"x".repeat(MAX_SECRET_FIELD_BYTES)));
    assert_eq!(private_commands(&effects).len(), 1);
    assert!(!opens(&mut ctrl, "first"));
    ctrl.handle_event(
        parse_agent_event(&json!({
            "event":"request","thread":"t-1","turn":1,"request":"first","kind":"request_secret",
            "title":"Example sign-in","state":"answered","answer":"provided"
        }))
        .unwrap(),
    );
    ctrl.handle_event(AgentEvent::Activity {
        working: vec!["t-1".into()],
        waiting: Vec::new(),
    });
    assert_ne!(ctrl.state().mark(), Mark::Waiting);
    assert!(ctrl.pending_ask().is_none());
    assert!(!opens(&mut ctrl, "first"));
    assert!(private_commands(&ctrl.handle_intent(submit("private-fixture"))).is_empty());
}

#[test]
fn a_losing_private_answer_never_replaces_the_winning_receipt_or_leaves_an_error() {
    for (state, answer, outcome) in [
        ("answered", "provided", RequestState::Answered),
        ("answered", "declined", RequestState::Answered),
        ("withdrawn", "timed_out", RequestState::Withdrawn),
    ] {
        for error_first in [false, true] {
            let mut ctrl = waiting();
            assert_eq!(
                private_commands(&ctrl.handle_intent(submit("private-fixture"))).len(),
                1
            );
            let settled = parse_agent_event(&json!({
                "event":"request","thread":"t-1","turn":1,"request":"first","kind":"request_secret",
                "title":"Example sign-in","state":state,"answer":answer
            }))
            .unwrap();
            let lost = AgentEvent::Error {
                code: "no-request".into(),
                message: "That request no longer waits.".into(),
                request: Some("first".into()),
            };
            let events = if error_first { [lost, settled] } else { [settled, lost] };
            for event in events {
                ctrl.handle_event(event);
                assert!(ctrl.pending_ask().is_none());
            }
            let request = &ctrl.state().turns()[0].requests[0];
            assert_eq!(request.state, outcome);
            assert_eq!(request.answer.as_deref(), Some(answer));
            assert!(request.sending.is_none() && request.secret.is_none());
            assert_eq!(ctrl.state().error(), None);
        }
    }
}
