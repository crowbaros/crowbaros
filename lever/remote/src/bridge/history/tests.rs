// SPDX-License-Identifier: MIT

use super::*;
use crate::bridge::{
    ClientRequest,
    tests::{request, scripted, send},
    wire::Request,
};
use crowbar_ipc::frames::{LARGE_MAX_FRAME, VERSION_1, read_frame, state_version, write_frame};
use serde_json::{Value, json};
use std::{os::unix::net::UnixListener, thread};

fn side(answer: Option<Value>, asks: impl FnOnce(&Side) -> io::Result<Reply>) -> (Vec<Value>, Reply) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("person");
    let listener = UnixListener::bind(&path).unwrap();
    thread::scope(|scope| {
        let lever = scope.spawn(|| {
            let (mut peer, _) = listener.accept().unwrap();
            peer.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            state_version(&mut peer, VERSION_1, LARGE_MAX_FRAME).unwrap();
            let mut asked = vec![read_frame::<Value>(&mut peer, LARGE_MAX_FRAME).unwrap()];
            if let Some(answer) = answer {
                write_frame(&mut peer, &answer).unwrap();
            }
            while let Ok(more) = read_frame::<Value>(&mut peer, LARGE_MAX_FRAME) {
                asked.push(more);
            }
            listener.set_nonblocking(true).unwrap();
            assert!(listener.accept().is_err());
            asked
        });
        let reply = asks(&Side::new(
            &path,
            Instant::now() + ANSWER_MARGIN + Duration::from_millis(300),
        ));
        (lever.join().unwrap(), reply.unwrap())
    })
}

fn message(reply: &Reply) -> &str {
    let Reply::Error { message } = reply else {
        panic!("{reply:?}")
    };
    message
}

#[test]
fn a_delete_is_asked_once_and_only_its_own_thread_counts_as_deleted() {
    let ask = |answer| side(answer, |side| delete(side, "t".into()));
    let (asked, reply) = ask(Some(
        json!({"reply":"deleted","thread":"t","warning":"A session may remain."}),
    ));
    assert_eq!(asked, [json!({"op":"delete","thread":"t"})]);
    assert_eq!(
        reply,
        Reply::Deleted {
            thread: "t".into(),
            warning: Some("A session may remain.".into())
        }
    );
    let (asked, reply) = ask(None);
    assert_eq!(asked, [json!({"op":"delete","thread":"t"})]);
    assert_eq!(message(&reply), "Lever is still deleting this thread.");
    for (answer, expected) in [
        (
            json!({"reply":"closing","thread":"t","revision":"1","end":"delete"}),
            "Waiting on desktop",
        ),
        (
            json!({"reply":"error","code":"working","message":"Stop this thread."}),
            "Stop this thread.",
        ),
        (
            json!({"reply":"error","code":"confirm-archive-delete","message":"Review the archive here."}),
            "Review the archive here.",
        ),
        (
            json!({"reply":"deleted","thread":"other"}),
            "Lever could not complete this request.",
        ),
    ] {
        assert_eq!(message(&ask(Some(answer)).1), expected);
    }
}

#[test]
fn a_delete_that_lever_never_received_is_not_called_running() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("person");
    let listener = UnixListener::bind(&path).unwrap();
    thread::scope(|scope| {
        let lever = scope.spawn(|| {
            let (mut peer, _) = listener.accept().unwrap();
            peer.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            thread::sleep(Duration::from_millis(500));
            let _ = state_version(&mut peer, VERSION_1, LARGE_MAX_FRAME);
            while let Ok(frame) = read_frame::<Value>(&mut peer, LARGE_MAX_FRAME) {
                assert_ne!(frame["op"], "delete");
            }
        });
        let deadline = Instant::now() + ANSWER_MARGIN + Duration::from_millis(200);
        let reply = delete(&Side::new(&path, deadline), "t".into()).unwrap();
        assert_eq!(message(&reply), "Lever did not take the request. Try again.");
        lever.join().unwrap();
    });
}

#[test]
fn a_search_page_keeps_its_place_and_a_missing_page_can_be_asked_for_again() {
    let ask = |answer| {
        side(answer, |side| {
            let cursor = SearchCursor {
                record: crate::bridge::wire::SortKey(41),
                part: 3,
            };
            search(side, "draw".into(), Some("p".into()), Some(cursor))
        })
    };
    let (asked, reply) = ask(Some(json!({"reply":"history-results","request":1,"page":{
        "matches":[
            {"link":{"thread":"t","project":"p","point":{"turn":2,"message":"message"},"position":{"offset":4,"text":"draw"}},"excerpt":"Now draw"},
            {"link":{"thread":"t","project":"p","point":{"turn":2,"message":"reply"},"position":{"offset":0,"text":"Draw"}},"excerpt":"Drawing"},
            {"link":{"thread":"t","project":"p","point":{"turn":2,"message":{"steer":1}},"position":{"offset":0,"text":"Draw"}},"excerpt":"Draw more"}
        ],"next":{"record":40,"part":1}}})));
    assert_eq!(asked[0]["cursor"], json!({"record":41,"part":3}));
    assert_eq!(asked[0]["text"], "draw");
    assert_eq!(asked[0]["project"], "p");
    assert_eq!(
        serde_json::to_value(reply).unwrap(),
        json!({"type":"search_results","matches":[
            {"thread":"t","project":"p","turn":"2","part":{"type":"message"},"offset":4,"excerpt":"Now draw"},
            {"thread":"t","project":"p","turn":"2","part":{"type":"reply"},"offset":0,"excerpt":"Drawing"},
            {"thread":"t","project":"p","turn":"2","part":{"type":"steer","index":1},"offset":0,"excerpt":"Draw more"}
        ],"next":{"record":"40","part":1}})
    );
    for answer in [Some(json!({"reply":"history-results","request":1,"page":null})), None] {
        assert_eq!(message(&ask(answer).1), "Could not search. Try again.");
    }
}

#[test]
fn a_fork_says_when_it_left_the_copy_its_source_works_in() {
    let fork = |thread: &str, part| Request::Fork {
        thread: thread.into(),
        key: "k".into(),
        turn: TurnId(2),
        part,
        before: false,
    };
    let forked = |copy: Value| {
        json!({"reply":"forked","key":"k","thread":"new",
            "origin":{"thread":"s","point":{"turn":2,"message":"reply"},"copy":copy}})
    };
    scripted(
        |peer| {
            for (thread, message, copy) in [
                ("copy", json!("reply"), Value::Null),
                ("copy", json!("message"), json!("chosen")),
                ("a", json!({"steer":3}), Value::Null),
                ("b", json!("reply"), Value::Null),
            ] {
                assert_eq!(
                    serde_json::to_value(request(peer)).unwrap(),
                    json!({"op":"fork-thread","thread":thread,"key":"k","point":{"turn":2,"message":message}})
                );
                if thread == "b" {
                    let moved = json!({"thread":"b","copy_id":"c","copy_path":"/copy","copy_source":"/project"});
                    send(peer, json!({"event":"thread-changes","threads":[moved],"removed":[]}));
                }
                send(peer, forked(copy));
            }
        },
        |session| {
            for (thread, part, left) in [
                ("copy", MessagePart::Reply {}, true),
                ("copy", MessagePart::Message {}, false),
                ("a", MessagePart::Steer { index: 3 }, false),
                ("b", MessagePart::Reply {}, true),
            ] {
                let reply = session.dispatch(fork(thread, part)).unwrap();
                assert_eq!(
                    reply,
                    Reply::Forked {
                        thread: "new".into(),
                        left_copy: left
                    }
                );
            }
        },
    );
}

#[test]
fn finishing_names_the_turns_the_person_saw_and_reports_a_stale_count() {
    scripted(
        |peer| {
            assert!(matches!(request(peer), ClientRequest::Archive { .. }));
            send(
                peer,
                json!({"reply":"closing","thread":"a","revision":"1","end":"archive"}),
            );
            for turns in [3, 4] {
                assert_eq!(
                    request(peer),
                    ClientRequest::FinishThread {
                        thread: "a".into(),
                        turns,
                        finished: true
                    }
                );
                send(
                    peer,
                    if turns == 3 {
                        json!({"reply":"thread-refused","thread":"a","code":"refused","message":"This thread changed."})
                    } else {
                        json!({"reply":"thread-finished","thread":"a","turns":4,"finished":true})
                    },
                );
            }
        },
        |session| {
            let archive = Request::Archive {
                thread: "a".into(),
                archived: true,
            };
            assert_eq!(message(&session.dispatch(archive).unwrap()), "Waiting on desktop");
            let mut finish = |turns| {
                session
                    .dispatch(Request::Finish {
                        thread: "a".into(),
                        turns,
                        finished: true,
                    })
                    .unwrap()
            };
            assert_eq!(message(&finish(3)), "This thread changed.");
            assert_eq!(finish(4), Reply::Ok {});
        },
    );
}
