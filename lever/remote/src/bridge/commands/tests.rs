// SPDX-License-Identifier: MIT

use super::super::tests::{request, scripted, send};
use super::*;
use serde_json::{Value, json};
use wire::Request;

fn listing(thread: Option<&str>, instance: Option<&str>) -> Request {
    Request::Commands {
        thread: thread.map(Into::into),
        instance: instance.map(Into::into),
    }
}

#[test]
fn a_refusal_keeps_levers_words_but_never_the_program_of_a_missing_harness() {
    let asks = [
        ("unqueue", "queued", "unqueue", "queued"),
        ("stop_command", "work", "stop-command", "act"),
        ("withdraw_task", "task", "withdraw-task", "task"),
        ("stop_group", "group", "stop-group", "group"),
    ];
    scripted(
        move |peer| {
            for (_, _, op, key) in asks {
                let expected: Local = serde_json::from_value(json!({"op":op,"thread":"a",key:"x"})).unwrap();
                assert_eq!(request(peer), expected);
                send(
                    peer,
                    json!({"reply":"error","code":"refused","message":"It has already ended."}),
                );
            }
            for code in ["not-installed", "unsupported-version", "instance-off"] {
                assert!(matches!(request(peer), Local::Commands { .. }));
                send(
                    peer,
                    json!({"reply":"error","code":code,"message":"/home/person/bin/agent"}),
                );
            }
        },
        |session| {
            for (kind, key, _, _) in asks {
                let ask = serde_json::from_value(json!({"type":kind,"thread":"a",key:"x"})).unwrap();
                assert_eq!(session.dispatch(ask).unwrap(), error("It has already ended."));
            }
            for shown in [
                "This harness is unavailable.",
                "This harness is unavailable.",
                "/home/person/bin/agent",
            ] {
                assert_eq!(session.dispatch(listing(None, Some("h"))).unwrap(), error(shown));
            }
            let both = session.dispatch(listing(Some("a"), Some("h"))).unwrap();
            assert!(matches!(both, Reply::Error { .. }));
        },
    );
}

#[test]
fn a_harness_that_has_not_answered_yet_is_told_apart_from_one_without_commands() {
    scripted(
        |peer| {
            for known in [false, true] {
                assert!(
                    matches!(request(peer), Local::Commands { thread: Some(thread), instance: None } if thread == "a")
                );
                send(
                    peer,
                    json!({"reply":"commands","thread":"a","instance":"h","known":known}),
                );
            }
        },
        |session| {
            for expected in [false, true] {
                let reply = session.dispatch(listing(Some("a"), None)).unwrap();
                assert!(
                    matches!(reply, Reply::Commands { commands, known, more: false, .. } if commands.is_empty() && known == expected)
                );
            }
        },
    );
}

#[test]
fn only_a_change_to_what_a_thread_offers_reaches_the_stream() {
    let offer = |thread: &str, commands: Value| json!({"event":"commands","thread":thread,"commands":commands});
    let used = |tokens: u32| json!({"name":"compact","kind":"compact","description":format!("{tokens} used")});
    let plan = |state: &str| json!({"name":"plan","kind":"planning","hint":"on | off","description":state});
    let steps = [
        (offer("a", json!([used(1), plan("off")])), true),
        (offer("a", json!([used(2), plan("off")])), false),
        (offer("b", json!([used(2), plan("off")])), true),
        (offer("a", json!([used(2), plan("on")])), true),
        (offer("a", json!([used(2), plan("on"), {"name":"stop"}])), false),
        (offer("a", json!([used(2), plan("on"), {"name":"review"}])), true),
        (offer("gone", json!([used(2)])), false),
        (offer("a", json!([])), true),
        (json!({"event":"commands","instance":"h","commands":[used(3)]}), false),
    ];
    let events: Vec<_> = steps.iter().map(|(event, _)| event.clone()).collect();
    scripted(
        move |peer| events.into_iter().for_each(|event| send(peer, event)),
        |session| {
            for (event, published) in steps {
                let before = session.stream.cursor();
                session.receive().unwrap();
                assert_eq!(session.stream.cursor() != before, published, "{event}");
                assert!(session.refresh.is_empty());
            }
        },
    );
}

#[test]
fn a_list_that_lever_filled_in_itself_is_not_yet_the_harnesss_answer() {
    let compact = json!({"name":"compact","kind":"compact"});
    let steps = [
        (json!([]), true, true),
        (json!([compact]), true, false),
        (json!([compact, {"name":"plan","kind":"planning"}]), true, true),
        (json!([compact]), false, true),
    ];
    let lists: Vec<_> = steps
        .iter()
        .map(|(list, fallback, _)| (list.clone(), *fallback))
        .collect();
    scripted(
        move |peer| {
            for (list, fallback) in lists {
                assert!(matches!(request(peer), Local::Commands { .. }));
                send(
                    peer,
                    json!({"reply":"commands","thread":"a","instance":"h","commands":list,"known":true,"fallback":fallback}),
                );
            }
        },
        |session| {
            for (list, _, expected) in steps {
                let reply = session.dispatch(listing(Some("a"), None)).unwrap();
                let Reply::Commands { commands, known, .. } = reply else {
                    panic!("expected commands")
                };
                assert_eq!((commands.len(), known), (list.as_array().unwrap().len(), expected));
            }
        },
    );
}

#[test]
fn a_list_that_returns_after_a_client_was_given_another_is_a_change() {
    let own = json!([{"name":"review"},{"name":"deploy"}]);
    let steps = [
        (None, true),
        (Some(own.clone()), false),
        (Some(json!([{"name":"review"}])), true),
    ];
    let given: Vec<_> = steps.iter().map(|(given, _)| given.clone()).collect();
    scripted(
        move |peer| {
            for given in given {
                if let Some(commands) = given {
                    assert!(matches!(request(peer), Local::Commands { .. }));
                    send(
                        peer,
                        json!({"reply":"commands","thread":"a","instance":"h","commands":commands}),
                    );
                }
                send(peer, json!({"event":"commands","thread":"a","commands":own}));
            }
        },
        |session| {
            for (given, published) in steps {
                if given.is_some() {
                    session.dispatch(listing(Some("a"), None)).unwrap();
                }
                let before = session.stream.cursor();
                session.receive().unwrap();
                assert_eq!(session.stream.cursor() != before, published, "{given:?}");
            }
        },
    );
}
