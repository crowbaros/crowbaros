// SPDX-License-Identifier: MIT

use super::*;
use wire::State;

#[test]
#[ignore = "needs CROWBAR_LEVER and CROWBAR_STUB_HARNESS"]
fn real_lever_streams_a_thread_to_the_phone_and_shares_changes_with_the_desktop() {
    let real = RealLever::start(|dir| {
        json!({
            "modes": true,
            "models": [{"id":"m","name":"Model"}],
            "turns": [{"steps":[
                {"kind":"text","text":"Checking the files. "},
                {"kind":"await_file","path":dir.join("go")},
                {"kind":"text","text":"All done."}
            ]}]
        })
    });
    let mut desktop = real.desktop();
    desktop.ask(&json!({"op":"list","watch":true,"archived":true}));
    let mut view = real.watch();
    let id = real.send("Check the files");

    let turn = |snapshot: &wire::Snapshot| snapshot.turns.iter().find(|turn| turn.thread == id).cloned();
    let running = view.until(|snapshot| turn(snapshot).filter(|turn| !turn.answer.is_empty()));
    assert_eq!(running.state, State::Running);
    assert_eq!(running.message, "Check the files");
    assert_eq!(running.answer.trim_end(), "Checking the files.");
    fs::write(real.dir().join("go"), "").unwrap();
    let ended = view.until(|snapshot| turn(snapshot).filter(|turn| turn.state != State::Running));
    assert_eq!(ended.state, State::Done);
    assert_eq!(ended.answer, "Checking the files. All done.");

    for (request, field, value) in [
        (
            json!({"type":"rename","title":"From the phone"}),
            "title",
            json!("From the phone"),
        ),
        (json!({"type":"archive","archived":true}), "archived", json!(true)),
    ] {
        let mut request = request;
        request["thread"] = json!(id);
        assert_eq!(real.phone.lever(request)["type"], "ok");
        desktop.event(|event| {
            let mut threads = event["threads"].as_array().into_iter().flatten();
            threads.any(|thread| thread["thread"] == id.as_str() && thread[field] == value)
        });
    }
    let thread = |snapshot: &wire::Snapshot| snapshot.threads.iter().find(|thread| thread.id == id).cloned();
    view.until(|snapshot| thread(snapshot).filter(|thread| thread.title == "From the phone" && thread.archived));
    desktop.ask(&json!({"op":"rename","thread":id,"title":"From the desktop"}));
    view.until(|snapshot| thread(snapshot).filter(|thread| thread.title == "From the desktop"));
    desktop.ask(&json!({"op":"archive","thread":id,"archived":false}));
    view.until(|snapshot| thread(snapshot).filter(|thread| !thread.archived));
}
