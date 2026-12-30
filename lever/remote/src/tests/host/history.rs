// SPDX-License-Identifier: MIT

use super::{client::Socket, person::connect, *};
use crowbar_ipc::frames::{DEFAULT_MAX_FRAME, read_frame, write_frame};
use std::{collections::BTreeSet, os::unix::net::UnixStream};

pub(super) fn reply(request: &Value) -> Value {
    match request["op"].as_str().unwrap() {
        "fork-thread" => json!({"reply":"forked","key":request["key"],"thread":"new",
            "origin":{"thread":request["thread"],"point":request["point"],"before":true}}),
        "finish-thread" => json!({"reply":"thread-finished","thread":"t","turns":request["turns"],"finished":true}),
        _ if request["retry"]["repeat"] == true => json!({"reply":"sent","thread":"t","turn":2}),
        _ => json!({"reply":"error","code":"may-repeat","message":"Work may happen twice."}),
    }
}

fn threads(socket: &mut Socket) -> (Value, Vec<String>) {
    let Frame::Event {
        event: Event::Threads { threads, removed },
        ..
    } = socket.read()
    else {
        panic!("expected threads")
    };
    (serde_json::to_value(threads).unwrap(), removed)
}

fn row(id: &str, more: Value) -> Value {
    let mut row = json!({"thread":id,"project":"p","cwd":"/project","title":"Library","turns":1});
    row.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
    row
}

fn with_history(phone: &Phone) -> Socket {
    let offer = json!({"versions":["v1"],"scopes":["lever:read"],"features":["details","history"]});
    assert_eq!(phone.negotiate(offer)["features"], json!(["details", "history"]));
    phone.subscribe(None)
}

#[test]
fn thread_actions_reach_lever_as_asked_and_their_changes_reach_every_device() {
    let host = start();
    let mut live = with_history(&host.phone);
    let mut old = host.reader.subscribe(None);
    let (_, view) = live.snapshot();
    assert_eq!(
        view["threads"][0]["history"],
        json!({"turns":0,"closing":false,"fork_of":null})
    );
    assert!(old.snapshot().1["threads"][0].get("history").is_none());
    let mut changed = |row: Value| {
        host.person
            .event(json!({"event":"thread-changes","threads":[row],"removed":[]}));
        let (seen, _) = threads(&mut old);
        assert!(seen[0].get("history").is_none() && seen[0].get("details").is_none());
        threads(&mut live).0[0].clone()
    };
    let act = |body: Value| {
        host.reader.refused(body.clone(), 403);
        host.phone.lever(body)
    };

    assert_eq!(act(json!({"type":"regenerate_title","thread":"t"}))["type"], "ok");
    assert_eq!(
        host.person.action("regenerate-title"),
        json!({"op":"regenerate-title","thread":"t"})
    );
    assert_eq!(changed(row("t", json!({"titling":true})))["details"]["titling"], true);

    let finish = json!({"type":"finish","thread":"t","turns":1,"finished":true});
    assert_eq!(act(finish)["type"], "ok");
    assert_eq!(
        host.person.action("finish-thread"),
        json!({"op":"finish-thread","thread":"t","turns":1,"finished":true})
    );
    assert_eq!(changed(row("t", json!({"finished":true})))["details"]["finished"], true);

    let fork = json!({"type":"fork","thread":"t","key":"k","turn":"2","part":{"type":"message"},"before":true});
    assert_eq!(act(fork), json!({"type":"forked","thread":"new","left_copy":false}));
    let point = json!({"turn":2,"message":"message"});
    assert_eq!(
        host.person.action("fork-thread"),
        json!({"op":"fork-thread","thread":"t","key":"k","point":point,"before":true})
    );
    let seen = changed(row("new", json!({"fork":{"thread":"t","point":point,"before":true}})));
    assert_eq!(seen["history"]["fork_of"], json!({"thread":"t","turn":"2"}));

    for repeat in [false, true] {
        let sent = act(json!({"type":"retry","thread":"t","turn":"1","repeat":repeat}));
        let expected = if repeat {
            json!({"type":"sent","thread":"t"})
        } else {
            json!({"type":"confirm_retry","ask":"Work may happen twice."})
        };
        assert_eq!(sent, expected);
        let asked = host.person.action("send");
        let said: BTreeSet<_> = asked
            .as_object()
            .unwrap()
            .iter()
            .filter(|(_, value)| !value.is_null() && **value != json!("") && **value != json!([]))
            .map(|(name, _)| name.as_str())
            .collect();
        assert_eq!(said, BTreeSet::from(["op", "retry", "thread"]));
        assert_eq!(asked["retry"]["turn"], 1);
        assert_eq!(asked["retry"]["repeat"].as_bool().unwrap_or_default(), repeat);
    }

    let closing = json!({"closing":{"revision":"1","end":"delete"}});
    assert_eq!(changed(row("t", closing))["history"]["closing"], true);
    host.person.quiet();
}

fn held(listener: &UnixListener, op: &str) -> UnixStream {
    let mut peer = connect(listener);
    assert_eq!(read_frame::<Value>(&mut peer, DEFAULT_MAX_FRAME).unwrap()["op"], op);
    peer
}

#[test]
fn a_held_search_and_delete_leave_stop_and_the_stream_free() {
    let host = start();
    let mut live = with_history(&host.phone);
    let (before, _) = live.snapshot();
    let delete = json!({"type":"delete","thread":"t"});
    host.reader.refused(delete.clone(), 403);
    let (reader, phone) = (&host.reader, &host.phone);
    std::thread::scope(|scope| {
        let found = scope.spawn(|| reader.lever(json!({"type":"search","text":"draw","project":null,"cursor":null})));
        let mut search = held(&host.listener, "search-history");
        let gone = scope.spawn(|| phone.lever(delete));
        let mut deletion = held(&host.listener, "delete");
        assert_eq!(
            reader.lever(json!({"type":"threads","archived":false}))["threads"][0]["id"],
            "t"
        );
        assert_eq!(
            phone.lever(json!({"type":"stop","thread":"t","turn":"1"}))["type"],
            "ok"
        );
        host.person.action("stop");
        host.person
            .event(json!({"event":"text","thread":"t","turn":1,"text":"Later"}));
        assert!(matches!(live.read(), Frame::Event { event: Event::AnswerDelta { text, .. }, .. } if text == "Later"));
        assert!(!found.is_finished() && !gone.is_finished());
        write_frame(
            &mut search,
            &json!({"reply":"history-results","request":1,"page":{"matches":[],"next":null}}),
        )
        .unwrap();
        assert_eq!(found.join().unwrap()["matches"], json!([]));
        host.person
            .event(json!({"event":"thread-changes","threads":[],"removed":["t"]}));
        write_frame(&mut deletion, &json!({"reply":"deleted","thread":"t"})).unwrap();
        assert_eq!(
            gone.join().unwrap(),
            json!({"type":"deleted","thread":"t","warning":null})
        );
    });
    let (rows, removed) = threads(&mut live);
    assert_eq!(rows, json!([]));
    assert_eq!(removed, ["t"]);
    let (after, view) = host.phone.subscribe(None).snapshot();
    assert!(after.is_after(&before) == Some(true));
    assert_eq!(view["turns"], json!([]));
    assert_eq!(view["threads"].as_array().unwrap().len(), 1);
    host.person.quiet();
}
