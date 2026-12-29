// SPDX-License-Identifier: MIT

use super::*;
use wire::{DesktopWait, Prompt};

#[test]
#[ignore = "needs CROWBAR_LEVER and CROWBAR_STUB_HARNESS"]
fn real_lever_asks_the_phone_what_it_can_answer_and_leaves_the_rest_waiting_on_the_desktop() {
    let real = RealLever::start(|_| {
        json!({
            "modes": true,
            "models": [{"id":"m","name":"Model"}],
            "turns": [{"steps":[
                {"kind":"mcp_call","id":"s","tool":"list_threads","reply":"{mcp_result}",
                    "send_meta_session":true,"arguments":{"search":"draft"}},
                {"kind":"mcp_call","id":"r","tool":"request_thread","reply":"{mcp_result}",
                    "arguments":{"reason":"Compare the drafts"}}
            ]}]
        })
    });
    let mut desktop = real.desktop();
    let mut view = real.watch();
    let id = real.send("Compare the drafts");
    let waits = |snapshot: &wire::Snapshot| {
        let thread = snapshot.threads.iter().find(|thread| thread.id == id)?;
        Some((thread.pending.clone(), thread.desktop_waiting.clone()))
    };
    let answer = |prompt: &Value| {
        let answer = json!({"type":"answer","thread":id,"prompt":prompt,"answer":"once","responses":{}});
        real.phone.lever(answer)
    };
    let search = view.until(|snapshot| match waits(snapshot)? {
        (pending, desktop) if desktop.is_empty() => pending.into_iter().next(),
        _ => None,
    });
    let Prompt::Permission { id: search, title, .. } = search else {
        panic!("{search:?}")
    };
    assert_eq!(title, "Search across projects?");
    assert_eq!(answer(&json!(search))["type"], "ok");
    view.until(|snapshot| (waits(snapshot)? == (vec![], vec![DesktopWait::WindowShare])).then_some(()));
    let opened = desktop.ask(&json!({"op":"resume","thread":id}));
    let asked = opened["turns"][0]["requests"]
        .as_array()
        .unwrap()
        .iter()
        .find(|request| request["kind"] == "request_thread")
        .unwrap_or_else(|| panic!("{opened}"));
    assert_eq!(answer(&asked["request"])["message"], "This question is unavailable.");
    let decline = json!({"op":"answer","thread":id,"request":asked["request"],"answer":"no"});
    assert_eq!(desktop.ask(&decline)["reply"], "ok");
    view.until(|snapshot| (waits(snapshot)? == (vec![], vec![])).then_some(()));
}
