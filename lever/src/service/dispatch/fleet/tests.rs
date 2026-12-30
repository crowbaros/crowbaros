pub(super) mod projects;

use super::*;
use crate::store::RequestRecord;
use crowbar_protocol::lever::{
    FleetMachine, FleetPair, MachineId, RequestQuestion, RequestQuestionOption, SecretRequest,
};

fn fixture() -> (Route, Waiting) {
    let machine = |name: &str| FleetMachine {
        id: MachineId(name.into()),
        name: name.into(),
    };
    let route = Route {
        pair: FleetPair {
            local: machine("Here"),
            peer: machine("There"),
            pairing: "one".into(),
        },
        thread: "t-owner".into(),
        id: "this-route".into(),
    };
    let waiting = Waiting {
        target: RequestTarget::Harness(1),
        thread_id: route.thread.clone(),
        turn: 1,
        record: RequestRecord {
            id: "r-live".into(),
            act: None,
            subagent: Some("s-helper".into()),
            kind: "question".into(),
            title: "Draft".into(),
            detail: Some("private detail".into()),
            path: None,
            answers: vec![("no".into(), "Decline".into())],
            questions: vec![RequestQuestion {
                id: "private question handle".into(),
                header: None,
                prompt: "Which draft?".into(),
                multi_select: false,
                options: vec![RequestQuestionOption {
                    id: "private choice handle".into(),
                    label: "Second".into(),
                    description: None,
                    preview: None,
                }],
                answer: None,
            }],
            secret: None,
            choice: None,
            note: None,
            state: RequestState::Waiting,
            answer: None,
        },
    };
    (route, waiting)
}

#[test]
fn repeated_prompts_with_distinct_headers_and_ids_stay_on_the_owner() {
    let (route, mut waiting) = fixture();
    let first = &mut waiting.record.questions[0];
    first.id = "q-1".into();
    first.header = Some("Introduction".into());
    let mut second = first.clone();
    second.id = "q-2".into();
    second.header = Some("Conclusion".into());
    waiting.record.questions.push(second);
    assert!(decision(&route, &waiting).is_none());
    waiting.record.questions[1].prompt = "Which ending?".into();
    assert!(decision(&route, &waiting).is_some());
}

#[test]
fn only_a_complete_live_harness_question_has_a_public_view() {
    let (route, waiting) = fixture();
    let visible = decision(&route, &waiting).unwrap();
    assert!(visible.is_for(&route.pair.reversed()));
    assert!(!visible.is_for(&route.pair));
    assert_eq!(visible.ticket.subagent.as_deref(), Some("s-helper"));
    assert!(visible.can_decline);
    assert!(!serde_json::to_string(&visible).unwrap().contains("private"));
    let exclusions: &[fn(&mut Waiting)] = &[
        |w| w.thread_id = "other".into(),
        |w| w.turn = 0,
        |w| w.target = RequestTarget::Bridge(8),
        |w| w.record.kind = "execute".into(),
        |w| w.record.state = RequestState::Withdrawn,
        |w| w.record.answer = Some("settled".into()),
        |w| w.record.act = Some("act".into()),
        |w| w.record.path = Some("private path".into()),
        |w| {
            w.record.secret = Some(SecretRequest {
                reason: "private request".into(),
                url: None,
                fields: Vec::new(),
                expires_at: 1,
                ttl_seconds: 1,
            });
        },
        |w| w.record.questions.clear(),
        |w| w.record.questions.push(w.record.questions[0].clone()),
        |w| w.record.questions[0].answer = Some("settled".into()),
        |w| w.record.questions[0].prompt.clear(),
        |w| w.record.questions[0].options[0].label.clear(),
        |w| {
            let choices = &mut w.record.questions[0].options;
            choices[0].id = "choice-1".into();
            choices.push(RequestQuestionOption {
                id: "choice-2".into(),
                label: "choice-1".into(),
                description: None,
                preview: None,
            });
        },
        |w| w.record.questions[0].options[0].preview = Some("private preview".into()),
    ];
    for exclude in exclusions {
        let (_, mut protected) = fixture();
        exclude(&mut protected);
        assert!(decision(&route, &protected).is_none());
    }
}
