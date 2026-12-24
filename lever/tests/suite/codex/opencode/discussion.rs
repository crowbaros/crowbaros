use super::*;

#[test]
fn codex_and_opencode_relay_an_answer_without_answering_for_the_person() {
    for (access, mode) in [("commands", "read-only+never"), ("parent", "unrestricted")] {
        relay_an_answer(access, mode);
    }
}

fn relay_an_answer(access: &str, mode: &str) {
    let dir = TempDir::new();
    fs::write(dir.0.join("case"), "discussion").unwrap();
    fs::write(
        dir.0.join("discussion"),
        json!({
            "key":"draft","purpose":"Review the draft","report":"group","messages":true,
            "assignments":[
                {"instance":"fixture","model":"fixture","effort":"high","brief":"Check the draft.","purpose":"Draft","access":access},
                {"instance":"work","model":MODEL,"effort":"high","brief":"Count the examples.","purpose":"Examples","access":"files-only"}
            ]
        })
        .to_string(),
    )
    .unwrap();
    let (mut lever, mut peer, parent) = setup(&dir.0);
    peer.set_read_timeout(Some(std::time::Duration::from_secs(16))).unwrap();
    let (_, n) = send(&mut peer, Some(&parent), "Discuss the draft");
    let events = turn_events(&mut peer, &parent, n);
    let history = call(&mut peer, json!({"op":"tasks","thread":parent}));
    assert_eq!(
        text_of(&events),
        "The collaborators are checking the draft.",
        "{events:?} {history} {}",
        calls(&dir.0)
    );
    let tasks = &history["tasks"];
    let child = tasks[0]["child"]["thread"].as_str().unwrap();
    let other = tasks[1]["child"]["thread"].as_str().unwrap();
    let group = &tasks[0]["group"];
    let mut drawer = handshake(&lever.surface);
    wait_until("the child’s protected question", || {
        resume(&mut drawer, child)["turns"][0]["requests"][0]["state"] == "waiting"
    });
    let record = resume(&mut drawer, child);
    let req = &record["turns"][0]["requests"][0];
    assert_eq!(req["questions"][0]["prompt"], "Which draft may I quote?");
    assert_eq!(record["mode"], mode);
    let tasks = call(&mut peer, json!({"op":"tasks","thread":parent}))["tasks"].clone();
    assert_eq!(tasks[0]["waiting"], true, "{tasks}");
    let messages = &tasks[0]["discussion"]["messages"];
    assert_eq!(messages.as_array().unwrap().len(), 4, "{messages}");
    for (idx, (from, to, kind)) in [
        (child, Some(parent.as_str()), "question"),
        (parent.as_str(), Some(child), "answer"),
        (child, Some(other), "message"),
        (other, None, "message"),
    ]
    .into_iter()
    .enumerate()
    {
        let message = &messages[idx];
        assert_eq!(message["sender"]["thread"], from);
        assert_eq!(message["to"], json!(to));
        assert_eq!(message["kind"], kind);
        assert_eq!(message["origin"], json!({"thread":child,"turn":1}));
        if idx != 0 {
            assert_eq!(message["reply_to"], messages[idx - 1]["id"]);
        }
    }
    let beside = call(&mut drawer, json!({"op":"review-parent","thread":child}));
    assert_eq!(
        beside["parent"]["turns"][n as usize - 1]["tasks"][0]["discussion"]["messages"],
        *messages,
        "{beside}"
    );
    assert!(!beside.to_string().contains("Which draft may I quote?"));
    let answer = |thread: &str| json!({"op":"answer","thread":thread,"request":req["request"],"answer":"reply","responses":{"draft":"choice-1"}});
    assert_eq!(call(&mut drawer, answer(&parent))["code"], "no-request");
    assert_eq!(call(&mut drawer, answer(child))["reply"], "ok");
    let returned = turn_events(&mut peer, &parent, n + 1);
    assert_eq!(text_of(&returned), "answered", "{returned:?}");
    let report = &resume(&mut peer, &parent)["turns"][n as usize];
    let prompt = report["message"].as_str().unwrap();
    assert!(
        prompt.contains("Checked the published draft.") && prompt.contains("Two recovery examples checked."),
        "{prompt}"
    );
    assert!(!prompt.contains("Which draft") && !prompt.contains("Which section"));
    drop(drawer);
    drop(peer);
    lever.kill_and_wait();
    let lever = start_with_instances(&dir.0, vec![instance(&dir.0)]);
    let mut person = handshake(&lever.person);
    let reopened = call(&mut person, json!({"op":"tasks","thread":parent}));
    assert_eq!(reopened["tasks"][0]["discussion"]["messages"], *messages);
    let query = send_calls(
        &dir.0,
        &mut person,
        &parent,
        json!([{"name":"task_messages","arguments":{"group":group}}]),
    );
    let result = tool_results(&mut person, &parent, query);
    let page = &result["replies"][0];
    assert_eq!(page["open"], false, "{page}");
    assert_eq!(page["messages"], *messages);
}
