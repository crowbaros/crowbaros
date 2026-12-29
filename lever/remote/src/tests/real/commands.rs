// SPDX-License-Identifier: MIT

use super::*;
use wire::{Row, State, Turn};

fn background(turn: &Turn) -> Vec<String> {
    let rows = turn.rows.iter();
    rows.filter_map(|row| match row {
        Row::Work { work, .. } if work.background => Some(work.id.clone()),
        _ => None,
    })
    .collect()
}

#[test]
#[ignore = "needs CROWBAR_LEVER and CROWBAR_STUB_HARNESS"]
fn real_lever_takes_back_one_message_and_stops_one_command_while_the_turn_works_on() {
    let real = RealLever::start(|dir| {
        let job =
            |name: &str| json!({"kind":"spawn","pid_file":dir.join(name),"detach":true,"command":"exec sleep 60"});
        let run = |update: &str, status: &str| {
            json!({"kind":"unknown","update":{"sessionUpdate":update,"toolCallId":"run",
                "kind":"execute","title":"Start two jobs","status":status}})
        };
        json!({
            "modes": true,
            "models": [{"id":"m","name":"Model"}],
            "turns": [
                {"match":"Leave","steps":[
                    {"kind":"unknown","update":{"sessionUpdate":"available_commands_update","availableCommands":[
                        {"name":"review","description":"Review the changes","input":{"hint":"branch"}}
                    ]}},
                    run("tool_call", "in_progress"), job("one"), job("two"), run("tool_call_update", "completed"),
                    {"kind":"text","text":"Left both."}
                ]},
                {"match":"Work","steps":[
                    {"kind":"text","text":"Working. "},
                    {"kind":"await_file","path":dir.join("go")},
                    {"kind":"text","text":"All done."}
                ]},
                {"match":"","steps":[{"kind":"text","text":"Next."}]}
            ]
        })
    });
    let offer = json!({"versions":["v1"],"scopes":["lever:read","lever:operate"],"features":["commands"]});
    assert_eq!(real.phone.negotiate(offer)["features"], json!(["commands"]));
    let mut view = real.watch();
    let id = real.send("Leave two jobs");
    let turn = |snapshot: &wire::Snapshot, message: &str| {
        let mut turns = snapshot.turns.iter().filter(|turn| turn.thread == id);
        turns.find(|turn| turn.message == message).cloned()
    };
    let jobs =
        |snapshot: &wire::Snapshot| turn(snapshot, "Leave two jobs").map_or_else(Vec::new, |turn| background(&turn));
    view.until(|snapshot| turn(snapshot, "Leave two jobs").filter(|turn| turn.state == State::Done));
    let left = view.until(|snapshot| Some(jobs(snapshot)).filter(|jobs| jobs.len() == 2));

    let listed = real.phone.lever(json!({"type":"commands","thread":id}));
    let mut commands = listed["commands"].as_array().unwrap().iter();
    assert!(
        commands.any(|command| command["name"] == "review" && command["hint"] == "branch"),
        "{listed}"
    );

    let ask = |body: Value| {
        let mut body = body;
        body["thread"] = json!(id);
        real.phone.lever(body)
    };
    let send = |text: &str| {
        let target = json!({"type":"thread","thread":id});
        real.phone.lever(json!({"type":"send","target":target,"text":text}))
    };
    assert_eq!(send("Work on")["type"], "sent");
    view.until(|snapshot| turn(snapshot, "Work on").filter(|turn| !turn.answer.is_empty()));
    for text in ["Never mind", "Then this"] {
        assert_eq!(send(text)["state"], "queued");
    }
    let working = |view: &mut View, queued: usize, background: usize| {
        view.until(|snapshot| {
            let found = turn(snapshot, "Work on").filter(|turn| turn.queued.len() == queued)?;
            (jobs(snapshot).len() == background).then_some((found, jobs(snapshot)))
        })
    };
    let (waiting, _) = working(&mut view, 2, 2);
    let unqueue = json!({"type":"unqueue","queued":waiting.queued[0].id});
    assert_eq!(ask(unqueue.clone())["type"], "ok");
    let (after, _) = working(&mut view, 1, 2);
    assert_eq!(
        (after.queued[0].text.as_str(), after.state),
        ("Then this", State::Running)
    );
    assert_eq!(
        ask(unqueue),
        json!({"type":"error","message":"That message no longer waits."})
    );

    let stop = json!({"type":"stop_command","work":left[0]});
    assert_eq!(ask(stop.clone())["type"], "ok");
    let (after, kept) = working(&mut view, 1, 1);
    assert_eq!((after.state, &kept[..]), (State::Running, &left[1..]));
    assert_eq!(ask(stop)["type"], "error");

    fs::write(real.dir().join("go"), "").unwrap();
    let ended = |view: &mut View, message: &str| {
        view.until(|snapshot| turn(snapshot, message).filter(|turn| turn.state != State::Running))
    };
    let last = ended(&mut view, "Then this");
    assert_eq!((last.state, last.answer.as_str()), (State::Done, "Next."));
    assert_eq!(jobs(&view.snapshot), kept);
    assert_eq!(ask(json!({"type":"stop_command","work":kept[0]}))["type"], "ok");
    view.until(|snapshot| jobs(snapshot).is_empty().then_some(()));
}
