// SPDX-License-Identifier: MIT

use super::*;
use crate::bridge::{
    Session,
    side::error,
    tests::{WATCH_WAITS, request, scripted_from, send},
};
use proptest::prelude::*;
use serde_json::{Value, json};
use wire::TaskPage;

fn wait(id: &str, thread: &str, held: Option<&str>) -> Value {
    json!({"wait":id,"thread":thread,"on":"time","what":"At 9:00","repeat":true,"held":held,"next":1_800_000_000})
}

fn waits(list: &[Value]) -> Value {
    json!({"reply":"waits","waits":list})
}

fn task(state: &str, activity: &str) -> Value {
    json!({"event":"task","thread":"parent","task":{
        "id":"d","group":"g","turn":1,"position":0,"state":state,"instance":"h","model":"m","access":"parent",
        "child":{"thread":"child","turn":1},"started":1,"activity":activity
    }})
}

fn listed(session: &Session<'_>) -> Option<Vec<(String, Option<String>)>> {
    let snapshot = session.stream.snapshot();
    let waits = snapshot.waits.as_ref()?;
    Some(waits.iter().map(|wait| (wait.id.clone(), wait.held.clone())).collect())
}

fn list(session: &mut Session<'_>) -> Reply {
    session.dispatch(Request::Waits {}).unwrap()
}

fn end(session: &mut Session<'_>, thread: &str, wait: &str) -> Reply {
    session
        .dispatch(Request::EndWait {
            thread: thread.into(),
            wait: wait.into(),
        })
        .unwrap()
}

#[test]
fn waits_that_lever_cannot_read_leave_the_rest_available_until_it_can() {
    let refused = json!({"reply":"error","code":"storage-error","message":"Try again."});
    scripted_from(
        json!([{"thread":"a"}]),
        refused.clone(),
        &[],
        |peer| {
            for reply in [refused, waits(&[])] {
                assert_eq!(request(peer), WATCH_WAITS);
                send(peer, reply);
            }
        },
        |session| {
            assert_eq!(listed(session), None);
            assert_eq!(session.stream.snapshot().threads.len(), 1);
            assert_eq!(list(session), error("Try again."));
            assert!(matches!(list(session), Reply::Waits { waits, .. } if waits.is_empty()));
            assert_eq!(listed(session), Some(vec![]));
        },
    );
}

#[test]
fn a_wait_is_shown_as_it_is_set_held_and_ended() {
    scripted_from(
        json!([{"thread":"a"}]),
        waits(&[wait("one", "a", None)]),
        &[],
        |peer| {
            for (state, id, held) in [
                ("waiting", "two", None),
                ("held", "one", Some("stop")),
                ("held", "one", Some("stop")),
                ("ended", "one", None),
                ("ended", "one", None),
            ] {
                send(
                    peer,
                    json!({"event":"wait","state":state,"wait":wait(id, "a", held),"why":"ended"}),
                );
            }
        },
        |session| {
            let mut last = session.stream.cursor();
            let row = |id: &str, held: Option<&str>| (id.to_owned(), held.map(str::to_owned));
            for (expected, news) in [
                (vec![row("one", None), row("two", None)], true),
                (vec![row("two", None), row("one", Some("stop"))], true),
                (vec![row("two", None), row("one", Some("stop"))], false),
                (vec![row("two", None)], true),
                (vec![row("two", None)], false),
            ] {
                session.receive().unwrap();
                assert_eq!(listed(session), Some(expected));
                assert_eq!(session.stream.cursor() != last, news);
                last = session.stream.cursor();
            }
        },
    );
}

#[test]
fn only_a_wait_of_the_named_thread_can_be_ended() {
    let known = [wait("one", "a", None)];
    scripted_from(
        json!([{"thread":"a"},{"thread":"b"}]),
        waits(&known),
        &[],
        |peer| {
            for _ in 0..2 {
                assert_eq!(request(peer), WATCH_WAITS);
                send(peer, waits(&known));
            }
            for reply in [
                json!({"reply":"error","code":"working","message":"Other work is using this session."}),
                json!({"reply":"error","code":"no-wait","message":"There is no wait one."}),
                json!({"reply":"ok"}),
            ] {
                assert_eq!(request(peer), WATCH_WAITS);
                send(peer, waits(&known));
                assert_eq!(request(peer), Local::EndWait { wait: "one".into() });
                send(peer, reply);
            }
        },
        |session| {
            for (thread, id) in [("b", "one"), ("a", "two")] {
                assert_eq!(end(session, thread, id), error(WAIT_ENDED));
            }
            assert_eq!(end(session, "a", "one"), error("Other work is using this session."));
            assert_eq!(end(session, "a", "one"), error(WAIT_ENDED));
            assert_eq!(end(session, "a", "one"), Reply::Ok {});
        },
    );
}

#[test]
fn a_thread_names_the_one_that_gave_it_work_and_each_change_of_the_task_is_told_once() {
    let child = |independent: bool| {
        json!({"thread":"child","parent":{"thread":"parent","turn":1,"group":"g","task":"d",
            "access":"parent","independent":independent}})
    };
    scripted_from(
        json!([child(false), {"thread":"parent"}]),
        waits(&[]),
        &[],
        |peer| {
            for event in [
                task("working", "Reading"),
                task("working", "Reading"),
                task("working", "Writing"),
                task("done", "Writing"),
                json!({"event":"thread-changes","threads":[child(true)],"removed":["parent"]}),
                task("working", "Reading"),
            ] {
                send(peer, event);
            }
        },
        |session| {
            let link = |session: &Session<'_>| {
                let snapshot = session.stream.snapshot();
                let thread = snapshot.threads.iter().find(|thread| thread.id == "child").unwrap();
                let parent = thread.delegation.as_ref().unwrap();
                (parent.thread.clone(), parent.independent)
            };
            assert_eq!(link(session), ("parent".into(), false));
            for news in [true, false, true, true, true, false] {
                let before = session.stream.cursor();
                session.receive().unwrap();
                assert_eq!(session.stream.cursor() != before, news);
            }
            assert_eq!(link(session), ("parent".into(), true));
            assert!(session.delegation.tasks.is_empty());
        },
    );
}

fn page(tasks: &[Value]) -> Value {
    json!({"reply":"tasks","thread":"parent","tasks":tasks,"before":9})
}

fn row(state: &str, activity: &str) -> Value {
    task(state, activity)["task"].clone()
}

fn asked(peer: &mut std::os::unix::net::UnixStream, before: Option<u64>) {
    let expected = Local::Tasks {
        thread: "parent".into(),
        before,
        watch: true,
    };
    assert_eq!(request(peer), expected);
}

fn read(session: &mut Session<'_>, before: Option<TaskPage>) -> Vec<wire::Task> {
    let asked = Request::Tasks {
        thread: "parent".into(),
        before,
    };
    let reply = session.dispatch(asked).unwrap();
    let Reply::Tasks {
        cursor, tasks, before, ..
    } = reply
    else {
        panic!("expected tasks, received {reply:?}")
    };
    assert_eq!(cursor, session.stream.cursor());
    assert_eq!(before, Some(TaskPage(9)));
    tasks
}

#[test]
fn a_task_list_watches_its_thread_and_a_refusal_goes_to_the_one_who_asked() {
    scripted_from(
        json!([{"thread":"parent"}]),
        waits(&[]),
        &[],
        |peer| {
            for before in [None, Some(7)] {
                asked(peer, before);
                send(peer, page(&[row("working", "Reading")]));
            }
            asked(peer, None);
            send(
                peer,
                json!({"reply":"error","code":"storage-error","message":"Try again."}),
            );
            assert_eq!(
                request(peer),
                Local::Seen {
                    thread: "parent".into()
                }
            );
            send(peer, json!({"reply":"ok"}));
        },
        |session| {
            for before in [None, Some(TaskPage(7))] {
                assert_eq!(read(session, before)[0].activity.as_deref(), Some("Reading"));
            }
            for (thread, message) in [("parent", "Try again."), ("gone", NO_THREAD)] {
                let refused = session.dispatch(Request::Tasks {
                    thread: thread.into(),
                    before: None,
                });
                assert_eq!(refused.unwrap(), error(message));
            }
            let seen = Request::Seen {
                thread: "parent".into(),
            };
            assert_eq!(session.dispatch(seen).unwrap(), Reply::Ok {});
        },
    );
}

#[test]
fn a_task_that_returns_to_what_was_last_told_is_told_again_after_a_list_said_otherwise() {
    scripted_from(
        json!([{"thread":"parent","working":true}]),
        waits(&[]),
        &["parent"],
        |peer| {
            send(peer, task("working", "Reading"));
            asked(peer, None);
            send(peer, page(&[row("working", "Writing")]));
            send(peer, task("working", "Reading"));
        },
        |session| {
            session.receive().unwrap();
            read(session, None);
            let before = session.stream.cursor();
            session.receive().unwrap();
            assert!(session.stream.cursor().follows(&before));
        },
    );
}

proptest! {
    #[test]
    fn a_fresh_list_and_its_changes_leave_the_same_waits(
        before in prop::collection::btree_map(0..6u8, any::<bool>(), 0..6),
        after in prop::collection::btree_map(0..6u8, any::<bool>(), 0..6),
    ) {
        let rows = |list: &BTreeMap<u8, bool>| -> Vec<_> {
            list.iter().map(|(id, held)| wait(&id.to_string(), "a", held.then_some("stop"))).collect()
        };
        let mut expected: Vec<_> = after
            .iter()
            .map(|(id, held)| (id.to_string(), held.then(|| "stop".to_owned())))
            .collect();
        expected.sort();
        scripted_from(json!([{"thread":"a"}]), waits(&rows(&before)), &[], |peer| {
            assert_eq!(request(peer), WATCH_WAITS);
            send(peer, waits(&rows(&after)));
        }, |session| {
            let start = session.stream.cursor();
            assert!(matches!(list(session), Reply::Waits { .. }));
            let mut found = listed(session).unwrap();
            found.sort();
            assert_eq!(found, expected);
            assert_eq!(session.stream.cursor() == start, before == after);
        });
    }
}
