// SPDX-License-Identifier: MIT

use super::*;
use wire::{Outcome, Reply, Row, State, ThreadDetails};

fn details(session: &Session<'_>, id: &str) -> ThreadDetails {
    let snapshot = session.stream.snapshot();
    let thread = snapshot.threads.iter().find(|t| t.id == id).unwrap();
    thread.details.clone().unwrap()
}

fn set(id: &str, on: bool) -> Request {
    Request::SetSwitch {
        thread: id.into(),
        switch: "fast".into(),
        on,
    }
}

#[test]
fn a_changed_switch_shows_at_once_and_the_thread_is_followed_from_then_on() {
    scripted(
        |peer| {
            assert_eq!(
                request(peer),
                ClientRequest::SetSwitch {
                    thread: "idle".into(),
                    switch: "fast".into(),
                    on: true
                }
            );
            send(
                peer,
                json!({"reply":"switches-set","thread":"idle","switches":{"fast":true,"deep":false}}),
            );
            assert!(matches!(request(peer), ClientRequest::Resume {thread,..} if thread == "idle"));
            send(
                peer,
                json!({"reply":"resumed","thread":"idle","switches":{"fast":true,"deep":false},"turns":[]}),
            );
            send(
                peer,
                json!({"event":"thread-updated","thread":"idle","switches":{"fast":false,"deep":false}}),
            );
            send(
                peer,
                json!({"event":"thread-changes","threads":[{"thread":"idle","title":"Renamed"}],"removed":[]}),
            );
            send(peer, json!({"event":"thread-changes","threads":[],"removed":["idle"]}));
        },
        |session| {
            assert_eq!(details(session, "idle").switches, None);
            assert_eq!(details(session, "a").switches, Some([].into()));
            assert_eq!(session.dispatch(set("idle", true)).unwrap(), Reply::Ok {});
            let on = [("deep".to_owned(), false), ("fast".to_owned(), true)].into();
            assert_eq!(details(session, "idle").switches, Some(on));
            assert_eq!(session.next_refresh(Instant::now()).as_deref(), Some("idle"));
            let before = session.stream.cursor();
            session.resume("idle").unwrap();
            assert_eq!(session.stream.cursor(), before);
            let off: wire::Switches = [("deep".to_owned(), false), ("fast".to_owned(), false)].into();
            session.receive().unwrap();
            assert_eq!(details(session, "idle").switches, Some(off.clone()));
            session.receive().unwrap();
            assert_eq!(details(session, "idle").switches, Some(off));
            session.receive().unwrap();
            assert!(session.reads.of("idle").is_none());
        },
    );
}

#[test]
fn a_refused_switch_says_why_without_a_folder_and_leaves_the_thread_as_it_was() {
    const REFUSED: [(&str, &str, &str); 6] = [
        ("working", "This thread is already working on a turn.", ""),
        ("invalid-switch", "It has none.", ""),
        ("refused", "A read-only child keeps its Model.", ""),
        ("no-thread", "There is no thread idle.", ""),
        (
            "storage-error",
            "Cannot write /private/place",
            "Lever could not change this switch.",
        ),
        (
            "project-error",
            "Cannot read /private/place",
            "Lever could not change this switch.",
        ),
    ];
    scripted(
        |peer| {
            for (code, message, _) in REFUSED {
                assert!(matches!(request(peer), ClientRequest::SetSwitch { .. }));
                send(peer, json!({"reply":"error","code":code,"message":message}));
            }
        },
        |session| {
            let before = session.stream.cursor();
            for id in [String::new(), "x".repeat(65)] {
                let request = Request::SetSwitch {
                    thread: "idle".into(),
                    switch: id.clone(),
                    on: true,
                };
                assert!(matches!(session.dispatch(request).unwrap(), Reply::Error { .. }));
                let new = Request::Send {
                    target: wire::Target::New {
                        project: None,
                        instance: "h".into(),
                        model: "m".into(),
                        effort: None,
                        mode: "ask".into(),
                        place: None,
                        switches: Some([(id, true)].into()),
                    },
                    text: "Go".into(),
                    quotes: vec![],
                    uploads: vec![],
                };
                assert!(matches!(session.dispatch(new).unwrap(), Reply::Error { .. }));
            }
            for (_, message, shown) in REFUSED {
                let shown = if shown.is_empty() { message } else { shown };
                assert_eq!(
                    session.dispatch(set("idle", true)).unwrap(),
                    Reply::Error { message: shown.into() }
                );
            }
            assert_eq!(session.stream.cursor(), before);
        },
    );
}

#[test]
fn a_suggestion_appears_and_goes_with_levers_word_or_the_next_read() {
    scripted(
        |peer| {
            for text in [Some("Run the linter"), None, Some("Run the linter")] {
                send(
                    peer,
                    json!({"event":"prompt-suggestion","thread":"a","turn":1,"text":text}),
                );
            }
            assert!(matches!(request(peer), ClientRequest::Resume {thread,..} if thread == "a"));
            send(peer, resumed("a", ""));
        },
        |session| {
            for shown in [true, false, true] {
                session.receive().unwrap();
                let expected = shown.then(|| wire::Suggestion {
                    turn: wire::TurnId(1),
                    text: "Run the linter".into(),
                });
                assert_eq!(details(session, "a").suggestion, expected);
            }
            session.resume("a").unwrap();
            assert_eq!(details(session, "a").suggestion, None);
        },
    );
}

#[test]
fn a_decision_or_a_compaction_refreshes_its_turn_once() {
    scripted(
        |peer| {
            let compaction = |state: &str| json!({"compaction":"c","state":state});
            let allow = json!({"request":"r","act":"w","state":"answered","answer":"once"});
            for state in ["in-progress", "completed"] {
                let mut event = compaction(state);
                event["event"] = json!("compaction");
                event["thread"] = json!("a");
                event["turn"] = json!(1);
                send(peer, event);
                let mut event = allow.clone();
                event["event"] = json!("request");
                event["thread"] = json!("a");
                event["turn"] = json!(1);
                send(peer, event);
                assert!(matches!(request(peer), ClientRequest::Resume {thread,..} if thread == "a"));
                send(
                    peer,
                    json!({"reply":"resumed","thread":"a","turns":[
                        {"turn":1,"message":"Check","acts":[{"act":"w","state":"done"}],"requests":[allow],"compactions":[compaction(state)]},
                        {"turn":2,"message":"Next","state":"done"}
                    ]}),
                );
            }
        },
        |session| {
            for live in [true, false] {
                session.refresh.clear();
                session.receive().unwrap();
                assert_eq!(session.refresh.pop_first().as_deref(), Some("a"));
                session.receive().unwrap();
                assert_eq!(session.next_refresh(Instant::now()).as_deref(), Some("a"));
                assert_eq!(session.next_refresh(Instant::now()), None);
                session.resume("a").unwrap();
                let snapshot = session.stream.snapshot();
                let turn = snapshot.turns.iter().find(|t| t.thread == "a" && t.turn.0 == 1);
                assert_eq!(turn.is_some(), live);
                if let Some(turn) = turn {
                    assert!(
                        matches!(&turn.rows[..], [Row::Work { work, .. }, Row::Compaction { state: State::Running, .. }]
                        if work.outcome == Some(Outcome::Allowed))
                    );
                }
            }
        },
    );
}

#[test]
fn turning_a_harness_off_takes_its_mark_from_the_thread_at_the_next_check() {
    scripted(
        |peer| {
            send(
                peer,
                json!({"event":"thread-updated","thread":"b","instance":"h","harness_name":"Example"}),
            );
            for harnesses in [
                json!([{"id":"h","name":"Example","kind":"codex","accent":"#123456"}]),
                json!([]),
            ] {
                assert_eq!(request(peer), ClientRequest::RemoteStatus);
                send(
                    peer,
                    json!({"reply":"remote-status","roots":[],"shares":[],"prompts":{},"harnesses":harnesses}),
                );
            }
        },
        |session| {
            session.receive().unwrap();
            assert_eq!(details(session, "b").harness.as_deref(), Some("Example"));
            session.check_status().unwrap();
            assert_eq!(details(session, "b").mark.unwrap().kind, "codex");
            session.check_status().unwrap();
            assert_eq!(details(session, "b").mark, None);
        },
    );
}

#[test]
fn a_retry_warns_of_files_lever_finds_changed_after_the_turn_and_follows_a_child_let_go() {
    let child = |independent: bool| {
        json!({"event":"thread-changes","removed":[],"threads":[{"thread":"a","turns":1,"parent":
            {"access":"parent","independent":independent,"thread":"b","turn":1,"group":"g","task":"k"}}]})
    };
    scripted(
        move |peer| {
            let changes = json!({"files":1,"incomplete":false,"with_others":0});
            let compared = json!({"event":"turn-changes","thread":"a","turn":1,"changes":changes});
            for (event, ask) in [
                (child(false), Value::Null),
                (compared, json!("Files changed.")),
                (child(true), json!("Files changed.")),
            ] {
                send(peer, event);
                assert!(matches!(request(peer), ClientRequest::Resume {thread,..} if thread == "a"));
                send(
                    peer,
                    json!({"reply":"resumed","thread":"a","turns":[
                        {"turn":1,"message":"Check","state":"failed","retry":{"ask":ask}}
                    ]}),
                );
            }
        },
        |session| {
            for (warning, choose_model) in [
                (None, false),
                (Some("Files changed."), false),
                (Some("Files changed."), true),
            ] {
                session.refresh.clear();
                session.receive().unwrap();
                assert_eq!(session.next_refresh(Instant::now()).as_deref(), Some("a"));
                session.resume("a").unwrap();
                let snapshot = session.stream.snapshot();
                let turn = snapshot.turns.iter().find(|t| t.thread == "a").unwrap();
                let retry = turn.details.clone().unwrap().retry.unwrap();
                assert_eq!((retry.warning.as_deref(), retry.choose_model), (warning, choose_model));
            }
        },
    );
}

#[test]
fn a_failed_turn_stays_until_its_retry_lapses_even_behind_a_later_report() {
    scripted(
        |peer| {
            let first = json!({"turn":1,"message":"Check","state":"done"});
            let failed = json!({"turn":3,"message":"Check","state":"failed"});
            let mut offered = failed.clone();
            offered["retry"] = json!({});
            let report = json!({"turn":4,"message":"","state":"done"});
            let next = json!({"turn":5,"message":"Continue","state":"done"});
            for turns in [json!([first, offered, report]), json!([first, failed, report, next])] {
                assert!(matches!(request(peer), ClientRequest::Resume {thread,..} if thread == "a"));
                send(peer, json!({"reply":"resumed","thread":"a","turns":turns}));
            }
        },
        |session| {
            let shown = |session: &Session<'_>| {
                let snapshot = session.stream.snapshot();
                let turns = snapshot.turns.iter().filter(|t| t.thread == "a");
                turns.map(|t| t.turn.0).collect::<BTreeSet<_>>()
            };
            session.resume("a").unwrap();
            assert_eq!(shown(session), [3, 4].into());
            let before = session.stream.cursor();
            session.resume("a").unwrap();
            assert_eq!(shown(session), [5].into());
            let (_, json) = session.stream.feed().next(Some(&before), Features::ALL).unwrap();
            let frame: Value = serde_json::from_str(&json).unwrap();
            assert_eq!(frame["event"]["turn"]["turn"], "3");
            assert_eq!(frame["event"]["turn"]["details"]["retry"], Value::Null);
        },
    );
}

#[test]
fn a_thread_that_moves_to_another_harness_drops_the_suggestion_of_the_first() {
    scripted(
        |peer| {
            send(
                peer,
                json!({"event":"prompt-suggestion","thread":"a","turn":1,"text":"Run the linter"}),
            );
            for moving in [json!({"from_instance":"h","to_instance":"other"}), Value::Null] {
                send(
                    peer,
                    json!({"event":"thread-updated","thread":"a","instance":"other","pending_move":moving}),
                );
            }
            assert!(matches!(request(peer), ClientRequest::Resume {thread,..} if thread == "a"));
            let mut back = resumed("a", "");
            back["suggestion"] = json!({"turn":1,"text":"Run the linter"});
            send(peer, back);
        },
        |session| {
            session.receive().unwrap();
            assert!(details(session, "a").suggestion.is_some());
            for _ in 0..2 {
                session.refresh.clear();
                session.receive().unwrap();
                assert_eq!(details(session, "a").suggestion, None);
                assert_eq!(session.next_refresh(Instant::now()).as_deref(), Some("a"));
            }
            session.resume("a").unwrap();
            assert!(details(session, "a").suggestion.is_some());
        },
    );
}

#[test]
fn a_new_thread_starts_with_the_switches_the_phone_turned_on_and_no_default_of_the_desktop() {
    let start = |instance: &str, switches: Value| Request::Send {
        target: wire::Target::New {
            project: Some("p".into()),
            instance: instance.into(),
            model: "m".into(),
            effort: None,
            mode: "ask".into(),
            place: None,
            switches: serde_json::from_value(switches).unwrap(),
        },
        text: "Go".into(),
        quotes: vec![],
        uploads: vec![],
    };
    let cases = [
        (
            "h",
            json!({"fast":true}),
            Some(json!({"fast":true,"deep":false,"wide":false})),
        ),
        (
            "h",
            json!({"fast":true,"deep":true,"other":false}),
            Some(json!({"fast":true,"deep":true,"other":false,"wide":false})),
        ),
        ("h", json!({"fast":false}), None),
        ("h", json!({}), None),
        ("h", Value::Null, None),
        ("elsewhere", json!({"fast":true}), Some(json!({"fast":true}))),
    ];
    let expected = cases.clone();
    scripted(
        move |peer| {
            send(
                peer,
                json!({"event":"projects","projects":[{"id":"p","name":"P","primary":"/p",
                    "start":{"instance":"h"},"start_switches":{"wide":true}}]}),
            );
            for (_, _, switches) in expected {
                if switches.is_some() {
                    assert_eq!(request(peer), ClientRequest::RemoteStatus);
                    send(
                        peer,
                        json!({"reply":"remote-status","roots":[],"shares":[],"prompts":{},"default_instance":"h",
                            "new_thread":{"model":"m","switches":{"deep":true}}}),
                    );
                }
                let ClientRequest::Send { switches: sent, .. } = request(peer) else {
                    panic!("expected a message")
                };
                assert_eq!(sent.map(|sent| json!(sent)), switches);
                send(peer, json!({"reply":"sent","thread":"new","turn":1}));
            }
        },
        |session| {
            session.receive().unwrap();
            for (instance, switches, _) in cases {
                let reply = session.dispatch(start(instance, switches)).unwrap();
                assert_eq!(reply, Reply::Sent { thread: "new".into() });
            }
        },
    );
}

#[test]
fn an_older_page_keeps_a_retry_and_a_change_of_goals_or_notes_reads_the_offer_again() {
    let turn = |retry: Value| json!({"turn":1,"message":"Check","state":"failed","retry":retry});
    scripted(
        move |peer| {
            let project = |id: &str| json!({"event":"thread-changes","removed":[],"threads":[{"thread":id,"turns":1,"project":id}]});
            for id in ["a", "b"] {
                send(peer, project(id));
                assert!(matches!(request(peer), ClientRequest::Resume {thread,..} if thread == id));
                send(peer, json!({"reply":"resumed","thread":id,"turns":[turn(json!({}))]}));
            }
            assert!(matches!(request(peer), ClientRequest::ReadTurns {thread,before:2} if thread == "a"));
            send(peer, json!({"reply":"turns","thread":"a","turns":[turn(Value::Null)]}));
            for event in [
                json!({"event":"goals-changed","version":1,"project":"a","thread":"elsewhere"}),
                json!({"event":"notes-changed","project":"a"}),
            ] {
                send(peer, event);
            }
            assert!(matches!(request(peer), ClientRequest::Resume {thread,..} if thread == "a"));
            send(
                peer,
                json!({"reply":"resumed","thread":"a","turns":[turn(Value::Null)]}),
            );
        },
        |session| {
            for id in ["a", "b"] {
                session.refresh.clear();
                session.receive().unwrap();
                session.resume(id).unwrap();
            }
            let shown = |session: &Session<'_>, id: &str| {
                let snapshot = session.stream.snapshot();
                let turn = snapshot.turns.iter().find(|t| t.thread == id).unwrap();
                turn.details.clone().unwrap().retry
            };
            let before = Some(wire::TurnId(2));
            let page = Request::Turns {
                thread: "a".into(),
                before,
            };
            let Reply::Turns { turns, .. } = session.dispatch(page).unwrap() else {
                panic!("expected turns")
            };
            assert!(turns[0].details.as_ref().unwrap().retry.is_some());
            for _ in 0..2 {
                session.refresh.clear();
                session.receive().unwrap();
                assert_eq!(session.refresh, ["a".to_owned()].into());
            }
            session.resume("a").unwrap();
            assert_eq!(shown(session, "a"), None);
            assert!(shown(session, "b").is_some());
        },
    );
}
