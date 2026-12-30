use super::*;
use crate::agent::controller::{ChangeRead, UndoAction, UndoView};
use crate::agent::types::{FileRequest, FileResult};
use crate::agent::wire::parse_agent_event;
use crowbar_protocol::lever::{RecoveryPreview, RecoveryScope};
use serde_json::{Value, json};

fn event(message: Value) -> AgentEvent {
    parse_agent_event(&message).unwrap()
}

fn summary() -> AgentEvent {
    event(json!({"event":"turn-changes","thread":"t-1","turn":1,"changes":{"files":3,"incomplete":false}}))
}

fn files() -> AgentEvent {
    event(json!({"reply":"changes","thread":"t-1","turn":1,"files":[
        {"path":"chapter.txt","kind":"modified","detail":"text"},
        {"path":"cover.png","kind":"added","detail":"binary"},
        {"path":"notes.txt","kind":"deleted","detail":"text"}
    ]}))
}

fn read(file: Option<u32>) -> ThreadAction {
    ThreadAction::Changes {
        thread: "t-1".into(),
        turn: 1,
        file,
    }
}

fn reads(effects: &[AgentEffect], expected: Option<u32>) -> bool {
    has_command(effects, |cmd| {
        matches!(cmd,
            AgentCommand::ReadChanges {thread, turn:1, file} if thread == "t-1" && *file == expected
        )
    })
}

fn resumed() -> AgentEvent {
    event(json!({"reply":"resumed","thread":"t-1","turns":[
        {"turn":1,"message":"Revise chapter","state":"failed","changes":{"files":3,"incomplete":false}}
    ]}))
}

#[test]
fn file_changes_arrive_on_either_side_of_the_turn_ending_and_are_read_only_on_request() {
    for early in [true, false] {
        let mut ctrl = controller_with_two_threads();
        ctrl.handle_event(event(
            json!({"event":"message","thread":"t-1","turn":1,"text":"Revise chapter"}),
        ));
        if early {
            assert!(!reads(&ctrl.handle_event(summary()), None));
            assert!(!reads(&act(&mut ctrl, read(None)), None));
        }
        ctrl.handle_event(event(json!({"event":"stopped","thread":"t-1","turn":1})));
        ctrl.handle_event(event(
            json!({"event":"message","thread":"t-1","turn":2,"text":"Keep going"}),
        ));
        if !early {
            assert!(!reads(&ctrl.handle_event(summary()), None));
        }
        assert_eq!(ctrl.state().turns()[0].changes.unwrap().files, 3);
        assert!(ctrl.state().turns()[1].changes.is_none());
        ctrl.handle_intent(AgentIntent::DraftChanged("Keep this draft".into()));
        assert!(reads(&act(&mut ctrl, read(None)), None));
        assert!(!reads(&act(&mut ctrl, read(Some(0))), Some(0)));
        assert!(!reads(&ctrl.handle_event(files()), Some(0)));
        assert!(!reads(&act(&mut ctrl, read(Some(1))), Some(1)));
        assert!(reads(&act(&mut ctrl, read(Some(0))), Some(0)));
        ctrl.handle_event(summary());
        ctrl.handle_event(event(
            json!({"reply":"changes","thread":"t-1","turn":1,"file":0,"diff":"-old\n+new"}),
        ));
        assert!(
            matches!(ctrl.render_snapshot().changes.unwrap().diff, Some((0, ChangeRead::Ready(text))) if *text == "-old\n+new")
        );
        let diagnostic = serde_json::to_string(ctrl.state()).unwrap();
        assert!(!diagnostic.contains("chapter.txt") && !diagnostic.contains("+new"));
        assert_eq!(ctrl.current_draft(), "Keep this draft");
        assert!(ctrl.state().working());
    }
}

#[test]
fn changes_remain_optional_and_select_the_latest_turn_with_files() {
    let mut ctrl = controller_with_two_threads();
    let opened = ctrl.handle_event(event(json!({"reply":"resumed","thread":"t-1","turns":[
        {"turn":1,"message":"Write","state":"done","changes":{"files":1,"incomplete":false}},
        {"turn":2,"message":"Edit","state":"failed","changes":{"files":2,"incomplete":true}},
        {"turn":3,"message":"Read","state":"done","changes":{"files":0,"incomplete":false}}
    ]})));
    assert!(!reads(&opened, None));
    assert!(ctrl.render_snapshot().changes.is_none());
    let effects = act(&mut ctrl, ThreadAction::ChangeView);
    assert!(has_command(&effects, |cmd| matches!(
        cmd,
        AgentCommand::ReadChanges {
            turn: 2,
            file: None,
            ..
        }
    )));
    let latest = ThreadAction::Changes {
        thread: "t-1".to_owned(),
        turn: 3,
        file: None,
    };
    let switched = act(&mut ctrl, latest);
    assert!(!has_command(&switched, |cmd| matches!(
        cmd,
        AgentCommand::ReadChanges { .. }
    )));
    assert!(matches!(ctrl.render_snapshot().changes.unwrap().files, ChangeRead::Ready(list) if list.is_empty()));
    ctrl.handle_intent(AgentIntent::Dismiss);
    assert!(ctrl.render_snapshot().changes.is_none());
}

#[test]
fn the_previous_arrow_opens_an_earlier_comparison_as_soon_as_its_page_arrives() {
    for intent in ["previous", "restore", "dismiss", "switch"] {
        let mut ctrl = controller_with_two_threads();
        ctrl.handle_event(event(json!({"reply":"resumed","thread":"t-1","more":true,"turns":[
            {"turn":3,"message":"Edit","state":"done","changes":{"files":1,"incomplete":false}},
            {"turn":4,"message":"Read","state":"done","changes":{"files":0,"incomplete":false}}
        ]})));
        act(&mut ctrl, ThreadAction::ChangeView);
        if intent != "restore" {
            let effects = act(&mut ctrl, ThreadAction::EarlierTurns);
            assert!(has_command(&effects, |cmd| matches!(
                cmd, AgentCommand::EarlierTurns { thread, before: 3 } if thread == "t-1"
            )));
        }
        if intent == "dismiss" {
            ctrl.handle_intent(AgentIntent::Dismiss);
        } else if intent == "switch" {
            act(
                &mut ctrl,
                ThreadAction::Changes {
                    thread: "t-1".into(),
                    turn: 4,
                    file: None,
                },
            );
        }
        let effects = ctrl.handle_event(event(json!({"reply":"turns","thread":"t-1","turns":[
            {"turn":1,"message":"Write","state":"done","changes":{"files":3,"incomplete":false}},
            {"turn":2,"message":"Question","state":"done"}
        ]})));
        let shown = ctrl.render_snapshot().changes.map(|view| view.turn);
        assert_eq!(
            shown,
            match intent {
                "previous" => Some(1),
                "restore" => Some(3),
                "switch" => Some(4),
                _ => None,
            },
            "{intent}"
        );
        assert_eq!(reads(&effects, None), intent == "previous");
    }
}

#[test]
fn previous_continues_past_missing_comparisons_only_while_the_person_is_looking() {
    let earlier = |effects: &[AgentEffect], turn| {
        has_command(
            effects,
            |cmd| matches!(cmd, AgentCommand::EarlierTurns { thread, before } if thread == "t-1" && *before == turn),
        )
    };
    for stop in ["found", "dismiss", "budget"] {
        let mut ctrl = controller_with_two_threads();
        ctrl.handle_event(event(json!({"reply":"resumed","thread":"t-1","more":true,"turns":[
            {"turn":6,"message":"Edit","state":"done","changes":{"files":1,"incomplete":false}}
        ]})));
        act(&mut ctrl, ThreadAction::ChangeView);
        assert!(earlier(&act(&mut ctrl, ThreadAction::EarlierTurns), 6));
        let oldest = if stop == "budget" { 2 } else { 5 };
        for turn in (oldest..=5).rev() {
            let effects = ctrl.handle_event(event(json!({"reply":"turns","thread":"t-1","more":true,"turns":[
                {"turn":turn,"message":"Imported","state":"done"}
            ]})));
            if turn == 2 {
                assert!(!earlier(&effects, turn));
                assert!(earlier(&act(&mut ctrl, ThreadAction::EarlierTurns), 2));
            } else {
                assert!(earlier(&effects, turn), "search stopped at turn {turn}");
            }
        }
        if stop == "dismiss" {
            ctrl.handle_intent(AgentIntent::Dismiss);
        }
        let mut turns =
            vec![json!({"turn":1,"message":"Write","state":"done","changes":{"files":3,"incomplete":false}})];
        turns.extend((2..oldest).map(|n| json!({"turn":n,"message":"Imported","state":"done"})));
        let effects = ctrl.handle_event(event(json!({"reply":"turns","thread":"t-1","turns":turns})));
        assert_eq!(reads(&effects, None), stop != "dismiss");
        let shown = ctrl.render_snapshot().changes.map(|view| view.turn);
        assert_eq!(shown, (stop != "dismiss").then_some(1));
    }
}

#[test]
fn a_late_reply_cannot_replace_a_different_file_or_reopen_a_closed_view() {
    let mut ctrl = controller_with_two_threads();
    assert!(!reads(&ctrl.handle_event(resumed()), None));
    assert!(reads(&act(&mut ctrl, read(None)), None));
    ctrl.handle_event(files());
    assert!(reads(&act(&mut ctrl, read(Some(0))), Some(0)));
    assert!(reads(&act(&mut ctrl, read(Some(2))), Some(2)));
    for (thread, turn, index) in [("t-1", 1, 0), ("t-2", 1, 2), ("t-1", 2, 2)] {
        ctrl.handle_event(event(
            json!({"reply":"changes","thread":thread,"turn":turn,"file":index,"diff":"stale"}),
        ));
    }
    assert!(matches!(
        ctrl.render_snapshot().changes.unwrap().diff,
        Some((2, ChangeRead::Loading))
    ));
    ctrl.handle_event(event(json!({"reply":"changes","thread":"t-1","turn":1,"file":2})));
    assert!(matches!(
        ctrl.render_snapshot().changes.unwrap().diff,
        Some((2, ChangeRead::Unavailable))
    ));
    assert!(!reads(&act(&mut ctrl, read(Some(2))), Some(2)));
    assert!(ctrl.render_snapshot().changes.unwrap().diff.is_none());
    act(&mut ctrl, read(None));
    ctrl.handle_event(files());
    assert!(ctrl.render_snapshot().changes.is_none());
    assert!(reads(&act(&mut ctrl, read(None)), None));
    ctrl.handle_event(event(json!({"reply":"changes","thread":"t-1","turn":1})));
    assert!(matches!(
        ctrl.render_snapshot().changes.unwrap().files,
        ChangeRead::Unavailable
    ));
}

#[test]
fn a_first_listing_without_a_project_clears_the_resumed_comparison() {
    let AgentEvent::Resumed(record) = resumed() else {
        unreachable!()
    };
    let mut ctrl = AgentController::new(true);
    ctrl.handle_event(AgentEvent::Connected {
        status: status(true, true),
        resumed: Some(Box::new(record)),
        preserved_thread: None,
        resume_error: None,
    });
    ctrl.handle_intent(AgentIntent::DrawerOpened);
    assert!(reads(&act(&mut ctrl, read(None)), None));
    ctrl.handle_event(files());
    assert!(reads(&act(&mut ctrl, read(Some(0))), Some(0)));
    ctrl.handle_event(event(
        json!({"reply":"changes","thread":"t-1","turn":1,"file":0,"diff":"-old\n+new"}),
    ));
    assert!(matches!(
        ctrl.render_snapshot().changes.unwrap().diff,
        Some((0, ChangeRead::Ready(_)))
    ));
    ctrl.handle_event(event(json!({"event":"threads","threads":[{"thread":"t-1"}]})));
    assert!(ctrl.state().turns()[0].changes.is_none());
    assert!(ctrl.render_snapshot().changes.is_none());
}

#[test]
fn moving_a_thread_or_losing_its_project_choice_removes_the_old_summary_and_diff() {
    for moved in [
        json!({"reply":"project-made","thread":"t-1","cwd":"/work/other","created":true}),
        json!({"event":"thread-updated","thread":"t-1","cwd":"/work/other"}),
        json!({"event":"threads","threads":[{"thread":"t-1","project":"other","cwd":"/work/book"}]}),
        json!({"event":"threads","threads":[{"thread":"t-1","project_choices":["book","other"],"cwd":"/work/book"}]}),
        json!({"event":"thread-changes","threads":[{"thread":"t-1","project":"other","cwd":"/work/book"}]}),
        json!({"event":"thread-changes","threads":[{"thread":"t-1","project":"book","archived":true}]}),
        json!({"event":"thread-changes","removed":["t-1"]}),
    ] {
        let mut ctrl = controller_with_two_threads();
        let listing = json!({"event":"threads","threads":[{"thread":"t-1","project":"book","cwd":"/work/book"}]});
        ctrl.handle_event(event(listing.clone()));
        ctrl.handle_event(event(
            json!({"reply":"resumed","thread":"t-1","cwd":"/work/book","turns":[
                {"turn":1,"message":"Revise chapter","state":"done","changes":{"files":3,"incomplete":false}}
            ]}),
        ));
        act(&mut ctrl, read(None));
        ctrl.handle_event(files());
        ctrl.handle_event(event(listing));
        ctrl.handle_event(event(
            json!({"event":"thread-changes","threads":[{"thread":"t-2","project":"site"}],"removed":["t-3"]}),
        ));
        assert!(ctrl.render_snapshot().changes.is_some());
        assert!(ctrl.state().turns()[0].changes.is_some());
        ctrl.handle_event(event(moved.clone()));
        assert!(ctrl.state().turns().iter().all(|t| t.changes.is_none()), "{moved}");
        assert!(ctrl.render_snapshot().changes.is_none());
        assert!(!reads(&act(&mut ctrl, read(None)), None));
    }
}

#[test]
fn a_waiting_request_in_another_project_closes_the_comparison_only_when_opened() {
    let mut ctrl = controller_with_two_threads();
    let key = requests::link("second");
    ctrl.handle_event(requests::threads(&[requests::link("first"), key.clone()]));
    ctrl.handle_event(resumed());
    ctrl.handle_intent(AgentIntent::DraftChanged("Keep the chapter".into()));
    assert!(reads(&act(&mut ctrl, read(None)), None));
    ctrl.handle_event(files());
    assert!(reads(&act(&mut ctrl, read(Some(0))), Some(0)));
    act(&mut ctrl, ThreadAction::OpenRequest(key.clone()));
    ctrl.handle_event(requests::source(&requests::link("first")));
    assert!(ctrl.render_snapshot().changes.is_some());
    ctrl.handle_event(requests::source(&key));
    assert_eq!(ctrl.state().thread(), Some("second"));
    assert!(ctrl.render_snapshot().changes.is_none());
    ctrl.handle_event(event(
        json!({"reply":"changes","thread":"t-1","turn":1,"file":0,"diff":"-old\n+new"}),
    ));
    assert!(ctrl.render_snapshot().changes.is_none());
    act(&mut ctrl, ThreadAction::BackFromVisit);
    ctrl.handle_event(resumed());
    assert_eq!(ctrl.state().thread(), Some("t-1"));
    assert_eq!(ctrl.current_draft(), "Keep the chapter");
    assert!(ctrl.render_snapshot().changes.is_none());
    assert!(reads(&act(&mut ctrl, read(None)), None));
}

#[test]
fn file_changes_leave_with_the_thread_its_project_or_the_connection() {
    for end in [
        AgentEvent::Disconnected,
        resumed(),
        event(json!({"event":"threads","threads":[{"thread":"t-1","project":"other","cwd":"/home/person/Code/site"}]})),
        event(json!({"event":"turn-changes","thread":"t-1","turn":1,"changes":{"files":0,"incomplete":true}})),
        AgentEvent::Lifecycle {
            thread: "t-1".into(),
            deleted: true,
            warning: None,
            announced: true,
        },
    ] {
        let mut ctrl = controller_with_two_threads();
        ctrl.handle_event(resumed());
        act(&mut ctrl, read(None));
        ctrl.handle_event(files());
        assert!(ctrl.render_snapshot().changes.is_some());
        ctrl.handle_event(end);
        ctrl.handle_event(files());
        assert!(ctrl.render_snapshot().changes.is_none());
    }
    let mut ctrl = controller_with_two_threads();
    ctrl.handle_event(resumed());
    act(&mut ctrl, read(None));
    act(&mut ctrl, ThreadAction::Open("t-2".into()));
    ctrl.handle_event(files());
    assert!(ctrl.render_snapshot().changes.is_none());
    assert!(!reads(&act(&mut ctrl, read(None)), None));
}

fn file_request(effects: Vec<AgentEffect>) -> Option<(u64, FileRequest)> {
    effects.into_iter().find_map(|effect| match effect {
        AgentEffect::SendLeverCommand(AgentCommand::ReviewFiles { serial, request }) => Some((serial, *request)),
        _ => None,
    })
}

#[test]
fn selective_undo_only_narrows_a_preview_to_a_line_it_lists_for_that_file() {
    let mut ctrl = controller_with_two_threads();
    ctrl.handle_event(resumed());
    act(&mut ctrl, read(None));
    ctrl.handle_event(files());
    act(&mut ctrl, ThreadAction::UndoFiles(UndoAction::Choose));
    let select = |ctrl: &mut AgentController, path: &str, line| {
        let scope = RecoveryScope::Change {
            path: path.into(),
            line,
        };
        file_request(act(ctrl, ThreadAction::UndoFiles(UndoAction::Select(scope))))
    };
    assert!(select(&mut ctrl, "unknown", None).is_none());
    assert!(select(&mut ctrl, "chapter.txt", Some(1)).is_none());
    let (serial, FileRequest::Preview(file)) = select(&mut ctrl, "chapter.txt", None).unwrap() else {
        panic!()
    };
    assert_eq!(file.turn, 1);
    let page = serde_json::from_value(json!({
        "thread":"t-1","turn":1,"scope":file.scope,"at":1,"folders":["/work"],"base":"/work","digest":"page",
        "files":[{"path":"chapter.txt","kind":"modified","outcome":"conflict","conflict":"changed-since","lines":[1,9]}]
    }))
    .unwrap();
    ctrl.handle_event(AgentEvent::FilesReviewed {
        serial,
        result: Ok(FileResult::Preview(Box::new(page))),
    });
    assert!(select(&mut ctrl, "notes.txt", Some(9)).is_none());
    assert!(select(&mut ctrl, "chapter.txt", Some(4)).is_none());
    let (_, FileRequest::Preview(line)) = select(&mut ctrl, "chapter.txt", Some(9)).unwrap() else {
        panic!()
    };
    assert_eq!(line.thread, "t-1");
    assert_eq!(line.turn, 1);
    assert_eq!(
        line.scope,
        RecoveryScope::Change {
            path: "chapter.txt".into(),
            line: Some(9)
        }
    );
}

#[test]
fn selective_undo_needs_the_current_review_and_ignores_late_replies_and_duplicate_activations() {
    let mut ctrl = controller_with_two_threads();
    ctrl.handle_event(resumed());
    act(&mut ctrl, read(None));
    ctrl.handle_event(files());
    let choose = |ctrl: &mut AgentController, action| act(ctrl, ThreadAction::UndoFiles(action));
    let review = |serial, digest, stale| {
        let preview: RecoveryPreview = serde_json::from_value(json!({
            "thread":"t-1", "scope":{"kind":"thread"}, "turns":2, "at":1, "folders":["/work"], "base":"/work",
            "digest":digest, "stale":stale, "files":[{"path":"chapter.txt","kind":"modified","outcome":"restores"},
                {"path":"map","kind":"added","outcome":"conflict","conflict":"unattributed"}]
        }))
        .unwrap();
        AgentEvent::FilesReviewed {
            serial,
            result: Ok(FileResult::Preview(Box::new(preview))),
        }
    };
    let apply = |digest: &str| UndoAction::Apply(digest.into());
    assert!(file_request(choose(&mut ctrl, apply("old"))).is_none());
    choose(&mut ctrl, UndoAction::Choose);
    let thread = UndoAction::Select(RecoveryScope::Thread);
    let (old, _) = file_request(choose(&mut ctrl, thread.clone())).unwrap();
    assert!(file_request(choose(&mut ctrl, UndoAction::Cancel)).is_none());
    ctrl.handle_event(review(old, "old", false));
    assert!(ctrl.render_snapshot().changes.unwrap().undo.is_none());
    choose(&mut ctrl, UndoAction::Choose);
    let (current, request) = file_request(choose(&mut ctrl, thread)).unwrap();
    assert!(
        matches!(request, FileRequest::Preview(request) if request.turn == 0 && request.scope == RecoveryScope::Thread)
    );
    ctrl.handle_event(review(old, "old", false));
    assert!(file_request(choose(&mut ctrl, apply("old"))).is_none());
    ctrl.handle_event(review(current, "first", false));
    assert!(file_request(choose(&mut ctrl, apply("old"))).is_none());
    let (confirmed, request) = file_request(choose(&mut ctrl, apply("first"))).unwrap();
    assert!(
        matches!(request, FileRequest::Restore(request) if request.digest == "first" && request.include.is_empty())
    );
    assert!(file_request(choose(&mut ctrl, apply("first"))).is_none());
    for action in [
        ThreadAction::ChangeView,
        read(None),
        ThreadAction::UndoFiles(UndoAction::Cancel),
    ] {
        act(&mut ctrl, action);
        assert!(matches!(
            ctrl.render_snapshot()
                .changes
                .as_ref()
                .and_then(|view| view.undo.as_ref()),
            Some(UndoView::Waiting { applying: true, .. })
        ));
    }
    ctrl.handle_event(review(confirmed, "second", true));
    assert!(file_request(choose(&mut ctrl, apply("first"))).is_none());
    let (again, _) = file_request(choose(&mut ctrl, apply("second"))).unwrap();
    ctrl.handle_event(AgentEvent::FilesReviewed {
        serial: again,
        result: Err("Disconnected".into()),
    });
    assert!(matches!(
        ctrl.render_snapshot().changes.unwrap().undo,
        Some(UndoView::Failed { .. })
    ));
    let (_, retry) = file_request(choose(&mut ctrl, UndoAction::Retry)).unwrap();
    assert!(matches!(retry, FileRequest::Preview(_)));
}
