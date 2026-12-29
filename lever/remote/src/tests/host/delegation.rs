// SPDX-License-Identifier: MIT

use super::*;
use crowbar_ipc::frames::{DEFAULT_MAX_FRAME, read_frame, write_frame};
use std::os::unix::net::UnixStream;

pub(super) fn task(state: &str) -> Value {
    json!({
        "id":"d","group":"g","turn":1,"position":0,"state":state,"instance":"h","model":"m","access":"parent",
        "child":{"thread":"child","turn":1},"started":1
    })
}

fn follow(host: &Host) -> (client::Socket, client::Socket, Cursor) {
    let offer = json!({"versions":["v1"],"scopes":["lever:read","lever:operate"],"features":["delegation"]});
    assert_eq!(host.phone.negotiate(offer)["features"], json!(["delegation"]));
    let mut new = host.phone.subscribe(None);
    let mut old = host.reader.subscribe(None);
    let (cursor, view) = new.snapshot();
    assert_eq!(view["waits"][0]["id"], "w");
    assert!(view["threads"][0].get("details").is_none());
    let (same, view) = old.snapshot();
    assert_eq!(same, cursor);
    assert!(view.get("waits").is_none());
    (new, old, cursor)
}

fn next(new: &mut client::Socket, old: &mut client::Socket, last: &mut Cursor) -> Event {
    let Frame::Event { cursor, event } = new.read() else {
        panic!("expected an event")
    };
    assert!(cursor.follows(last));
    let nothing = Event::Threads {
        threads: vec![],
        removed: vec![],
    };
    assert_eq!(
        old.read(),
        Frame::Event {
            cursor: cursor.clone(),
            event: nothing
        }
    );
    *last = cursor;
    event
}

#[test]
fn waits_and_tasks_reach_a_device_as_they_change_and_only_an_operator_ends_a_wait() {
    let host = start();
    let (mut new, mut old, mut last) = follow(&host);
    let waits = host.reader.lever(json!({"type":"waits"}));
    assert_eq!(waits["waits"][0]["what"], "At 9:00");
    let end = |thread: &str| json!({"type":"end_wait","thread":thread,"wait":"w"});
    host.reader.refused(end("t"), 403);
    assert_eq!(host.phone.lever(end("old"))["type"], "error");
    host.person.quiet();
    assert_eq!(host.phone.lever(end("t"))["type"], "ok");
    assert_eq!(host.person.action("end-wait")["wait"], "w");
    let Event::Waits { waits, removed } = next(&mut new, &mut old, &mut last) else {
        panic!("expected waits")
    };
    assert!(waits.is_empty());
    assert_eq!(removed, ["w"]);
    assert_eq!(host.reader.lever(json!({"type":"waits"}))["waits"], json!([]));

    let tasks = host.reader.lever(json!({"type":"tasks","thread":"t","before":null}));
    assert_eq!(tasks["tasks"][0]["child"]["thread"], "child");
    for state in ["working", "done"] {
        host.person
            .event(json!({"event":"task","thread":"t","task":task(state)}));
        let Event::Task { thread, task } = next(&mut new, &mut old, &mut last) else {
            panic!("expected a task")
        };
        assert_eq!(thread, "t");
        assert_eq!(serde_json::to_value(task.state).unwrap(), state);
    }
}

#[test]
fn what_waits_on_the_desktop_stays_unanswerable_in_a_delegate() {
    let host = start();
    let (mut new, _old, _) = follow(&host);
    host.person
        .event(json!({"event":"thread-changes","removed":[],"threads":[
            {"thread":"t","project":"p","cwd":"/project","working":true,"waiting":true,
             "parent":{"thread":"old","turn":1,"group":"g","task":"d","access":"parent"}}
        ]}));
    let Frame::Event {
        event: Event::Threads { threads, .. },
        ..
    } = new.read()
    else {
        panic!("expected the thread")
    };
    let delegate = serde_json::to_value(&threads[0]).unwrap();
    assert_eq!(delegate["delegation"]["thread"], "old");
    assert_eq!(delegate["desktop_waiting"], json!(["root_ask", "window_share"]));
    for prompt in ["root", "window", "d"] {
        let answer = json!({"type":"answer","thread":"t","prompt":prompt,"answer":"once","responses":{}});
        assert_eq!(host.phone.lever(answer)["type"], "error");
    }
    for kind in ["answer_root", "answer_share", "recheck", "recover_tasks", "fleet"] {
        host.phone.refused(json!({"type":kind,"thread":"t"}), 400);
    }
    host.person.quiet();
}

fn asked(listener: &UnixListener, op: &str) -> UnixStream {
    let mut peer = person::connect(listener);
    let request = read_frame::<Value>(&mut peer, DEFAULT_MAX_FRAME).unwrap();
    assert_eq!(request, json!({"op":op,"thread":"t"}));
    peer
}

#[test]
fn slow_lookups_leave_stop_available_and_a_busy_host_says_so() {
    let host = start();
    std::thread::scope(|scope| {
        let read = |kind: &'static str| {
            let reader = &host.reader;
            move || reader.lever(json!({"type":kind,"thread":"t"}))
        };
        let evidence = scope.spawn(read("task_evidence"));
        let mut first = asked(&host.listener, "task-evidence");
        let targets = scope.spawn(read("delegate_targets"));
        let mut second = asked(&host.listener, "delegate-targets");
        assert_eq!(
            read("task_evidence")()["message"],
            "Lever is busy with other checks. Try again."
        );
        let stop = host.phone.lever(json!({"type":"stop","thread":"t","turn":"1"}));
        assert_eq!(stop["type"], "ok");
        assert_eq!(host.person.action("stop")["thread"], "t");
        write_frame(&mut first, &json!({"reply":"task-evidence","thread":"t"})).unwrap();
        write_frame(
            &mut second,
            &json!({"reply":"delegate-targets","thread":"t","parent_mode":"ask",
                "capacity":{"limit":3,"active":1,"available":2},
                "targets":[{"instance":"h","name":"Demo","status":"not-signed-in","models":[{"id":"m"}]}]}),
        )
        .unwrap();
        assert_eq!(evidence.join().unwrap()["evidence"], Value::Null);
        let targets = targets.join().unwrap();
        assert_eq!(targets["places"], json!({"limit":3,"active":1,"available":2}));
        assert_eq!(targets["targets"][0]["available"], false);
        assert_eq!(targets["targets"][0]["reason"], "sign-in required");
    });
    let missing = json!({"type":"task_evidence","thread":"gone"});
    assert_eq!(host.reader.lever(missing)["message"], "There is no such thread.");
}
