// SPDX-License-Identifier: MIT

mod diffs;

mod details;

use super::*;
use crowbar_ipc::frames::{read_frame, state_version, write_frame};
use crowbar_protocol::remote::Features;
use serde_json::{Value, json};
use std::os::unix::net::UnixListener;
use wire::Request;

pub(super) const WATCH_WAITS: ClientRequest = ClientRequest::Waits {
    thread: None,
    watch: true,
};

pub(super) fn request(peer: &mut UnixStream) -> ClientRequest {
    read_frame(peer, LARGE_MAX_FRAME).unwrap()
}

pub(super) fn send(peer: &mut UnixStream, value: Value) {
    write_frame(peer, &value).unwrap();
}

fn status(prompts: Value) -> Value {
    json!({"reply":"remote-status", "roots":[], "shares":[], "prompts":prompts})
}

fn resumed(id: &str, answer: &str) -> Value {
    json!({"reply":"resumed","thread":id,"working":true,"turns":[
        {"turn":1,"message":"Check","state":"working","answer":answer}
    ]})
}

pub(super) fn scripted(lever: impl FnOnce(&mut UnixStream) + Send, client: impl FnOnce(&mut Session<'_>)) {
    let threads = json!([
        {"thread":"idle","unread":true},
        {"thread":"old","archived":true,"turns":20,"subagents":4},
        {"thread":"copy","copy_id":"c","copy_path":"/copy","copy_source":"/project"},
        {"thread":"a","working":true},{"thread":"b","working":true}
    ]);
    scripted_from(threads, json!({"reply":"waits","waits":[]}), &["a", "b"], lever, client);
}

pub(super) fn scripted_from(
    threads: Value,
    waits: Value,
    resumes: &[&str],
    lever: impl FnOnce(&mut UnixStream) + Send,
    client: impl FnOnce(&mut Session<'_>),
) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("person");
    let listener = UnixListener::bind(&path).unwrap();
    thread::scope(|scope| {
        scope.spawn(move || {
            let (mut peer, _) = listener.accept().unwrap();
            peer.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            state_version(&mut peer, VERSION_1, LARGE_MAX_FRAME).unwrap();
            assert_eq!(request(&mut peer), ClientRequest::Projects { watch: true });
            send(&mut peer, json!({"reply":"projects","projects":[]}));
            assert_eq!(
                request(&mut peer),
                ClientRequest::List {
                    watch: true,
                    archived: true
                }
            );
            send(&mut peer, json!({"reply":"list","threads":threads}));
            assert_eq!(request(&mut peer), WATCH_WAITS);
            send(&mut peer, waits);
            assert_eq!(request(&mut peer), ClientRequest::RemoteStatus);
            send(
                &mut peer,
                status(json!({"a":[{"request":"choice","answers":[{"answer":"once"}]}]})),
            );
            for id in resumes {
                assert_eq!(
                    request(&mut peer),
                    ClientRequest::Resume {
                        thread: (*id).to_owned(),
                        conversation: None
                    }
                );
                send(&mut peer, resumed(id, ""));
            }
            lever(&mut peer);
        });
        let mut stream = Stream::new().unwrap();
        let mut session = Session::connect(&path, &mut stream).unwrap();
        session.activate().unwrap();
        client(&mut session);
    });
}

#[test]
fn a_resume_covers_its_own_deltas_once_without_losing_work_in_another_thread_or_opening_idle_threads() {
    scripted(
        |peer| {
            assert!(matches!(request(peer), ClientRequest::Resume {thread,..} if thread == "a"));
            for (thread, text) in [("a", "first"), ("b", "second")] {
                send(peer, json!({"event":"text","thread":thread,"turn":1,"text":text}));
            }
            send(peer, resumed("a", "first"));
        },
        |session| {
            let curs = session.stream.cursor();
            let reply = session
                .dispatch(Request::Turns {
                    thread: "a".into(),
                    before: None,
                })
                .unwrap();
            let wire::Reply::Turns { cursor, turns, .. } = reply else {
                panic!("expected turns")
            };
            assert_eq!(cursor, curs.next().unwrap().next().unwrap());
            assert_eq!(turns[0].answer, "first");
            let snapshot = session.stream.snapshot();
            assert_eq!(snapshot.turns.len(), 2);
            assert_eq!(snapshot.turns.iter().find(|t| t.thread == "a").unwrap().answer, "first");
            assert_eq!(
                snapshot.turns.iter().find(|t| t.thread == "b").unwrap().answer,
                "second"
            );
            assert!(snapshot.threads.iter().any(|t| t.id == "idle" && t.unread));
        },
    );
}

#[test]
fn a_question_answered_elsewhere_disappears_before_a_late_answer_can_be_forwarded() {
    scripted(
        |peer| {
            assert_eq!(request(peer), ClientRequest::RemoteStatus);
            send(peer, status(json!({})));
            assert_eq!(request(peer), ClientRequest::Seen { thread: "a".into() });
            send(peer, json!({"reply":"ok"}));
        },
        |session| {
            assert_eq!(
                session
                    .stream
                    .snapshot()
                    .threads
                    .iter()
                    .find(|t| t.id == "a")
                    .unwrap()
                    .pending
                    .len(),
                1
            );
            let result = session
                .dispatch(Request::Answer {
                    thread: "a".into(),
                    prompt: "choice".into(),
                    answer: "once".into(),
                    responses: BTreeMap::new(),
                })
                .unwrap();
            assert!(matches!(result, wire::Reply::Error { .. }));
            assert!(session.stream.snapshot().threads.iter().all(|t| t.pending.is_empty()));
            assert_eq!(
                session.dispatch(Request::Seen { thread: "a".into() }).unwrap(),
                wire::Reply::Ok {}
            );
        },
    );
}

#[test]
fn a_question_only_the_desktop_can_answer_waits_there_and_goes_when_it_is_answered() {
    let asked = |state: &str| {
        json!({"event":"request","thread":"b","turn":1,"request":"note","kind":"keep_note",
            "title":"Keep this note?","state":state})
    };
    let waiting = || {
        let mut waiting = status(json!({}));
        waiting["desktop"] = json!(["b"]);
        waiting
    };
    scripted(
        |peer| {
            send(peer, asked("waiting"));
            assert_eq!(request(peer), ClientRequest::RemoteStatus);
            send(peer, waiting());
            assert_eq!(request(peer), ClientRequest::RemoteStatus);
            send(peer, waiting());
            send(peer, asked("answered"));
            assert_eq!(request(peer), ClientRequest::RemoteStatus);
            send(peer, status(json!({})));
        },
        |session| {
            let told = |session: &mut Session<'_>| {
                session.next_status = Instant::now() + STATUS_INTERVAL;
                session.receive().unwrap();
                assert!(session.next_status <= Instant::now());
                session.check_status().unwrap();
            };
            let shown = |session: &Session<'_>| {
                let snapshot = session.stream.snapshot();
                let thread = snapshot.threads.iter().find(|thread| thread.id == "b").unwrap();
                assert!(thread.pending.is_empty());
                thread.desktop_waiting.clone()
            };
            told(session);
            assert_eq!(shown(session), [wire::DesktopWait::WindowShare]);
            let answer = Request::Answer {
                thread: "b".into(),
                prompt: "note".into(),
                answer: "once".into(),
                responses: BTreeMap::new(),
            };
            let refused = session.dispatch(answer).unwrap();
            assert_eq!(
                refused,
                wire::Reply::Error {
                    message: "This question is unavailable.".into()
                }
            );
            assert_eq!(shown(session), [wire::DesktopWait::WindowShare]);
            told(session);
            assert_eq!(shown(session), []);
        },
    );
}

#[test]
fn a_remote_message_to_the_thread_does_not_choose_a_goal() {
    scripted(
        |peer| {
            assert!(
                matches!(request(peer),ClientRequest::Send {goal:None,conversation:None,thread:Some(thread),text,..} if thread=="a" && text=="Keep this draft")
            );
            send(peer, json!({"reply":"ok"}));
        },
        |session| {
            let reply = session
                .dispatch(Request::Send {
                    target: wire::Target::Thread { thread: "a".into() },
                    text: "Keep this draft".into(),
                    quotes: vec![],
                    uploads: vec![],
                })
                .unwrap();
            assert_eq!(reply, wire::Reply::Ok {});
        },
    );
}

#[test]
fn an_archive_that_finishes_later_does_not_answer_the_next_request() {
    scripted(
        |peer| {
            assert!(matches!(request(peer), ClientRequest::Archive { .. }));
            send(
                peer,
                json!({"reply":"closing","thread":"a","revision":"1","end":"archive"}),
            );
            assert_eq!(request(peer), ClientRequest::MarkUnread { thread: "b".into() });
            send(peer, json!({"reply":"archived","thread":"a"}));
            send(
                peer,
                json!({"reply":"thread-refused","thread":"b","message":"No turn."}),
            );
        },
        |session| {
            let result = session
                .dispatch(Request::Archive {
                    thread: "a".into(),
                    archived: true,
                })
                .unwrap();
            assert!(matches!(result, wire::Reply::Error { .. }));
            let result = session.dispatch(Request::MarkUnread { thread: "b".into() }).unwrap();
            assert_eq!(
                result,
                wire::Reply::Error {
                    message: "No turn.".into()
                }
            );
        },
    );
}

#[test]
fn a_subagent_from_an_earlier_turn_stays_live_until_its_final_update() {
    scripted(
        |peer| {
            for state in ["working", "done"] {
                assert!(matches!(request(peer), ClientRequest::Resume {thread,..} if thread == "a"));
                send(
                    peer,
                    json!({"reply":"resumed","thread":"a","turns":[
                        {"turn":1,"message":"Check","state":"done","subagents":[{"subagent":"child","state":state}]},
                        {"turn":2,"message":"Continue","state":"working"}
                    ]}),
                );
            }
        },
        |session| {
            session.resume("a").unwrap();
            let before = session.stream.cursor();
            assert!(
                session
                    .stream
                    .snapshot()
                    .turns
                    .iter()
                    .any(|t| t.thread == "a" && t.turn.0 == 1 && stream::live(t))
            );
            session.resume("a").unwrap();
            assert!(
                session
                    .stream
                    .snapshot()
                    .turns
                    .iter()
                    .all(|t| t.thread != "a" || t.turn.0 == 2)
            );
            let (cursor, json) = session.stream.feed().next(Some(&before), Features::ALL).unwrap();
            assert_eq!(cursor, session.stream.cursor());
            let frame: Value = serde_json::from_str(&json).unwrap();
            assert_eq!(frame["event"]["turn"]["rows"][0]["state"], "done");
        },
    );
}

#[test]
fn a_delivered_message_leaves_its_queue_before_the_next_turn_is_shown() {
    scripted(
        |peer| {
            for turns in [
                json!([{"turn":1,"message":"Check","state":"done","queued":[{"queued":"q","text":"Continue","state":"queued"}]}]),
                json!([{"turn":1,"message":"Check","state":"done"},{"turn":2,"message":"Continue","state":"working"}]),
            ] {
                assert!(matches!(request(peer), ClientRequest::Resume {thread,..} if thread == "a"));
                send(peer, json!({"reply":"resumed","thread":"a","turns":turns}));
            }
        },
        |session| {
            session.resume("a").unwrap();
            let before = session.stream.cursor();
            session.resume("a").unwrap();
            let (cursor, json) = session.stream.feed().next(Some(&before), Features::ALL).unwrap();
            let frame: Value = serde_json::from_str(&json).unwrap();
            assert_eq!(frame["event"]["turn"]["turn"], "1");
            assert_eq!(frame["event"]["turn"]["queued"], json!([]));
            let (_, json) = session.stream.feed().next(Some(&cursor), Features::ALL).unwrap();
            let frame: Value = serde_json::from_str(&json).unwrap();
            assert_eq!(frame["event"]["turn"]["turn"], "2");
        },
    );
}

#[test]
fn a_finished_subagent_outside_the_latest_page_gets_its_final_update() {
    scripted(
        |peer| {
            assert!(matches!(request(peer), ClientRequest::Resume {thread,..} if thread == "a"));
            send(
                peer,
                json!({"reply":"resumed","thread":"a","turns":[
                    {"turn":1,"message":"Check","state":"done","subagents":[{"subagent":"child","state":"working"}]},
                    {"turn":66,"message":"End","state":"done"}
                ]}),
            );
            assert!(matches!(request(peer), ClientRequest::Resume {thread,..} if thread == "a"));
            send(
                peer,
                json!({"reply":"resumed","thread":"a","turns":[{"turn":66,"message":"End","state":"done"}],"more":true}),
            );
            assert!(matches!(request(peer), ClientRequest::ReadTurns {thread,before:2} if thread == "a"));
            send(
                peer,
                json!({"event":"text","thread":"b","turn":1,"text":"Still working"}),
            );
            send(
                peer,
                json!({"reply":"turns","thread":"a","turns":[
                    {"turn":1,"message":"Check","state":"done","subagents":[{"subagent":"child","state":"done"}]}
                ]}),
            );
        },
        |session| {
            session.resume("a").unwrap();
            let before = session.stream.cursor();
            let wire::Reply::Turns { cursor, .. } = session
                .dispatch(Request::Turns {
                    thread: "a".into(),
                    before: None,
                })
                .unwrap()
            else {
                panic!("expected turns")
            };
            assert_eq!(cursor, before);
            let snapshot = session.stream.snapshot();
            assert!(snapshot.turns.iter().all(|t| t.thread != "a" || t.turn.0 == 66));
            let feed = session.stream.feed();
            let (delta, json) = feed.next(Some(&cursor), Features::ALL).unwrap();
            let frame: Value = serde_json::from_str(&json).unwrap();
            assert_eq!(
                frame["event"],
                json!({"type":"answer_delta","thread":"b","turn":"1","text":"Still working"})
            );
            let (last, json) = feed.next(Some(&delta), Features::ALL).unwrap();
            assert!(feed.next(Some(&last), Features::ALL).is_none());
            let frame: Value = serde_json::from_str(&json).unwrap();
            assert_eq!(frame["event"]["turn"]["turn"], "1");
            assert_eq!(frame["event"]["turn"]["rows"][0]["state"], "done");
        },
    );
}

#[test]
fn an_unchanged_act_outside_the_latest_page_uses_no_replay_space() {
    scripted(
        |peer| {
            let older =
                json!({"turn":1,"message":"Check","state":"interrupted","acts":[{"act":"a","state":"working"}]});
            let latest = json!({"turn":66,"message":"End","state":"done"});
            assert!(matches!(request(peer), ClientRequest::Resume {thread,..} if thread == "a"));
            send(peer, json!({"reply":"resumed","thread":"a","turns":[older,latest]}));
            assert!(matches!(request(peer), ClientRequest::Resume {thread,..} if thread == "a"));
            send(
                peer,
                json!({"reply":"resumed","thread":"a","turns":[latest],"more":true}),
            );
            assert!(matches!(request(peer), ClientRequest::ReadTurns {thread,before:2} if thread == "a"));
            send(peer, json!({"reply":"turns","thread":"a","turns":[older]}));
        },
        |session| {
            session.resume("a").unwrap();
            let before = session.stream.cursor();
            session.resume("a").unwrap();
            assert_eq!(session.stream.cursor(), before);
            assert!(session.stream.feed().next(Some(&before), Features::ALL).is_none());
        },
    );
}

#[test]
fn fragments_wait_for_one_refresh_but_a_finished_turn_is_immediate() {
    scripted(
        |peer| {
            for _ in 0..2 {
                send(
                    peer,
                    json!({"event":"thought","thread":"a","turn":1,"thought":"h","text":"hi"}),
                );
            }
            send(peer, json!({"event":"done","thread":"a","turn":1}));
        },
        |session| {
            let before = Instant::now();
            session.receive().unwrap();
            let due = session.deferred["a"];
            session.receive().unwrap();
            assert_eq!(session.deferred["a"], due);
            assert_eq!(session.next_refresh(before), None);
            session.receive().unwrap();
            assert_eq!(session.next_refresh(before).as_deref(), Some("a"));
        },
    );
}

#[test]
fn a_thread_deleted_during_an_older_read_leaves_the_other_threads_connected() {
    scripted(
        |peer| {
            assert!(matches!(request(peer), ClientRequest::Resume {thread,..} if thread == "a"));
            send(
                peer,
                json!({"reply":"resumed","thread":"a","turns":[{"turn":66,"message":"End","state":"done"}],"more":true}),
            );
            assert!(matches!(request(peer), ClientRequest::ReadTurns {thread,before:2} if thread == "a"));
            send(peer, json!({"reply":"error","code":"no-thread"}));
            assert_eq!(request(peer), ClientRequest::Seen { thread: "b".into() });
            send(peer, json!({"reply":"ok"}));
        },
        |session| {
            let before = session.stream.cursor();
            session.resume("a").unwrap();
            let snapshot = session.stream.snapshot();
            assert!(snapshot.threads.iter().all(|t| t.id != "a"));
            assert!(snapshot.turns.iter().all(|t| t.thread != "a"));
            let feed = session.stream.feed();
            let (first, _) = feed.next(Some(&before), Features::ALL).unwrap();
            let (last, json) = feed.next(Some(&first), Features::ALL).unwrap();
            assert!(first.follows(&before) && last.follows(&first));
            let frame: Value = serde_json::from_str(&json).unwrap();
            assert_eq!(frame["event"]["removed"], json!(["a"]));
            assert_eq!(
                session.dispatch(Request::Seen { thread: "b".into() }).unwrap(),
                wire::Reply::Ok {}
            );
        },
    );
}
