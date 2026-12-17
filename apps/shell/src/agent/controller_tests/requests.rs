// SPDX-License-Identifier: MIT

use super::*;
use crate::agent::controller::{PendingAskKind, ReadingPlace};
use crate::agent::wire::parse_agent_event;
use crowbar_protocol::lever::{PendingRequest, ProjectSummary, RequestLink};
use serde_json::json;

pub(super) fn link(thread: &str) -> RequestLink {
    RequestLink {
        thread: thread.into(),
        turn: 1,
        request: "same".into(),
        share: false,
    }
}

pub(super) fn threads(keys: &[RequestLink]) -> AgentEvent {
    let mut rows = vec![listed_thread("t-1", "Reading", "/notes")];
    for id in ["first", "second"] {
        let mut row = listed_thread(id, "Which part?", "/books");
        row.project = Some(format!("project-{id}"));
        row.pending = keys
            .iter()
            .filter(|key| key.thread == id)
            .map(|key| PendingRequest {
                link: key.clone(),
                title: "Which part?".into(),
            })
            .collect();
        row.waiting = !row.pending.is_empty();
        row.working = row.waiting;
        rows.push(row);
    }
    AgentEvent::Threads {
        threads: rows,
        finished: false,
    }
}

pub(super) fn source(key: &RequestLink) -> AgentEvent {
    parse_agent_event(&json!({
        "reply":"request-source","link":key,
        "source":{"thread":key.thread,"title":"Which part?","working":true,
            "parent":{"thread":"parent","turn":1,"group":"check","task":key.thread},
            "turns":[{"turn":1,"state":"working","message":"Check the change",
                "requests":[
                    {"request":"earlier","kind":"command","title":"Check","answers":[{"answer":"once","name":"Allow"}]},
                    {"request":"same","kind":"question","title":"Question","questions":[{"id":"part","prompt":"Which part?"}]}
                ],
                "share_requests":[{"request":"same","kind":"clipboard","state":"waiting"}]
            }]
        }
    })).unwrap()
}

fn no_navigation(effects: &[AgentEffect]) {
    assert!(
        !effects.iter().any(|effect| matches!(
            effect,
            AgentEffect::Focus(_)
                | AgentEffect::AgentKeyboard(true)
                | AgentEffect::ResetScroll
                | AgentEffect::SendLeverCommand(AgentCommand::Select { .. } | AgentCommand::RememberThread(_))
        )),
        "{effects:?}"
    );
}

#[test]
fn an_exact_request_in_a_child_opens_and_returns_to_the_original_project_draft() {
    let mut ctrl = controller_with_two_threads();
    ctrl.handle_event(AgentEvent::Projects(
        vec![ProjectSummary {
            pinned: false,
            icon: Default::default(),
            id: "draft".into(),
            name: "Notes".into(),
            primary: "/notes".into(),
            folders: vec![],
            folder_identities: Default::default(),
            start: Default::default(),
        }],
        None,
    ));
    act(&mut ctrl, ThreadAction::NewInProject("draft".into()));
    ctrl.handle_intent(AgentIntent::DraftChanged("Keep this paragraph".into()));
    let original = ctrl.render_snapshot().active_unsent.unwrap();
    act(&mut ctrl, ThreadAction::List);
    let key = link("second");
    ctrl.handle_event(threads(&[link("first"), key.clone()]));
    let pending = act(&mut ctrl, ThreadAction::OpenRequest(key.clone()));
    assert!(pending.contains(&AgentEffect::SendLeverCommand(AgentCommand::OpenRequest(key.clone()))));
    no_navigation(&pending);
    assert!(ctrl.state().list_view());
    no_navigation(&ctrl.handle_event(source(&link("first"))));
    assert!(ctrl.state().list_view());
    let opened = ctrl.handle_event(source(&key));
    assert!(
        opened.contains(&AgentEffect::SendLeverCommand(AgentCommand::RememberThread(
            "second".into()
        )))
    );
    assert!(ctrl.render_snapshot().back_from_request);
    assert_eq!(ctrl.pending_question().unwrap().thread, "second");
    assert_eq!(ctrl.pending_ask().unwrap().pending_count, 3);
    ctrl.handle_intent(AgentIntent::DraftChanged("Part two".into()));
    ctrl.handle_intent(AgentIntent::DrawerClosed);
    ctrl.handle_intent(AgentIntent::DrawerOpened);
    assert_eq!(ctrl.pending_question().unwrap().custom_answer, "Part two");
    let answer = ctrl.handle_intent(AgentIntent::QuestionAdvance { request: "same".into() });
    let answered: Vec<_> = answer
        .iter()
        .filter_map(|effect| match effect {
            AgentEffect::SendLeverCommand(AgentCommand::AnswerQuestion {
                thread,
                request,
                responses,
            }) => Some((thread.as_str(), request.as_str(), responses["part"].as_str())),
            _ => None,
        })
        .collect();
    assert_eq!(answered, [("second", "same", "Part two")]);
    let back = act(&mut ctrl, ThreadAction::BackFromRequest);
    assert!(back.contains(&AgentEffect::Focus(FocusTarget::Composer)));
    assert_eq!(ctrl.current_draft(), "Keep this paragraph");
    assert_eq!(ctrl.render_snapshot().active_unsent, Some(original));
    assert_eq!(ctrl.state().draft_project().unwrap().id, "draft");
    assert!(!ctrl.render_snapshot().back_from_request);
}

#[test]
fn choosing_a_share_keeps_the_readers_place_and_the_answer_in_its_own_thread() {
    let mut ctrl = controller_with_two_threads();
    ctrl.handle_intent(AgentIntent::DraftChanged("My notes".into()));
    let place = ReadingPlace {
        message: None,
        offset: 56,
        turn: 4,
        distance: 3,
        height: 84,
        at_bottom: false,
        composer: false,
    };
    ctrl.handle_intent(AgentIntent::RememberPlace {
        thread: "t-1".into(),
        place,
    });
    let key = RequestLink {
        share: true,
        ..link("second")
    };
    ctrl.handle_event(threads(&[key.clone(), link("first"), link("second")]));
    act(&mut ctrl, ThreadAction::OpenRequest(key.clone()));
    ctrl.handle_event(source(&key));
    assert!(matches!(ctrl.pending_ask().unwrap().kind, PendingAskKind::Share { .. }));
    let effects = ctrl.handle_intent(AgentIntent::AnswerWaiting(2));
    assert!(effects.iter().any(|effect| matches!(effect,
        AgentEffect::AnswerShareWithGrant { grant: None, thread, request, answer }
            if thread == "second" && request == "same" && answer == "no"
    )));
    assert!(!has_command(&effects, |cmd| matches!(
        cmd,
        AgentCommand::Answer { .. } | AgentCommand::AnswerQuestion { .. }
    )));
    let back = act(&mut ctrl, ThreadAction::BackFromRequest);
    assert!(back.contains(&AgentEffect::Focus(FocusTarget::Surface)));
    assert_eq!(ctrl.state().thread(), Some("t-1"));
    assert_eq!(ctrl.current_draft(), "My notes");
    assert_eq!(ctrl.render_snapshot().place, Some(place));
}

#[test]
fn a_request_in_the_thread_being_read_keeps_a_separate_return_position() {
    let mut ctrl = controller_with_two_threads();
    let key = link("second");
    ctrl.handle_event(threads(std::slice::from_ref(&key)));
    act(&mut ctrl, ThreadAction::Open("second".into()));
    ctrl.handle_event(parse_agent_event(&json!({"reply":"resumed","thread":"second","turns":[]})).unwrap());
    let original = ReadingPlace {
        message: None,
        offset: -310,
        turn: 1,
        distance: -23,
        height: 410,
        at_bottom: false,
        composer: false,
    };
    ctrl.handle_intent(AgentIntent::RememberPlace {
        thread: key.thread.clone(),
        place: original,
    });
    act(&mut ctrl, ThreadAction::OpenRequest(key.clone()));
    ctrl.handle_event(source(&key));
    assert!(ctrl.render_snapshot().back_from_request);
    ctrl.handle_intent(AgentIntent::RememberPlace {
        thread: key.thread.clone(),
        place: ReadingPlace {
            at_bottom: true,
            composer: true,
            ..original
        },
    });
    let back = act(&mut ctrl, ThreadAction::BackFromRequest);
    assert_eq!(ctrl.render_snapshot().place, Some(original));
    assert!(back.contains(&AgentEffect::Focus(FocusTarget::Surface)));
}

#[test]
fn stale_requests_never_replace_the_work_in_front_or_raise_the_drawer() {
    let key = link("second");
    for event in [
        "withdrawn",
        "closed",
        "typing",
        "answered",
        "wrong turn",
        "missing",
        "disconnect",
        "dismiss",
    ] {
        let mut ctrl = controller_with_two_threads();
        ctrl.handle_intent(AgentIntent::DraftChanged("Keep".into()));
        ctrl.handle_event(threads(&[link("first"), key.clone()]));
        no_navigation(&act(&mut ctrl, ThreadAction::OpenRequest(key.clone())));
        let mut result = source(&key);
        match event {
            "withdrawn" => {
                no_navigation(&ctrl.handle_event(threads(&[link("first")])));
                assert!(act(&mut ctrl, ThreadAction::OpenRequest(key.clone())).is_empty());
            }
            "closed" => {
                ctrl.handle_intent(AgentIntent::DrawerClosed);
                no_navigation(&ctrl.handle_event(threads(std::slice::from_ref(&key))));
            }
            "typing" => {
                ctrl.handle_intent(AgentIntent::DraftChanged("Keep writing".into()));
            }
            "disconnect" => {
                ctrl.handle_event(AgentEvent::Disconnected);
            }
            "dismiss" => {
                ctrl.handle_intent(AgentIntent::Dismiss);
            }
            "missing" => {
                result = AgentEvent::RequestSource {
                    link: key.clone(),
                    source: None,
                }
            }
            _ => {
                let AgentEvent::RequestSource {
                    source: Some(source), ..
                } = &mut result
                else {
                    unreachable!()
                };
                if event == "wrong turn" {
                    source.turns[0].turn += 1;
                } else {
                    source.turns[0].requests[1].state = RequestState::Answered;
                }
            }
        }
        no_navigation(&ctrl.handle_event(result));
        assert_eq!(ctrl.state().thread(), Some("t-1"), "{event}");
        assert!(!ctrl.render_snapshot().back_from_request);
        if event == "closed" {
            ctrl.handle_intent(AgentIntent::DrawerOpened);
        }
        assert_eq!(
            ctrl.current_draft(),
            if event == "typing" { "Keep writing" } else { "Keep" },
            "{event}"
        );
    }
}

#[test]
fn stopping_a_listed_thread_checks_its_current_activity_and_keeps_the_work_in_front() {
    let mut ctrl = controller_with_two_threads();
    ctrl.handle_intent(AgentIntent::DraftChanged("My notes".into()));
    ctrl.handle_event(threads(&[link("first"), link("second")]));
    let stop = AgentIntent::StopListed("second".into());
    let effects = ctrl.handle_intent(stop.clone());
    no_navigation(&effects);
    assert!(has_command(
        &effects,
        |cmd| matches!(cmd, AgentCommand::Stop { thread, turn: None } if thread == "second")
    ));
    assert_eq!(ctrl.state().thread(), Some("t-1"));
    assert_eq!(ctrl.current_draft(), "My notes");
    ctrl.handle_event(threads(&[link("first")]));
    assert!(ctrl.handle_intent(stop.clone()).is_empty());
    ctrl.handle_event(threads(&[link("second")]));
    ctrl.handle_intent(AgentIntent::DrawerClosed);
    assert!(ctrl.handle_intent(stop).is_empty());
}

#[test]
fn back_returns_to_the_list_when_the_previous_work_was_put_away() {
    for discard in [false, true] {
        let mut ctrl = controller_with_two_threads();
        let key = link("second");
        ctrl.handle_event(threads(std::slice::from_ref(&key)));
        let draft = if discard {
            act(&mut ctrl, ThreadAction::New);
            ctrl.handle_intent(AgentIntent::DraftChanged("Unsaved".into()));
            ctrl.render_snapshot().active_unsent
        } else {
            None
        };
        act(&mut ctrl, ThreadAction::OpenRequest(key.clone()));
        ctrl.handle_event(source(&key));
        if let Some(id) = draft {
            act(&mut ctrl, ThreadAction::DiscardDraft(id));
        } else {
            let AgentEvent::Threads { mut threads, finished } = threads(std::slice::from_ref(&key)) else {
                unreachable!()
            };
            threads[0].archived = true;
            ctrl.handle_event(AgentEvent::Threads { threads, finished });
        }
        let effects = act(&mut ctrl, ThreadAction::BackFromRequest);
        assert!(ctrl.state().list_view());
        assert!(!ctrl.render_snapshot().back_from_request);
        assert!(!has_command(&effects, |command| matches!(
            command,
            AgentCommand::Select { .. }
        )));
    }
}
