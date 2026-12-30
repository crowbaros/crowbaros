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
            "parent":{"access":"files-only","thread":"parent","turn":1,"group":"check","task":key.thread},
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

pub(super) fn no_navigation(effects: &[AgentEffect]) {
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
fn a_folded_decision_is_scoped_to_the_turn_and_kind_even_when_ids_repeat() {
    let resume = |share: bool, turn: u64| {
        let mut row = json!({"turn":turn, "state":"working", "message":"Review the change"});
        if share {
            row["share_requests"] = json!([{"request":"same","kind":"clipboard","state":"waiting"}]);
        } else {
            row["requests"] = json!([{"request":"same","kind":"command","state":"waiting",
                "detail":"printf HARBOR","answers":[{"answer":"once","name":"Allow once"}]}]);
        }
        parse_agent_event(&json!({"reply":"resumed","thread":"t-1","working":true,"turns":[row]})).unwrap()
    };
    for first in [false, true] {
        for next in [false, true] {
            for turn in [1, 2] {
                let mut ctrl = controller_with_two_threads();
                ctrl.handle_event(resume(first, 1));
                ctrl.handle_intent(AgentIntent::AskToggleCollapsed);
                assert!(ctrl.pending_ask().unwrap().collapsed);
                ctrl.handle_event(resume(next, turn));
                assert_eq!(
                    ctrl.pending_ask().unwrap().collapsed,
                    first == next && turn == 1,
                    "share {first} to {next}, turn {turn}"
                );
            }
        }
    }
}

#[test]
fn an_exact_request_in_a_child_opens_and_returns_to_the_original_project_draft() {
    let mut ctrl = controller_with_two_threads();
    ctrl.handle_event(AgentEvent::Projects(
        vec![],
        vec![ProjectSummary {
            archive: None,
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
            crate::agent::types::ThreadSource::Conversation("second".into())
        )))
    );
    assert!(ctrl.render_snapshot().back_from_visit);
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
    let back = act(&mut ctrl, ThreadAction::BackFromVisit);
    assert!(back.contains(&AgentEffect::Focus(FocusTarget::Composer)));
    assert_eq!(ctrl.current_draft(), "Keep this paragraph");
    assert_eq!(ctrl.render_snapshot().active_unsent, Some(original));
    assert_eq!(ctrl.state().draft_project().unwrap().id, "draft");
    assert!(!ctrl.render_snapshot().back_from_visit);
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
        AgentEffect::AnswerShareWithGrant { grants, thread, request, answer }
            if grants.is_empty() && thread == "second" && request == "same" && answer == "no"
    )));
    assert!(!has_command(&effects, |cmd| matches!(
        cmd,
        AgentCommand::Answer { .. } | AgentCommand::AnswerQuestion { .. }
    )));
    let back = act(&mut ctrl, ThreadAction::BackFromVisit);
    assert!(back.contains(&AgentEffect::Focus(FocusTarget::Surface)));
    assert_eq!(ctrl.state().thread(), Some("t-1"));
    assert_eq!(ctrl.current_draft(), "My notes");
    assert_eq!(ctrl.render_snapshot().place, Some(place));
}

#[test]
fn opening_a_request_puts_away_the_command_list_and_keeps_the_slash_draft() {
    let mut ctrl = controller_with_two_threads();
    let key = RequestLink {
        share: true,
        ..link("second")
    };
    ctrl.handle_event(threads(std::slice::from_ref(&key)));
    act(&mut ctrl, ThreadAction::Open("second".into()));
    ctrl.handle_event(parse_agent_event(&json!({"reply":"resumed","thread":"second","turns":[]})).unwrap());
    ctrl.handle_intent(AgentIntent::DraftChanged("/mod".into()));
    assert!(ctrl.menu().is_some());
    act(&mut ctrl, ThreadAction::List);
    act(&mut ctrl, ThreadAction::OpenRequest(key.clone()));
    let opened = ctrl.handle_event(source(&key));
    assert!(opened.contains(&AgentEffect::Focus(FocusTarget::Request)));
    assert_eq!(ctrl.pending_ask().unwrap().link, key);
    assert_eq!(ctrl.current_draft(), "/mod");
    assert!(ctrl.menu().is_none());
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
    assert!(ctrl.render_snapshot().back_from_visit);
    ctrl.handle_intent(AgentIntent::RememberPlace {
        thread: key.thread.clone(),
        place: ReadingPlace {
            at_bottom: true,
            composer: true,
            ..original
        },
    });
    let back = act(&mut ctrl, ThreadAction::BackFromVisit);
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
        assert!(!ctrl.render_snapshot().back_from_visit);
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
fn a_late_decision_cannot_grant_access_while_its_thread_is_stopping() {
    for share in [false, true] {
        for stop in [
            AgentIntent::StopTurn,
            AgentIntent::StopListed("t-1".into()),
            AgentIntent::StopAllFromMark,
        ] {
            for via_shortcut in [true, false] {
                let mut ctrl = controller_with_two_threads();
                let mut turn = json!({"turn":1,"state":"working","message":"Check a file"});
                let answer = if share {
                    turn["share_requests"] = json!([{"request":"same","kind":"clipboard","state":"waiting"}]);
                    AgentIntent::AnswerShare {
                        request: "same".into(),
                        answer: "once".into(),
                    }
                } else {
                    turn["requests"] = json!([{"request":"same","kind":"command","state":"waiting",
                        "detail":"printf HARBOR","answers":[{"answer":"once","name":"Allow once"}]}]);
                    AgentIntent::AnswerRequest {
                        request: "same".into(),
                        answer: "once".into(),
                    }
                };
                let answer = if via_shortcut {
                    AgentIntent::AnswerWaiting(0)
                } else {
                    answer
                };
                ctrl.handle_event(
                    parse_agent_event(&json!({"reply":"resumed","thread":"t-1","working":true,"turns":[turn]}))
                        .unwrap(),
                );
                ctrl.handle_event(
                    parse_agent_event(&json!({"event":"threads","threads":[
                        {"thread":"t-1","turns":1,"working":true,"waiting":true,
                         "pending":[{"link":{"thread":"t-1","turn":1,"request":"same","share":share},"title":"Check?"}]}
                    ]}))
                    .unwrap(),
                );
                ctrl.handle_intent(AgentIntent::DraftChanged("Read this later".into()));
                assert!(ctrl.pending_ask().is_some());
                ctrl.handle_intent(stop.clone());
                for request in [Some("different".into()), None] {
                    ctrl.handle_event(AgentEvent::Error {
                        code: "no-request".into(),
                        message: "A different request has ended".into(),
                        request,
                    });
                    assert!(ctrl.pending_ask().is_none());
                }
                let grants = |effects: &[AgentEffect]| {
                    effects.iter().any(|effect| {
                        let answers = matches!(
                            effect,
                            AgentEffect::SendLeverCommand(
                                AgentCommand::Answer { .. } | AgentCommand::AnswerQuestion { .. }
                            )
                        );
                        answers
                            || matches!(effect, AgentEffect::AnswerShareWithGrant { grants, .. } if !grants.is_empty())
                    })
                };
                assert!(!grants(&ctrl.handle_intent(answer.clone())), "{stop:?} {answer:?}");
                assert!(ctrl.pending_ask().is_none() && ctrl.render_snapshot().pending_ask.is_none());
                assert!(ctrl.render_snapshot().send_blocker().is_some());
                assert!(ctrl.handle_intent(AgentIntent::Enter).is_empty());
                assert_eq!(ctrl.current_draft(), "Read this later");
                ctrl.handle_event(AgentEvent::Error {
                    code: "storage-error".into(),
                    message: "Could not stop".into(),
                    request: None,
                });
                assert!(ctrl.pending_ask().is_some());
                assert!(
                    grants(&ctrl.handle_intent(answer)),
                    "{stop:?} share={share} shortcut={via_shortcut}"
                );
            }
        }
    }
}

fn incoming_question(thread: &str) -> AgentEvent {
    parse_agent_event(&json!({
        "reply":"resumed","thread":thread,"working":true,"turns":[
            {"turn":1,"message":"Title","state":"working","requests":[
                {"request":"same","kind":"question","questions":[{"id":"name","prompt":"Which title?"}]}
            ]}
        ]
    }))
    .unwrap()
}

#[test]
fn a_question_waits_for_an_active_paste_or_file_choice_only_on_its_own_draft() {
    use crate::agent::DraftIntake;
    for source in [
        DraftIntake::PasteText,
        DraftIntake::PasteFiles,
        DraftIntake::Attach,
        DraftIntake::Reference,
    ] {
        for (target, active) in [("t-1", true), ("t-2", true), ("t-1", false)] {
            let mut ctrl = controller_with_two_threads();
            let intake = ctrl.track_intake(target, source);
            let pending = active.then_some(intake);
            assert_eq!(
                ctrl.file_picker_open(),
                active && matches!(source, DraftIntake::Attach | DraftIntake::Reference)
            );
            ctrl.handle_event(incoming_question("t-1"));
            let protects = target == "t-1" && active;
            assert_eq!(ctrl.pending_ask().unwrap().collapsed, protects, "{source:?} {target}");
            assert_eq!(ctrl.pending_question().is_none(), protects);
            drop(pending);
            if protects {
                ctrl.handle_intent(AgentIntent::DraftChanged("Notes for Friday".into()));
                ctrl.handle_event(incoming_question("t-1"));
                assert_eq!(ctrl.draft_for("t-1"), Some("Notes for Friday"));
                assert!(ctrl.pending_question().is_none());
                assert!(!has_command(&ctrl.handle_intent(AgentIntent::Enter), |_| true));
            }
        }
    }
}

#[test]
fn only_an_open_comment_on_this_thread_holds_back_a_question() {
    for (elsewhere, open) in [(false, true), (false, false), (true, true)] {
        let mut ctrl = controller_with_two_threads();
        let comment = open.then_some(ctrl.track_quote());
        let target = if elsewhere { "t-2" } else { "t-1" };
        if elsewhere {
            act(&mut ctrl, ThreadAction::Open(target.into()));
        }
        assert_eq!(ctrl.state().thread(), Some(target));
        ctrl.handle_event(incoming_question(target));
        let protects = open && !elsewhere;
        assert_eq!(ctrl.pending_ask().unwrap().collapsed, protects);
        assert_eq!(ctrl.pending_question().is_none(), protects);
        drop(comment);
    }
}

#[test]
fn each_comment_holds_its_own_question_until_the_thread_ends_or_the_comment_closes() {
    for ended in [None, Some(false), Some(true)] {
        let mut ctrl = controller_with_two_threads();
        let first = ctrl.track_quote();
        act(&mut ctrl, ThreadAction::Open("t-2".into()));
        ctrl.handle_event(parse_agent_event(&json!({"reply":"resumed","thread":"t-2","turns":[]})).unwrap());
        assert_eq!(ctrl.state().thread(), Some("t-2"));
        let second = ctrl.track_quote();
        if let Some(deleted) = ended {
            ctrl.handle_event(AgentEvent::Lifecycle {
                thread: "t-1".into(),
                deleted,
                warning: None,
                announced: false,
            });
        }
        assert!(ctrl.tracks_quote(&second));
        assert_eq!(ctrl.tracks_quote(&first), ended.is_none());
        if ended.is_none() {
            act(&mut ctrl, ThreadAction::Open("t-1".into()));
            assert_eq!(ctrl.state().thread(), Some("t-1"));
            ctrl.handle_event(incoming_question("t-1"));
            assert!(ctrl.pending_ask().unwrap().collapsed);
            assert!(ctrl.pending_question().is_none());
        }
    }
}

#[test]
fn adding_a_quote_returns_to_its_own_draft_and_keeps_the_unfinished_answer_separate() {
    use crate::agent::controller::QuoteTarget;
    for (desktop_target, closed) in [
        (Some("t-2"), false),
        (Some("t-2"), true),
        (Some("t-1"), true),
        (Some("t-1"), false),
        (None, false),
    ] {
        let mut ctrl = controller_with_two_threads();
        ctrl.handle_intent(AgentIntent::DraftChanged("My note".into()));
        ctrl.handle_event(incoming_question("t-1"));
        ctrl.handle_intent(AgentIntent::AskToggleCollapsed);
        ctrl.handle_intent(AgentIntent::DraftChanged("First watch".into()));
        if closed {
            ctrl.handle_intent(AgentIntent::DrawerClosed);
        }
        let add = if let Some(target) = desktop_target {
            AgentIntent::AddQuote(Box::new(crate::agent::controller::QuoteInput {
                at: crate::agent::controller::QuoteAt::Chosen(QuoteTarget::Thread(target.into())),
                preview: "Harbor".into(),
                markdown: "Harbor".into(),
                comment: "Title".into(),
                is_code: false,
                code_language: None,
                source: None,
                images: Vec::new(),
            }))
        } else {
            AgentIntent::AddQuote(Box::new(crate::agent::controller::QuoteInput {
                preview: "Harbor".into(),
                markdown: "Harbor".into(),
                comment: "Title".into(),
                is_code: false,
                code_language: None,
                ..Default::default()
            }))
        };
        assert!(!has_command(&ctrl.handle_intent(add), |_| true));
        if closed {
            ctrl.handle_intent(AgentIntent::DrawerOpened);
        }
        assert_eq!(ctrl.staged_quotes_for_key(desktop_target.unwrap_or("t-1")), 1);
        if desktop_target == Some("t-2") {
            assert_eq!(ctrl.current_draft(), "First watch");
            assert_eq!(ctrl.pending_question().unwrap().custom_answer, "First watch");
            continue;
        }
        assert_eq!(
            ctrl.current_draft(),
            "My note",
            "target {desktop_target:?}, closed {closed}"
        );
        ctrl.handle_intent(AgentIntent::DraftChanged("My note here".into()));
        ctrl.handle_event(incoming_question("t-1"));
        ctrl.handle_intent(AgentIntent::DrawerClosed);
        ctrl.handle_intent(AgentIntent::DrawerOpened);
        assert!(ctrl.pending_question().is_none());
        assert!(ctrl.pending_ask().unwrap().collapsed);
        assert_eq!(ctrl.current_draft(), "My note here");
        assert!(!has_command(&ctrl.handle_intent(AgentIntent::Enter), |_| true));
        ctrl.handle_intent(AgentIntent::AskToggleCollapsed);
        assert_eq!(ctrl.pending_question().unwrap().custom_answer, "First watch");
        assert_eq!(ctrl.current_draft(), "First watch");
        let sent = ctrl.handle_intent(AgentIntent::Enter);
        assert!(has_command(&sent, |cmd| matches!(cmd,
            AgentCommand::AnswerQuestion { responses, .. } if responses["name"] == "First watch"
        )));
        assert_eq!(ctrl.draft_for("t-1"), Some("My note here"));
    }
}

#[test]
fn opening_a_paused_request_restores_its_answer_without_selecting_another_request() {
    let mut ctrl = controller_with_two_threads();
    let key = link("second");
    ctrl.handle_event(threads(&[key.clone(), link("first")]));
    act(&mut ctrl, ThreadAction::OpenRequest(key.clone()));
    ctrl.handle_event(source(&key));
    ctrl.handle_intent(AgentIntent::DraftChanged("Part two".into()));
    ctrl.handle_intent(AgentIntent::AddQuote(Box::new(crate::agent::controller::QuoteInput {
        preview: "Changes".into(),
        markdown: "Changes".into(),
        comment: "Check this".into(),
        is_code: false,
        code_language: None,
        ..Default::default()
    })));
    let prompt = ctrl.pending_ask().unwrap();
    assert_eq!(prompt.pending_count, 3);
    assert_eq!(prompt.link, key);
    assert!(prompt.collapsed);
    assert!(ctrl.current_draft().is_empty());
    ctrl.handle_intent(AgentIntent::DraftChanged("Follow up".into()));
    act(&mut ctrl, ThreadAction::List);
    act(&mut ctrl, ThreadAction::OpenRequest(key.clone()));
    ctrl.handle_event(source(&key));
    assert_eq!(ctrl.pending_ask().unwrap().link, key);
    assert_eq!(ctrl.pending_question().unwrap().custom_answer, "Part two");
    assert_eq!(ctrl.draft_for("second"), Some("Follow up"));
    assert_eq!(ctrl.staged_quotes_for_key("second"), 1);
}

#[test]
fn a_quote_holds_the_current_question_and_both_answers_until_the_person_returns() {
    let mut ctrl = controller_with_two_threads();
    ctrl.handle_event(
        parse_agent_event(&json!({
            "reply":"resumed","thread":"t-1","working":true,"turns":[
                {"turn":1,"message":"Title","state":"working","requests":[
                    {"request":"same","kind":"question","questions":[
                        {"id":"date","prompt":"Which day?","options":[{"id":"today","label":"Today"}]},
                        {"id":"name","prompt":"Which title?"}
                    ]}
                ]}
            ]
        }))
        .unwrap(),
    );
    ctrl.handle_intent(AgentIntent::QuestionToggleOption {
        request: "same".into(),
        question_id: "date".into(),
        option_label: "Today".into(),
    });
    ctrl.handle_intent(AgentIntent::QuestionAdvance { request: "same".into() });
    ctrl.handle_intent(AgentIntent::DraftChanged("Night watch".into()));
    assert_eq!(ctrl.pending_question().unwrap().question_index, 1);
    ctrl.handle_intent(AgentIntent::AddQuote(Box::new(crate::agent::controller::QuoteInput {
        preview: "Beacon".into(),
        markdown: "Beacon".into(),
        comment: String::new(),
        is_code: false,
        code_language: None,
        ..Default::default()
    })));
    assert!(matches!(ctrl.pending_ask().unwrap().kind,
        PendingAskKind::QuestionPrompt { prompt } if prompt == "Which title?"
    ));
    assert_eq!(ctrl.current_draft(), "");
    ctrl.handle_intent(AgentIntent::AskToggleCollapsed);
    assert_eq!(ctrl.current_draft(), "Night watch");
    assert_eq!(ctrl.pending_question().unwrap().question_index, 1);
    let sent = ctrl.handle_intent(AgentIntent::Enter);
    assert!(has_command(
        &sent,
        |cmd| matches!(cmd, AgentCommand::AnswerQuestion { responses, .. }
            if responses["name"] == "Night watch" && responses["date"] == "Today"
        )
    ));
    assert_eq!(ctrl.staged_quotes_for_key("t-1"), 1);
}

#[test]
fn selecting_a_delegate_without_words_starts_a_draft_before_a_question_arrives() {
    let mut ctrl = controller_with_two_threads();
    ctrl.handle_intent(AgentIntent::Pick(crate::agent::slash::Run::PickDelegate {
        prefix: String::new(),
        delegate: crowbar_protocol::lever::TurnDelegate {
            saved: None,
            access: crowbar_protocol::lever::DelegateAccess::FilesOnly,
            instance: "codex".into(),
            name: "Codex".into(),
            model: "test-model".into(),
            effort: "high".into(),
        },
    }));
    assert!(ctrl.render_snapshot().staged_delegate.is_some());
    assert!(ctrl.current_draft().is_empty());
    ctrl.handle_event(incoming_question("t-1"));
    assert!(ctrl.pending_ask().unwrap().collapsed);
    assert!(ctrl.pending_question().is_none());
    assert!(ctrl.render_snapshot().staged_delegate.is_some());
}

#[test]
fn a_question_arriving_at_any_point_in_a_draft_keeps_the_rest_of_the_draft_out_of_the_answer() {
    let draft = "Keep the lantern lit.\nÜber den Hafen 灯台";
    for split in draft.char_indices().map(|(i, c)| i + c.len_utf8()) {
        let mut ctrl = controller_with_two_threads();
        ctrl.handle_event(
            parse_agent_event(&json!({
                "event":"message","thread":"t-1","turn":1,"text":"Choose a title"
            }))
            .unwrap(),
        );
        ctrl.handle_intent(AgentIntent::DraftChanged(draft[..split].into()));
        let question = || {
            parse_agent_event(&json!({
                "event":"request","thread":"t-1","turn":1,"request":"same","kind":"question",
                "title":"Title","questions":[{"id":"title","prompt":"Which title?"}],"state":"waiting"
            }))
            .unwrap()
        };
        let effects = ctrl.handle_event(question());
        assert_eq!(ctrl.current_draft(), &draft[..split], "split {split}");
        assert!(
            !effects
                .iter()
                .any(|e| matches!(e, AgentEffect::SetComposerText(_) | AgentEffect::Focus(_)))
        );
        ctrl.handle_intent(AgentIntent::DraftChanged(draft.into()));
        ctrl.handle_event(question());
        assert_eq!(ctrl.draft_for("t-1"), Some(draft));
        assert!(ctrl.pending_ask().unwrap().collapsed);
        assert!(ctrl.pending_question().is_none());
        assert_eq!(ctrl.render_snapshot().send_blocker(), Some("Answer the question first"));
        let enter = ctrl.handle_intent(AgentIntent::Enter);
        assert!(!has_command(&enter, |_| true));
        assert!(enter.contains(&AgentEffect::Focus(FocusTarget::Request)));
        assert_eq!(ctrl.current_draft(), draft);
        ctrl.handle_intent(AgentIntent::StopTurn);
        assert!(ctrl.handle_intent(AgentIntent::AskToggleCollapsed).is_empty());
        assert_eq!(ctrl.current_draft(), draft);
        assert_eq!(ctrl.draft_for("t-1"), Some(draft));
    }
}

#[test]
fn starting_an_answer_keeps_the_whole_note_and_never_submits_it_as_an_answer() {
    for note in ["Keep writing", "Keep two lines\n", "/mode plan", "/"] {
        let mut ctrl = controller_with_two_threads();
        ctrl.handle_intent(AgentIntent::DraftChanged(note.into()));
        if note == "/" {
            assert!(ctrl.menu().is_some());
        }
        ctrl.handle_event(
            parse_agent_event(&json!({
                "reply":"resumed","thread":"t-1","working":true,"turns":[
                    {"turn":1,"message":"Title","state":"working","requests":[
                        {"request":"same","kind":"question","questions":[{"id":"name","prompt":"Which title?"}]}
                    ]}
                ]
            }))
            .unwrap(),
        );
        assert_eq!(ctrl.current_draft(), note);
        assert!(ctrl.menu().is_none());
        let opened = ctrl.handle_intent(AgentIntent::AskToggleCollapsed);
        assert!(opened.contains(&AgentEffect::Focus(FocusTarget::Composer)));
        assert!(ctrl.current_draft().is_empty());
        assert!(ctrl.pending_question().unwrap().custom_answer.is_empty());
        assert!(!has_command(&ctrl.handle_intent(AgentIntent::Enter), |_| true));
        ctrl.handle_intent(AgentIntent::DraftChanged("First watch".into()));
        ctrl.handle_intent(AgentIntent::DrawerClosed);
        ctrl.handle_intent(AgentIntent::DrawerOpened);
        assert_eq!(ctrl.current_draft(), "First watch");
        let sent = ctrl.handle_intent(AgentIntent::Enter);
        assert!(has_command(&sent, |command| matches!(command,
            AgentCommand::AnswerQuestion { responses, .. } if responses["name"] == "First watch"
        )));
        ctrl.handle_event(
            parse_agent_event(&json!({
                "event":"request","thread":"t-1","turn":1,"request":"same","kind":"question",
                "title":"Title","state":"answered","answer":"reply"
            }))
            .unwrap(),
        );
        assert_eq!(ctrl.current_draft(), note);
    }
}

#[test]
fn stop_covers_a_question_before_the_list_catches_up_but_never_a_later_turn() {
    for stop in [AgentIntent::StopTurn, AgentIntent::StopAllFromCompositor] {
        let mut ctrl = controller_with_two_threads();
        ctrl.handle_intent(AgentIntent::DraftChanged("Notes".into()));
        let question = |turn| {
            parse_agent_event(&json!({"reply":"resumed","thread":"t-1","working":true,"mode":"ask-first","turns":[
            {"turn":turn,"message":"Which chapter?","state":"working","requests":[
                {"request":"same","kind":"question","title":"Choose","questions":[{"id":"name","prompt":"Chapter?"}]}
            ]}
        ]})).unwrap()
        };
        ctrl.handle_event(question(2));
        assert_eq!(ctrl.current_draft(), "Notes");
        ctrl.handle_intent(AgentIntent::AskToggleCollapsed);
        ctrl.handle_intent(AgentIntent::DraftChanged("Chapter one".into()));
        assert!(ctrl.pending_question().is_some());
        ctrl.handle_intent(stop.clone());
        assert!(ctrl.handle_intent(AgentIntent::Enter).is_empty());
        assert!(ctrl.pending_question().is_none());
        assert_eq!(ctrl.current_draft(), "Notes");
        assert_ne!(ctrl.composer_placeholder(), "Type your answer");
        ctrl.handle_intent(AgentIntent::DraftChanged("Notes in progress".into()));
        ctrl.handle_event(AgentEvent::Error {
            code: "disconnected".into(),
            message: "Could not stop".into(),
            request: None,
        });
        assert_eq!(ctrl.pending_question().unwrap().custom_answer, "Chapter one");
        ctrl.handle_intent(stop);
        assert_eq!(ctrl.current_draft(), "Notes in progress");
        ctrl.handle_event(AgentEvent::Activity {
            working: vec!["t-1".into()],
            waiting: vec!["t-1".into()],
        });
        assert!(ctrl.pending_question().is_none());
        ctrl.handle_event(
            parse_agent_event(&json!({"event":"request","thread":"t-1","turn":2,"request":"same",
                "kind":"question","state":"withdrawn","title":"Choose"}))
            .unwrap(),
        );
        assert_eq!(
            ctrl.render_snapshot().send_blocker(),
            Some("Wait for this turn to stop")
        );
        ctrl.handle_event(AgentEvent::Stopped {
            thread: "t-1".into(),
            turn: 2,
        });
        assert_eq!(ctrl.current_draft(), "Notes in progress");
        assert_eq!(ctrl.render_snapshot().send_blocker(), None);
        ctrl.handle_event(question(3));
        assert_eq!(ctrl.current_draft(), "Notes in progress");
        ctrl.handle_intent(AgentIntent::AskToggleCollapsed);
        assert_eq!(ctrl.pending_question().unwrap().custom_answer, "");
    }
}

#[test]
fn refreshed_permission_choices_keep_their_identity_until_the_query_changes() {
    let offer = |ids: &[&str]| {
        let mut offer = sample_offer();
        offer.modes = ids
            .iter()
            .map(|id| ModeInfo {
                id: (*id).into(),
                name: (*id).into(),
            })
            .collect();
        AgentEvent::Offer(offer)
    };
    let mut orders = vec![Vec::new()];
    for mode in ["ask-first", "full-access", "read-only"] {
        for list in orders.clone() {
            for at in 0..=list.len() {
                let mut order = list.clone();
                order.insert(at, mode);
                orders.push(order);
            }
        }
    }
    for draft in ["/mode ", "/default-mode "] {
        for order in &orders {
            let mut ctrl = controller_with_two_threads();
            ctrl.handle_event(offer(&["ask-first", "full-access"]));
            ctrl.handle_intent(AgentIntent::DraftChanged(draft.into()));
            assert_eq!(ctrl.menu().unwrap().items[0].id, "choice:ask-first");
            ctrl.handle_event(offer(order));
            let menu = ctrl.menu().unwrap();
            assert_eq!(menu.items[0].id, "choice:ask-first");
            if draft == "/default-mode " {
                assert_eq!(menu.items[1].id, "choice:auto");
                assert_eq!(menu.items[2].id, "choice:full-access");
                assert!(menu.items.iter().all(|item| item.refusal.is_none()));
                continue;
            }
            assert_eq!(menu.items[1].id, "choice:full-access");
            for item in menu.items {
                let id = item.id.strip_prefix("choice:").unwrap();
                assert_eq!(item.refusal.is_none(), order.contains(&id));
            }
            let effects = ctrl.handle_intent(AgentIntent::Enter);
            let picked = effects.iter().find_map(|effect| match effect {
                AgentEffect::SendLeverCommand(
                    AgentCommand::SetMode { mode, .. } | AgentCommand::SetDefaultMode { mode },
                ) => Some(mode.as_str()),
                _ => None,
            });
            assert_eq!(picked, order.contains(&"ask-first").then_some("ask-first"));
            assert_eq!(ctrl.current_draft().is_empty(), order.contains(&"ask-first"));
            ctrl.handle_intent(AgentIntent::DraftChanged(String::new()));
            ctrl.handle_intent(AgentIntent::DraftChanged(draft.into()));
            let menu = ctrl.menu().unwrap();
            assert_eq!(menu.items.len(), order.len());
            for (item, id) in menu.items.iter().zip(order) {
                assert_eq!(item.id, format!("choice:{id}"));
                assert!(item.refusal.is_none());
            }
        }
    }
}

#[test]
fn a_stop_command_stays_bound_to_the_listed_turn_until_the_person_edits_the_command() {
    let message = |turn| {
        parse_agent_event(&json!({
            "event":"message","thread":"t-1","turn":turn,"text":"Build the index"
        }))
        .unwrap()
    };
    for draft in ["/", "/s", "/st", "/stop"] {
        for advance in [false, true] {
            let mut ctrl = controller_with_two_threads();
            ctrl.handle_event(message(1));
            ctrl.handle_intent(AgentIntent::DraftChanged(draft.into()));
            let menu = ctrl.menu().unwrap();
            let index = menu.items.iter().position(|i| i.id == "command:stop").unwrap();
            ctrl.handle_intent(AgentIntent::HoverMenuRow(index));
            ctrl.handle_event(AgentEvent::Stopped {
                thread: "t-1".into(),
                turn: 1,
            });
            if advance {
                ctrl.handle_event(message(2));
            }
            let stale = ctrl.handle_intent(AgentIntent::Enter);
            assert!(
                !has_command(&stale, |cmd| matches!(
                    cmd,
                    AgentCommand::Lifecycle { .. } | AgentCommand::Stop { .. } | AgentCommand::Send { .. }
                )),
                "{draft}, new turn {advance}"
            );
            assert_eq!(ctrl.current_draft(), draft);
            assert!(ctrl.state().error().is_none(), "{draft}, new turn {advance}");
            let menu = ctrl.menu().unwrap();
            let stop = &menu.items[index];
            assert_eq!(stop.id, "command:stop");
            assert!(stop.refusal.is_some());
            ctrl.handle_intent(AgentIntent::DraftChanged(String::new()));
            ctrl.handle_intent(AgentIntent::DraftChanged("/".into()));
            let menu = ctrl.menu().unwrap();
            let stop = menu.items.iter().position(|i| i.id == "command:stop");
            assert_eq!(stop.is_some(), advance);
            if let Some(at) = stop {
                let fresh = ctrl.handle_intent(AgentIntent::ClickMenuRow(at));
                assert!(has_command(
                    &fresh,
                    |cmd| matches!(cmd, AgentCommand::Stop{thread,turn:Some(2)} if thread=="t-1")
                ));
            }
        }
    }
}

#[test]
fn stopping_a_message_before_the_first_summary_keeps_the_next_message_available() {
    for stop in [AgentIntent::StopTurn, AgentIntent::StopAllFromMark] {
        let mut ctrl = controller_with_two_threads();
        let message = |turn| {
            parse_agent_event(&json!({
                "event":"message","thread":"t-1","turn":turn,"text":"Build the index"
            }))
            .unwrap()
        };
        ctrl.handle_event(message(1));
        ctrl.handle_intent(stop);
        assert_eq!(
            ctrl.render_snapshot().send_blocker(),
            Some("Wait for this turn to stop")
        );
        ctrl.handle_event(message(2));
        assert_eq!(ctrl.render_snapshot().send_blocker(), None);
    }
}

#[test]
fn stopping_or_leaving_a_question_never_prefills_another_turn_with_the_same_request_id() {
    for stop in [true, false] {
        let mut ctrl = controller_with_two_threads();
        let question = |turn| {
            parse_agent_event(&json!({"reply":"resumed","thread":"t-1","working":true,"turns":[
                {"turn":turn,"message":"Review","state":"working","requests":[
                    {"request":"same","kind":"question","questions":[{"id":"name","prompt":"Which chapter?"}]}
                ]}
            ]}))
            .unwrap()
        };
        ctrl.handle_event(question(1));
        ctrl.handle_intent(AgentIntent::DraftChanged("Only chapter one".into()));
        if stop {
            ctrl.handle_intent(AgentIntent::StopTurn);
        }
        ctrl.handle_event(question(2));
        let next = ctrl.pending_question().unwrap();
        assert!(next.custom_answer.is_empty() && !next.can_advance, "stop={stop}");
        assert!(ctrl.current_draft().is_empty());
        assert!(!has_command(&ctrl.handle_intent(AgentIntent::Enter), |cmd| {
            matches!(cmd, AgentCommand::AnswerQuestion { .. })
        }));
    }
}

#[test]
fn stopping_uses_the_request_in_front_even_if_the_list_does_not_show_it_yet() {
    for phase in ["working", "done"] {
        let mut ctrl = controller_with_two_threads();
        let working = phase == "working";
        let row = |waiting| {
            parse_agent_event(&json!({"event":"threads","threads":[
                {"thread":"t-1","turns":1,"working":working,"waiting":waiting,
                "pending":if waiting {json!([{"link":link("t-1"),"title":"Check?"}])} else {json!([])}}
            ]}))
            .unwrap()
        };
        ctrl.handle_event(row(false));
        ctrl.handle_event(
            parse_agent_event(&json!({"reply":"resumed","thread":"t-1","working":working,"turns":[
                {"turn":1,"message":"Review","state":phase,"requests":[
                    {"request":"same","kind":"command","state":"waiting",
                     "answers":[{"answer":"once","name":"Allow once"}]}
                ]}
            ]}))
            .unwrap(),
        );
        assert!(ctrl.pending_ask().is_some());
        ctrl.handle_intent(AgentIntent::StopTurn);
        assert!(ctrl.pending_ask().is_none(), "{phase}");
        ctrl.handle_event(row(true));
        assert!(ctrl.pending_ask().is_none(), "{phase} after summary");
        ctrl.handle_event(
            parse_agent_event(&json!({"event":"request","thread":"t-1","turn":1,"request":"same",
                "kind":"command","state":"withdrawn"}))
            .unwrap(),
        );
        ctrl.handle_event(
            parse_agent_event(&json!({"event":"request","thread":"t-1","turn":1,"request":"different",
                "kind":"command","state":"waiting","answers":[{"answer":"once","name":"Allow once"}]}))
            .unwrap(),
        );
        assert_eq!(ctrl.pending_ask().unwrap().link.request, "different");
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
    assert!(act(&mut ctrl, ThreadAction::OpenRequest(link("second"))).is_empty());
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
        let effects = act(&mut ctrl, ThreadAction::BackFromVisit);
        assert!(ctrl.state().list_view());
        assert!(!ctrl.render_snapshot().back_from_visit);
        assert!(!has_command(&effects, |command| matches!(
            command,
            AgentCommand::Select { .. }
        )));
    }
}

#[test]
fn back_from_threads_keeps_live_changes_only_if_the_thread_is_still_open() {
    for scenario in [
        "streaming",
        "done",
        "disconnected",
        "later turn",
        "finishing",
        "request",
        "queued",
    ] {
        let mut ctrl = controller_with_two_threads();
        ctrl.handle_event(
            parse_agent_event(&json!({"reply":"resumed","thread":"t-1","title":"First","working":true,
            "turns":[{"turn":1,"message":"Read","answer":"Beginning","state":"working"}]}))
            .unwrap(),
        );
        ctrl.handle_intent(AgentIntent::DraftChanged("Keep writing".into()));
        act(&mut ctrl, ThreadAction::List);
        ctrl.handle_event(
            parse_agent_event(&json!({"event":"text","thread":"t-1","turn":1,"text":" and middle"})).unwrap(),
        );
        assert_eq!(ctrl.state().turns()[0].answer, "Beginning and middle");
        if scenario == "disconnected" {
            ctrl.handle_event(AgentEvent::Disconnected);
            ctrl.handle_event(AgentEvent::Connected {
                status: status(true, true),
                resumed: None,
                preserved_thread: Some("t-1".into()),
                resume_error: None,
            });
        }
        let mut item = listed_thread("t-1", "First", "/home/person/Code/site");
        if matches!(scenario, "done" | "later turn") {
            ctrl.handle_event(AgentEvent::Done {
                thread: "t-1".into(),
                turn: 1,
            });
        }
        item.working = matches!(scenario, "streaming" | "request" | "queued");
        item.state = if item.working { "working" } else { "done" }.into();
        item.waiting = scenario == "request";
        item.queued = scenario == "queued";
        item.unread = !item.working;
        item.turns = if scenario == "later turn" { 2 } else { 1 };
        ctrl.handle_event(AgentEvent::Threads {
            threads: vec![item],
            finished: false,
        });
        let back = act(&mut ctrl, ThreadAction::BackFromList);
        assert_eq!(ctrl.state().thread(), Some("t-1"));
        assert!(!ctrl.state().list_view());
        assert_eq!(ctrl.current_draft(), "Keep writing");
        let reload = !matches!(scenario, "streaming" | "done");
        assert_eq!(ctrl.state().loading(), reload, "{scenario}");
        assert_eq!(
            has_command(
                &back,
                |cmd| matches!(cmd, AgentCommand::Select { thread: Some(id) } if id=="t-1")
            ),
            reload
        );
        assert_eq!(
            has_command(
                &back,
                |cmd| matches!(cmd, AgentCommand::MarkUnread { thread, unread: false } if thread=="t-1")
            ),
            scenario == "done"
        );
        if !reload {
            assert_eq!(ctrl.state().turns()[0].answer, "Beginning and middle");
            assert_eq!(ctrl.state().working(), scenario == "streaming");
        }
    }
}

#[test]
fn returning_from_threads_requires_the_same_destination_to_still_exist() {
    for retired in ["archived", "gone", "discarded", "project"] {
        let mut ctrl = controller_with_two_threads();
        ctrl.handle_event(threads(&[]));
        let mut draft = None;
        if retired == "discarded" {
            act(&mut ctrl, ThreadAction::New);
            ctrl.handle_intent(AgentIntent::DraftChanged("Keep writing".into()));
            draft = ctrl.render_snapshot().active_unsent;
        } else if retired == "project" {
            ctrl.handle_event(
                parse_agent_event(&json!({"event":"projects","projects":[
                    {"id":"saved","name":"Books","primary":"/books"}
                ]}))
                .unwrap(),
            );
            act(&mut ctrl, ThreadAction::NewInProject("saved".into()));
        }
        act(&mut ctrl, ThreadAction::List);
        assert!(ctrl.render_snapshot().back_from_list, "{retired}");
        match retired {
            "discarded" => {
                act(&mut ctrl, ThreadAction::DiscardDraft(draft.unwrap()));
            }
            "project" => {
                ctrl.handle_event(AgentEvent::Projects(vec![], Vec::new(), None));
            }
            _ => {
                let AgentEvent::Threads { mut threads, finished } = threads(&[]) else {
                    unreachable!()
                };
                if retired == "archived" {
                    threads[0].archived = true;
                } else {
                    threads.remove(0);
                }
                ctrl.handle_event(AgentEvent::Threads { threads, finished });
            }
        }
        assert!(!ctrl.render_snapshot().back_from_list, "{retired}");
        let effects = act(&mut ctrl, ThreadAction::BackFromList);
        assert!(ctrl.state().list_view(), "{retired}");
        assert!(!has_command(&effects, |command| matches!(
            command,
            AgentCommand::Select { .. }
        )));
    }
}

#[test]
fn a_new_turn_keeps_the_highlight_on_archive_and_makes_stop_available() {
    let mut ctrl = controller_with_two_threads();
    ctrl.handle_intent(AgentIntent::DraftChanged("/".into()));
    let at = ctrl
        .menu()
        .unwrap()
        .items
        .iter()
        .position(|item| item.id == "command:archive")
        .unwrap();
    ctrl.handle_intent(AgentIntent::HoverMenuRow(at));
    ctrl.handle_event(
        parse_agent_event(&json!({
            "event":"message","thread":"t-1","turn":1,"text":"Build the index"
        }))
        .unwrap(),
    );
    let menu = ctrl.menu().unwrap();
    assert_eq!(menu.items[at].id, "command:archive");
    assert!(
        menu.items
            .iter()
            .any(|item| item.id == "command:stop" && item.refusal.is_none())
    );
    let effects = ctrl.handle_intent(AgentIntent::Enter);
    assert!(has_command(
        &effects,
        |cmd| matches!(cmd, AgentCommand::Lifecycle { thread, delete: false } if thread == "t-1")
    ));
    assert!(!has_command(&effects, |cmd| matches!(cmd, AgentCommand::Stop { .. })));
}

#[test]
fn a_recordings_card_shares_what_it_names_together_and_takes_back_what_was_for_once() {
    use crate::compositor::{ShareKind, ShareScope};
    let window = (ShareKind::Window, Some("0x2".to_string()));
    let display = (ShareKind::Display, Some("DP-1".to_string()));
    let sound = (ShareKind::DesktopSound, None);
    let cards = [
        ("record_window", "0x2", false, vec![window.clone()]),
        ("record_window", "0x2", true, vec![window, sound.clone()]),
        ("record_display", "DP-1", true, vec![display, sound.clone()]),
        ("record_sound", "0x2", true, vec![sound]),
        ("window", "0x2", true, vec![(ShareKind::Window, Some("0x2".into()))]),
    ];
    for (kind, target, desktop_sound, shares) in cards {
        for (answer, scope) in [
            ("once", Some(ShareScope::Once)),
            ("allowance", Some(ShareScope::Allowance)),
            ("no", None),
        ] {
            let at = format!("{kind}, sound {desktop_sound}, {answer}");
            let mut ctrl = connected_controller();
            let card = |state: &str| {
                crate::agent::wire::parse_agent_event(&serde_json::json!({
                    "event": "share-request", "thread": "t-1", "turn": 1, "request": "sh-1", "kind": kind,
                    "target": target, "label": "Files", "desktop_sound": desktop_sound, "state": state,
                    "answer": (state == "answered").then_some(answer),
                }))
                .unwrap()
            };
            let resumed = serde_json::json!({
                "reply": "resumed", "thread": "t-1", "title": "T", "working": true,
                "turns": [{ "turn": 1, "state": "working", "message": "Record it" }],
            });
            ctrl.handle_intent(AgentIntent::DrawerOpened);
            ctrl.handle_intent(AgentIntent::Action(ThreadAction::Open("t-1".into())));
            ctrl.handle_event(crate::agent::wire::parse_agent_event(&resumed).unwrap());
            ctrl.handle_event(card("waiting"));
            let effects = ctrl.handle_intent(AgentIntent::AnswerShare {
                request: "sh-1".into(),
                answer: answer.into(),
            });
            let grants = effects
                .iter()
                .find_map(|effect| match effect {
                    AgentEffect::AnswerShareWithGrant { grants, .. } => Some(grants.clone()),
                    _ => None,
                })
                .unwrap();
            let expected: Vec<_> = scope
                .into_iter()
                .flat_map(|scope| shares.iter().map(move |share| (share.clone(), scope)))
                .collect();
            let given: Vec<_> = grants
                .iter()
                .map(|grant| ((grant.kind, grant.target.clone()), grant.scope))
                .collect();
            assert_eq!(given, expected, "{at}");
            let recorded = kind.starts_with("record_");
            assert!(grants.iter().all(|grant| grant.for_recording == recorded), "{at}");
            let token = (answer == "once").then_some("sh-1");
            assert!(grants.iter().all(|grant| grant.token.as_deref() == token), "{at}");
            let settled = ctrl.handle_event(card("answered"));
            let revoked: Vec<_> = settled
                .iter()
                .filter_map(|effect| match effect {
                    AgentEffect::RevokeShare {
                        kind, target, token, ..
                    } => Some(((kind.unwrap(), target.clone()), token.clone())),
                    _ => None,
                })
                .collect();
            let once: Vec<_> = shares
                .iter()
                .filter(|_| answer == "once")
                .map(|share| (share.clone(), Some("sh-1".to_string())))
                .collect();
            assert_eq!(revoked, once, "{at}");
        }
    }
}
