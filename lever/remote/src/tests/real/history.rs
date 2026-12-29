// SPDX-License-Identifier: MIT

use super::*;
use wire::State;

fn done(view: &mut View, thread: &str, number: u64) -> wire::Turn {
    view.until(|snapshot| {
        let mut turns = snapshot.turns.iter();
        turns
            .find(|turn| turn.thread == thread && turn.turn.0 == number && turn.state != State::Running)
            .cloned()
    })
}

fn row(view: &mut View, thread: &str, ready: impl Fn(&wire::Thread) -> bool) -> wire::Thread {
    view.until(|snapshot| {
        let mut threads = snapshot.threads.iter();
        threads.find(|row| row.id == thread && ready(row)).cloned()
    })
}

#[test]
#[ignore = "needs CROWBAR_LEVER and CROWBAR_STUB_HARNESS"]
fn real_lever_finds_retries_forks_finishes_retitles_and_deletes_a_thread_for_the_phone() {
    let real = RealLever::start(|dir| {
        json!({
            "modes": true,
            "models": [{"id":"m","name":"Model"}],
            "delete_session": true,
            "delete_delay_ms": 3000,
            "turns": [
                {"match":"title","steps":[{"kind":"text","text":"Attic plans"}]},
                {"match":"Keep going","stall":true,"steps":[]},
                {"match":"Move the plans","when_file":[dir.join("ready"),"yes"],
                 "steps":[{"kind":"text","text":"They are moved."}]},
                {"match":"Move the plans","error":{"code":-32603,"message":"The connection ended."},
                 "steps":[{"kind":"act","id":"a","title":"Move files","status":"completed"}]},
                {"match":"Find the plans","steps":[{"kind":"text","text":"The plans are in the attic."}]}
            ]
        })
    });
    let offer = json!({"versions":["v1"],"scopes":["lever:read","lever:operate"],"features":["details","history"]});
    assert_eq!(real.phone.negotiate(offer)["features"], json!(["details", "history"]));
    let phone = |request: Value| real.phone.lever(request);
    let mut desktop = real.desktop();
    desktop.ask(&json!({"op":"list","watch":true,"archived":true}));
    let mut view = real.watch();

    let id = real.send("Find the plans");
    assert_eq!(done(&mut view, &id, 1).state, State::Done);
    let found = phone(json!({"type":"search","text":"ATTIC","project":null,"cursor":null}));
    assert_eq!(
        found,
        json!({"type":"search_results","next":null,"matches":[
            {"thread":id,"project":null,"turn":"1","part":{"type":"reply"},"offset":21,"excerpt":"The plans are in the attic."}
        ]})
    );

    phone(json!({"type":"send","target":{"type":"thread","thread":id},"text":"Move the plans"}));
    assert_eq!(done(&mut view, &id, 2).state, State::Failed);
    fs::write(real.dir().join("ready"), "yes").unwrap();
    let retry = |repeat: bool| phone(json!({"type":"retry","thread":id,"turn":"2","repeat":repeat}));
    let asked = retry(false);
    assert_eq!(asked["type"], "confirm_retry", "{asked}");
    assert!(asked["ask"].as_str().unwrap().contains("Move files"), "{asked}");
    assert_eq!(retry(true), json!({"type":"sent","thread":id}));
    let again = done(&mut view, &id, 3);
    assert_eq!((again.state, again.answer.as_str()), (State::Done, "They are moved."));
    assert_eq!(again.message, "Move the plans");

    let fork = json!({"type":"fork","thread":id,"key":"k","turn":"1","part":{"type":"reply"},"before":false});
    let forked = phone(fork.clone());
    assert_eq!(forked["left_copy"], false, "{forked}");
    assert_eq!(phone(fork), forked);
    let copy = forked["thread"].as_str().unwrap();
    let history = row(&mut view, copy, |_| true).history.unwrap();
    let source = history.fork_of.unwrap();
    assert_eq!((source.thread.as_str(), source.turn.0), (id.as_str(), 1));

    let turns = row(&mut view, &id, |row| row.history.as_ref().is_some_and(|h| h.turns == 3))
        .history
        .unwrap()
        .turns;
    let finish = |turns: u32| phone(json!({"type":"finish","thread":id,"turns":turns,"finished":true}));
    assert_eq!(finish(turns - 1)["type"], "error");
    assert_eq!(finish(turns)["type"], "ok");
    row(&mut view, &id, |row| row.details.as_ref().is_some_and(|d| d.finished));

    assert_eq!(phone(json!({"type":"regenerate_title","thread":id}))["type"], "ok");
    row(&mut view, &id, |row| row.title == "Attic plans");

    let busy = real.send("Keep going");
    view.until(|snapshot| snapshot.turns.iter().find(|turn| turn.thread == busy).cloned());
    let refused = phone(json!({"type":"delete","thread":busy}));
    assert!(
        refused["message"].as_str().unwrap().starts_with("Stop this thread"),
        "{refused}"
    );
    std::thread::scope(|scope| {
        let deleting = scope.spawn(|| phone(json!({"type":"delete","thread":id})));
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(phone(json!({"type":"stop","thread":busy,"turn":"1"}))["type"], "ok");
        assert_eq!(done(&mut view, &busy, 1).state, State::Stopped);
        assert!(!deleting.is_finished());
        let deleted = deleting.join().unwrap();
        assert_eq!(deleted, json!({"type":"deleted","thread":id,"warning":null}));
    });
    view.until(|snapshot| snapshot.threads.iter().all(|row| row.id != id).then_some(()));
    assert!(view.snapshot.turns.iter().all(|turn| turn.thread != id));
    desktop.event(|event| {
        let mut removed = event["removed"].as_array().into_iter().flatten();
        removed.any(|gone| *gone == json!(id))
    });
    let left = phone(json!({"type":"threads","archived":false}));
    let mut left: Vec<_> = left["threads"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["id"].as_str().unwrap())
        .collect();
    left.sort_unstable();
    let mut expected = [copy, busy.as_str()];
    expected.sort_unstable();
    assert_eq!(left, expected);
}
