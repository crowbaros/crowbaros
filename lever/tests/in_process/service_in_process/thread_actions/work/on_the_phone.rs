use super::asking::{WORKSPACE, assign, by_person, parent_on, parent_reports, receipt, request};
use super::copies::copying;
use super::*;
use crate::common::four_kind_crowbar::write_four_kind_crowbar;

const PHONE: u64 = 9;

impl Working {
    fn phone_status(&mut self) -> Value {
        let pair = &mut self.pair;
        let status = json!({"op":"remote-status"});
        pair.service
            .handle_request(PHONE, true, false, &status, &mut pair.log)
            .reply
            .unwrap()
    }

    fn raises(&mut self, name: &str, arguments: Value) -> Value {
        let pair = &mut self.pair;
        let call = tool(pair, "main", name, arguments);
        let outcome = pair
            .service
            .handle_request_from(TOOL, false, true, Some(pair.peer), &call, &mut pair.log);
        assert!(outcome.reply.is_none(), "{name}: {:?}", outcome.reply);
        let mut events = outcome.broadcasts;
        let deadline = Instant::now() + LIMIT;
        loop {
            if let Some(card) = events.into_iter().find(|event| event.message["event"] == "request") {
                return card.message;
            }
            assert!(Instant::now() < deadline, "{name}: missing card");
            std::thread::sleep(Duration::from_millis(1));
            let effects = pair.service.on_wake(&mut pair.log);
            if let Some(reply) = effects.replies.into_iter().find(|reply| reply.peer_id == TOOL) {
                panic!("{name}: {}", reply.message);
            }
            events = effects.broadcasts;
        }
    }
}

#[test]
fn a_phone_is_asked_what_it_can_show_in_full_and_sees_every_other_question_wait_on_the_desktop() {
    let mut working = parent_on(HarnessKind::Codex, WORKSPACE);
    let parent = working.parent.clone();
    let target = working.pair.target.clone();
    std::fs::write(working.pair.project.join("text"), "original").unwrap();
    let given = working.raises("delegate", request("first", &[copying(&json!({}))]));
    assert_eq!(working.pair.answer(&given, "once")["reply"], "ok");
    let given = receipt(&working.pair.next());
    let child = given["tasks"][0]["child"].as_str().unwrap().to_owned();
    working.opens(&child, 1, MODEL);
    let task = working.text("SELECT id FROM tasks WHERE child_thread=?1", &child);
    let project = working.text("SELECT project_id FROM threads WHERE id=?1", &parent);
    let pair = &mut working.pair;
    pair.harness.require_bridge_confirmation();
    pair.selected(HarnessEvent::AccessChanged {
        source: None,
        thread_id: target.clone(),
        session_id: Some("chapter".into()),
        mode: WORKSPACE.into(),
        configured: WORKSPACE.into(),
    });
    let folder = pair._dir.0.clone();
    let crowbar = folder.join("crowbar");
    write_four_kind_crowbar(&crowbar, &folder.join("described"), &folder.join("called"));
    pair.service.set_crowbar_bin_for_test(crowbar);
    pair.fulcrum
        .set_snapshot(json!({"reply":"snapshot","workspace":4,"active":null,"locked":false,
        "displays":[{"name":"DP-1","width":1280,"height":960,"x":0,"y":0,"scale":120}],
        "windows":[{"id":"0x2","thread":child,"app_id":"foot","title":"Tests","workspace":0,"display":"DP-1"}]}));
    let saved = by_person(
        pair,
        &json!({"op":"update-project","project":project,"scripts":[{"id":"check","name":"Check","command":"true"}]}),
    );
    let provider = json!({"id":"local","kind":"openai-images","name":"Local pictures",
        "base_url":"http://127.0.0.1:9","default_model":"paint"});
    let image = json!({"image_generation":{"mode":"provider","provider":"local"}});
    for change in [
        json!({"op":"add-provider","provider":provider}),
        json!({"op":"set-capabilities","capabilities":image}),
    ] {
        let reply = by_person(pair, &change);
        assert_ne!(reply["reply"], "error", "{reply}");
    }
    let launch = |workspace: &str| {
        json!({"project":project,"workspace":{"type":workspace},"instance":"fake","model":MODEL,
            "mode":WORKSPACE,"message":"Read the draft."})
    };
    let ask = |working: &mut Working, name: &str, arguments: Value, on_phone: bool| {
        let card = working.raises(name, arguments);
        let mut status = working.phone_status();
        let shown = if on_phone {
            let [prompt] = status["prompts"][&parent].as_array().unwrap().as_slice() else {
                panic!("{name}: {status}")
            };
            for field in ["request", "title", "detail", "answers", "secret"] {
                assert_eq!(prompt[field], card[field], "{name}: {field}");
            }
            assert!(status["desktop"].is_null(), "{name}: {status}");
            status["prompts"].take()
        } else {
            assert_eq!(status["prompts"], json!({}), "{name}");
            status["desktop"].take()
        };
        assert!(!shown.is_null(), "{name}");
        let answer = if card["secret"].is_null() {
            json!({"op":"answer","thread":parent,"request":card["request"],"answer":"no"})
        } else {
            json!({"op":"answer-secret","thread":parent,"request":card["request"],"values":null})
        };
        assert_eq!(by_person(&mut working.pair, &answer)["reply"], "ok", "{name}");
        let status = working.phone_status();
        assert_eq!(status["prompts"], json!({}), "{name}");
        assert!(status["desktop"].is_null(), "{name}: {status}");
        working.pair.next();
    };
    let ran = json!({"project":project,"script_id":"check","expected_revision":saved["revision"]});
    let visit = json!({"task":task,"action":"visit","window":"0x2","workspace":4});
    for (name, arguments, on_phone) in [
        (
            "send_thread",
            json!({"thread_id":target,"message":"Check the draft.","delivery":"queue"}),
            true,
        ),
        ("stop_thread", json!({"thread_id":target}), true),
        ("launch_thread", launch("root"), true),
        ("launch_thread", launch("copy"), true),
        ("update_project", json!({"project":project,"pinned":true}), true),
        (
            "update_project",
            json!({"project":project,"expected_revision":saved["revision"],"scripts":[]}),
            false,
        ),
        ("list_threads", json!({"search":"draft"}), true),
        ("generate_image", json!({"prompt":"A pear"}), true),
        (
            "set_wait",
            json!({"on":"time","in_minutes":30,"note":"Read the report."}),
            true,
        ),
        ("end_wait", json!({"wait":"w-1"}), true),
        ("cancel_task", json!({"task":task}), true),
        ("make_project", json!({"name":"Pears"}), false),
        (
            "request_secret",
            json!({"label":"Sign in","reason":"Read the report","clientRequestId":"one"}),
            true,
        ),
        ("request_thread", json!({"reason":"Compare the drafts"}), false),
        ("keep_note", json!({"kind":"fact","text":"Fold twice."}), false),
        ("delegate", request("second", &[assign("claude")]), false),
        ("task_workspace", visit, false),
        ("appearance_set", json!({"theme":"dark"}), false),
    ] {
        ask(&mut working, name, arguments, on_phone);
    }
    working.done(&child, 1);
    ask(&mut working, "remove_task_copies", json!({"task":task}), true);
    parent_reports(&mut working, HarnessKind::Codex, "workspace-write+automatic");
    ask(&mut working, "run_project_script", ran, true);
}
