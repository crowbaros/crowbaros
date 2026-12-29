// SPDX-License-Identifier: MIT

use super::*;
use crowbar_protocol::remote::lever::Row;

fn work(id: &str, state: &str) -> Value {
    json!({"act":id,"title":id,"state":state,"detail":""})
}

fn turn(queued: Value, acts: Value, child: &str) -> Value {
    json!({"turn":1,"state":"working","message":"Inspect","answer":"A","queued":queued,"acts":acts,
        "subagents":[{"subagent":"s","state":"working","acts":[work("inner", child)]}]})
}

fn background(event: Event) -> (usize, Vec<(String, bool)>) {
    let Event::Turn { turn } = event else {
        panic!("expected a turn, got {event:?}")
    };
    assert_eq!(serde_json::to_value(turn.state).unwrap(), "running");
    let mut found = Vec::new();
    for row in turn.rows {
        match row {
            Row::Work { work, .. } => found.push((work.id, work.background)),
            Row::Subagent { items, .. } => {
                for item in items {
                    if let crowbar_protocol::remote::lever::SubagentItem::Work { work } = item {
                        found.push((work.id, work.background));
                    }
                }
            }
            Row::Steer { .. } | Row::Thought { .. } | Row::Compaction { .. } => {}
        }
    }
    (turn.queued.len(), found)
}

fn next(socket: &mut client::Socket) -> (Cursor, Event) {
    let Frame::Event { cursor, event } = socket.read() else {
        panic!("expected an event")
    };
    (cursor, event)
}

#[test]
fn taking_back_a_message_or_stopping_one_command_leaves_the_turn_and_its_other_work_running() {
    let host = start();
    let offer = json!({"versions":["v1"],"scopes":["lever:operate"],"features":["commands"]});
    assert_eq!(host.phone.negotiate(offer)["features"], json!(["commands"]));
    let mut new = host.phone.subscribe(None);
    let mut old = host.reader.subscribe(None);
    assert_eq!(new.snapshot().0, old.snapshot().0);
    let waiting =
        json!([{"queued":"q1","text":"Later","state":"queued"},{"queued":"q2","text":"Last","state":"queued"}]);
    let left = json!([{"queued":"q2","text":"Last","state":"queued"}]);
    let both = json!([
        work("one", "background"),
        work("two", "background"),
        work("three", "working")
    ]);
    let one = json!([
        work("one", "stopped"),
        work("two", "background"),
        work("three", "working")
    ]);
    let mut show = |turn: Value, event: Value, running: bool| {
        host.person.set_turn(turn);
        host.person.event(event);
        let (cursor, event) = next(&mut new);
        let (same, plain) = next(&mut old);
        assert_eq!(same, cursor);
        let (queued, seen) = background(event);
        let expected: Vec<_> = [("one", running), ("two", true), ("three", false), ("inner", true)]
            .map(|(id, on)| (id.to_owned(), on))
            .into();
        assert_eq!(seen, expected);
        assert!(background(plain).1.iter().all(|(_, on)| !on));
        queued
    };
    let event = |kind: &str, body: Value| {
        let mut event = body;
        event["event"] = json!(kind);
        event["thread"] = json!("t");
        event["turn"] = json!(1);
        event
    };

    let started = event("act", work("one", "background"));
    assert_eq!(show(turn(waiting, both.clone(), "background"), started, true), 2);

    let unqueue = json!({"type":"unqueue","thread":"t","queued":"q1"});
    assert_eq!(host.phone.lever(unqueue)["type"], "ok");
    assert_eq!(host.person.action("unqueue")["queued"], "q1");
    let removed = event("queued", json!({"queued":"q1","text":"Later","state":"removed"}));
    assert_eq!(show(turn(left.clone(), both, "background"), removed, true), 1);

    let stop = json!({"type":"stop_command","thread":"t","work":"one"});
    assert_eq!(host.phone.lever(stop)["type"], "ok");
    assert_eq!(host.person.action("stop-command")["act"], "one");
    let stopped = event("act", work("one", "stopped"));
    assert_eq!(show(turn(left, one, "background"), stopped, false), 1);
    host.person.quiet();
}

#[test]
fn a_reader_lists_commands_and_hears_of_a_change_but_cannot_take_work_back() {
    let host = start();
    let offer = json!({"versions":["v1"],"scopes":["lever:read"],"features":["commands"]});
    host.reader.negotiate(offer);
    let commands = host.reader.lever(json!({"type":"commands","thread":"t"}));
    assert_eq!(commands["known"], true);
    assert_eq!(
        commands["commands"],
        json!([
            {"kind":"slash","name":"review","description":"Review the changes","hint":null},
            {"kind":"skill","name":"notes","description":"","hint":null}
        ])
    );
    for (kind, name) in [
        ("unqueue", "queued"),
        ("stop_command", "work"),
        ("withdraw_task", "task"),
        ("stop_group", "group"),
    ] {
        let mut body = json!({"type":kind,"thread":"t"});
        host.phone.refused(body.clone(), 400);
        body[name] = json!("x");
        host.reader.refused(body.clone(), 403);
        assert_eq!(host.phone.lever(body)["type"], "ok");
        let sent = host.person.action(&kind.replace('_', "-"));
        assert_eq!(sent["thread"], "t");
        assert_eq!(sent[if name == "work" { "act" } else { name }], "x");
    }
    host.person.quiet();

    let mut new = host.reader.subscribe(None);
    let mut old = host.phone.subscribe(None);
    assert_eq!(new.snapshot().0, old.snapshot().0);
    host.person
        .event(json!({"event":"commands","thread":"t","commands":[{"name":"review"}]}));
    let (cursor, event) = next(&mut new);
    assert_eq!(event, Event::CommandsChanged { thread: "t".into() });
    let empty = Event::Threads {
        threads: Vec::new(),
        removed: Vec::new(),
    };
    assert_eq!(next(&mut old), (cursor, empty));
}
