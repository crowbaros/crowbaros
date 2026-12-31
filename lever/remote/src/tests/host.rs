// SPDX-License-Identifier: MIT

mod attachments;
pub(crate) mod client;
mod commands;
mod delegation;
mod details;
mod diffs;
mod history;
pub(crate) mod person;
mod projects;
mod refusals;

use super::*;
use client::{Phone, now};
use crowbar_protocol::remote::{Cursor, Frame, lever::Event};
use person::{PNG, Person};
use std::{net::SocketAddr, os::unix::net::UnixListener, path::PathBuf, time::Duration};

pub(crate) const TIMEOUT: Duration = Duration::from_secs(30);

struct Host {
    _server: server::Server,
    person: Person,
    phone: Phone,
    reader: Phone,
    listener: UnixListener,
    dir: TempDir,
}

/// Serve the Lever at `person` with its private state in `dir`, and offer one pairing for each set of scopes.
pub(crate) fn serve<const N: usize>(
    dir: &TempDir,
    person: PathBuf,
    offers: [Scopes; N],
) -> (server::Server, SocketAddr, [PairingGrant; N]) {
    let mut auth = open(dir);
    let grants = offers.map(|scopes| auth.pair(scopes, now()).unwrap());
    let tcp = server::bind(0).unwrap();
    let address = tcp.local_addr().unwrap();
    assert_eq!(address.ip(), Ipv4Addr::LOCALHOST);
    let stream = stream::Stream::new().unwrap();
    let feed = stream.feed();
    let bridge = bridge::start(person, stream).unwrap();
    let server = server::serve(tcp, server::Authority::start(auth).unwrap(), bridge, feed).unwrap();
    (server, address, grants)
}

fn start() -> Host {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("person");
    let listener = UnixListener::bind(&path).unwrap();
    let (server, address, [grant, read]) = serve(&dir, path, [Scopes::PAIRING, Scopes::READ_ONLY]);
    let person = Person::accept(&listener, "Initial");
    let phone = Phone::pair(address, grant);
    let reader = Phone::pair(address, read);
    phone.subscribe(None).snapshot();
    Host {
        _server: server,
        person,
        phone,
        reader,
        listener,
        dir,
    }
}

#[test]
fn two_devices_share_desktop_activity_and_replay_exactly_the_missing_events() {
    let host = start();
    let mut first = host.phone.subscribe(None);
    let mut second = host.reader.subscribe(None);
    let (start, view) = first.snapshot();
    assert_eq!(second.snapshot(), (start.clone(), view.clone()));
    assert_eq!(view["projects"][0]["id"], "p");
    let thread = &view["threads"][0];
    assert_eq!(thread["project"], "p");
    assert_eq!(thread["working"], true);
    assert_eq!(thread["desktop_waiting"], json!(["root_ask", "window_share"]));
    assert_eq!(thread["pending"].as_array().unwrap().len(), 2);
    assert_eq!(view["turns"][0]["rows"][0]["type"], "work");
    assert_eq!(view["turns"][0]["rows"][1]["type"], "subagent");
    drop(second);
    for text in ["B", "C"] {
        host.person
            .event(json!({"event":"text","thread":"t","turn":1,"text":text}));
    }
    let mut cursor = start.clone();
    let mut reconnected = host.reader.subscribe(Some(start));
    for expected in ["B", "C"] {
        let frame = first.read();
        assert_eq!(frame, reconnected.read());
        let Frame::Event {
            cursor: next,
            event: Event::AnswerDelta { text, .. },
        } = frame
        else {
            panic!()
        };
        assert_eq!(text, expected);
        assert!(next.follows(&cursor));
        cursor = next;
    }
    for (action, unread) in [("seen", false), ("mark_unread", true), ("desktop", false)] {
        if action == "desktop" {
            host.person
                .event(json!({"event":"thread-updated","thread":"t","unread":false}));
        } else {
            assert_eq!(host.phone.lever(json!({"type":action,"thread":"t"}))["type"], "ok");
            host.person.action(&action.replace('_', "-"));
        }
        let frame = first.read();
        assert_eq!(frame, reconnected.read());
        let Frame::Event {
            cursor: next,
            event: Event::Threads { threads, .. },
        } = frame
        else {
            panic!()
        };
        assert_eq!(threads[0].unread, unread);
        assert!(next.follows(&cursor));
        cursor = next;
    }
    let (end, view) = host.phone.subscribe(None).snapshot();
    assert_eq!(end, cursor);
    assert_eq!(view["turns"][0]["answer"], "ABC");
    assert_eq!(view["threads"][0]["unread"], false);
}

#[test]
fn a_session_receives_only_the_features_it_negotiated() {
    let host = start();
    let threads = json!({"type":"threads","archived":false});
    let (before, view) = host.phone.subscribe(None).snapshot();
    assert!(view["threads"][0].get("details").is_none());
    let offer = json!({"versions":["v1"],"scopes":["lever:read"],"features":["details","later"]});
    assert_eq!(host.phone.negotiate(offer)["features"], json!(["details"]));
    let mut old = host.reader.subscribe(None);
    let mut new = host.phone.subscribe(None);
    let (start, view) = new.snapshot();
    assert_eq!(start, before);
    let details = json!({"finished":false,"titling":false,"last_turn":null,"harness":null,"mark":null,
        "switches":{},"suggestion":null});
    assert_eq!(view["threads"][0]["details"], details);
    assert_eq!(host.phone.lever(threads.clone())["threads"][0]["details"], details);
    let (same, view) = old.snapshot();
    assert_eq!(same, start);
    assert!(view["threads"][0].get("details").is_none());
    assert!(
        host.reader.lever(threads.clone())["threads"][0]
            .get("details")
            .is_none()
    );
    host.person
        .event(json!({"event":"thread-updated","thread":"t","titling":true}));
    let read = |socket: &mut client::Socket| {
        let Frame::Event {
            cursor,
            event: Event::Threads { threads, .. },
        } = socket.read()
        else {
            panic!()
        };
        assert!(cursor.follows(&start));
        threads[0].details.as_ref().map(|details| details.titling)
    };
    assert_eq!(read(&mut new), Some(true));
    assert_eq!(read(&mut old), None);
    let plain = host.phone.negotiate(json!({"versions":["v1"],"scopes":["lever:read"]}));
    assert!(plain.get("features").is_none());
    assert!(host.phone.lever(threads)["threads"][0].get("details").is_none());
}

#[test]
fn a_lost_mutation_reply_is_never_retried_after_lever_restarts() {
    let host = start();
    let mut ws = host.phone.subscribe(None);
    let (before, _) = ws.snapshot();
    host.phone.refused(
        json!({"type":"send","target":{"type":"thread","thread":"t"},"text":"lose reply"}),
        503,
    );
    host.person.action("send");
    let next = Person::accept(&host.listener, "Restored");
    let (after, view) = ws.snapshot();
    assert_eq!(after.is_after(&before), None);
    assert_eq!(view["threads"][0]["title"], "Restored");
    assert_eq!(host.reader.subscribe(Some(before)).snapshot(), (after, view));
    host.phone.lever(json!({"type":"seen","thread":"t"}));
    next.action("seen");
    next.quiet();
}

#[test]
fn the_authenticated_read_path_expands_only_records_in_the_thread() {
    let host = start();
    let (_, snapshot) = host.reader.subscribe(None).snapshot();
    host.reader
        .unauthenticated(json!({"type":"read_image","thread":"t","image":"1:sent:img-a"}));
    let read = |body| host.reader.lever(body);
    assert_eq!(
        read(json!({"type":"threads","archived":true}))["threads"][0]["id"],
        "old"
    );
    assert_eq!(
        read(json!({"type":"threads","archived":false}))["threads"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let text = read(json!({"type":"read_text","thread":"t","turn":"1","source":{"type":"work","id":"a"},"offset":5}));
    assert_eq!(text["text"], "é");
    assert_eq!(text["next_offset"], 7);
    let changes = read(json!({"type":"turn_changes","thread":"t","turn":"1"}));
    assert_eq!(changes["files"][0]["path"], "file.txt");
    assert_eq!(changes["summary"]["with_others"], 1);
    let turns = read(json!({"type":"turns","thread":"t"}));
    assert_eq!(turns["turns"], snapshot["turns"]);
    let ids = turns["turns"][0]["images"].as_array().unwrap();
    assert_eq!(ids.len(), 2);
    for id in ids {
        let image = read(json!({"type":"read_image","thread":"t","image":id}));
        assert_eq!(image["mime_type"], "image/png");
        assert_eq!(image["data_base64"], PNG);
    }
    for id in ["1:sent:../../secret", "1:sent:img-other", "1:generated:img-a"] {
        assert_eq!(
            read(json!({"type":"read_image","thread":"t","image":id}))["type"],
            "error"
        );
    }
    assert_eq!(
        read(json!({"type":"read_image","thread":"old","image":ids[0]}))["type"],
        "error"
    );
    host.person.quiet();
}

#[test]
fn only_authorized_person_operations_reach_lever_and_private_answers_stay_out_of_history() {
    let host = start();
    host.phone.subscribe(None).snapshot();
    let phone = &host.phone;
    let new = json!({"type":"send","text":"Start","target":{
        "type":"new","project":"p","instance":"h","model":"m","effort":"high","mode":"ask"}});
    host.reader.refused(new.clone(), 403);
    assert_eq!(phone.lever(new)["thread"], "new");
    let send = host.person.action("send");
    assert_eq!(send["project"], "p");
    assert_eq!(send["cwd"], "/project");
    assert_eq!(send["instance"], "h");
    assert_eq!(send["effort"], "high");
    assert_eq!(send["model"], "m");
    let reply = phone.lever(json!({"type":"send","target":{"type":"thread","thread":"t"},"text":"Steer"}));
    assert_eq!(reply["state"], "steering");
    assert_eq!(host.person.action("send")["thread"], "t");
    for request in [
        json!({"type":"stop","turn":"1"}),
        json!({"type":"set_model","instance":"h","model":"m"}),
        json!({"type":"set_effort","effort":"high"}),
        json!({"type":"set_mode","mode":"ask"}),
        json!({"type":"rename","title":"Renamed"}),
        json!({"type":"archive","archived":true}),
        json!({"type":"answer","prompt":"allow","answer":"once","responses":{}}),
    ] {
        let mut body = request;
        body["thread"] = json!("t");
        let op = body["type"].as_str().unwrap().replace('_', "-");
        host.reader.refused(body.clone(), 403);
        assert_eq!(phone.lever(body)["type"], "ok");
        assert_eq!(host.person.action(&op)["thread"], "t");
    }
    for kind in ["answer_share", "root_ask", "grant_window", "answer_closing"] {
        phone.refused(json!({"type":kind,"thread":"t"}), 400);
    }
    for prompt in ["private", "root", "window"] {
        let answer = json!({"type":"answer","thread":"t","prompt":prompt,"answer":"once","responses":{}});
        assert_eq!(phone.lever(answer)["type"], "error");
    }
    let private = json!({"type":"answer_secret","thread":"t","prompt":"private",
        "answer":{"type":"provide","values":{"code":"test-private-value"}}});
    host.reader.refused(private.clone(), 403);
    assert_eq!(phone.lever(private)["type"], "ok");
    assert_eq!(
        host.person.action("answer-secret")["values"]["code"],
        "test-private-value"
    );
    assert!(
        !host
            .reader
            .subscribe(None)
            .snapshot()
            .1
            .to_string()
            .contains("test-private-value")
    );
    assert!(
        !fs::read_to_string(host.dir.path().join("remote/auth.json"))
            .unwrap()
            .contains("test-private-value")
    );
    host.person.quiet();
}

#[test]
fn an_evicted_socket_cursor_resyncs_to_the_latest_answer() {
    let host = start();
    let (initial, _) = host.reader.subscribe(None).snapshot();
    let mut first = host.phone.subscribe(Some(initial.clone()));
    let mut last = initial.clone();
    for _ in 0..=stream::EVENTS {
        host.person
            .event(json!({"event":"text","thread":"t","turn":1,"text":"x"}));
        let Frame::Event { cursor, .. } = first.read() else {
            panic!("unexpected gap")
        };
        assert!(cursor.follows(&last));
        last = cursor;
    }
    let (end, snapshot) = host.reader.subscribe(Some(initial)).snapshot();
    assert_eq!(end, last);
    assert_eq!(
        snapshot["turns"][0]["answer"],
        format!("A{}", "x".repeat(stream::EVENTS + 1))
    );
}

#[test]
fn manual_settings_must_use_a_valid_local_port_and_https_origin() {
    let dir = TempDir::new().unwrap();
    let home = dir.path();
    let config = crowbar_fs::config::person_config_dir(home);
    fs::create_dir_all(&config).unwrap();
    for invalid in [
        json!({"port":0, "origin":ORIGIN}),
        json!({"port":12345,"origin":"http://example.org"}),
        json!({"port":12345,"origin":ORIGIN,"bind":"0.0.0.0"}),
    ] {
        fs::write(config.join("remote.json"), invalid.to_string()).unwrap();
        assert!(run(home).is_err());
    }
    assert!(!crowbar_fs::config::person_state_dir(home).join("remote").exists());
}

#[test]
fn a_slow_model_list_does_not_hold_stop_or_interrupt_the_stream() {
    let host = start();
    let mut live = host.phone.subscribe(None);
    let (before, _) = live.snapshot();
    std::thread::scope(|scope| {
        let reader = host.reader;
        let pending = scope.spawn(move || reader.lever(json!({"type":"choices","project":"p"})));
        let models = person::hold_models(&host.listener);
        let stop = host.phone.lever(json!({"type":"stop","thread":"t","turn":"1"}));
        assert_eq!(stop["type"], "ok");
        assert_eq!(host.person.action("stop")["thread"], "t");
        host.person
            .event(json!({"event":"text","thread":"t","turn":1,"text":"Later"}));
        let Frame::Event {
            cursor,
            event: Event::AnswerDelta { text, .. },
        } = live.read()
        else {
            panic!()
        };
        assert!(cursor.follows(&before));
        assert_eq!(text, "Later");
        person::finish_models(models);
        assert_eq!(
            pending.join().unwrap()["instances"][0]["models"][0]["efforts"][0]["id"],
            "high"
        );
    });
}
