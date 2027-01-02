use super::*;

fn check_transition(target: &str, queued: bool) {
    let dir = TempDir::new();
    let go = dir.0.join("continue");
    let log = dir.0.join("prompts");
    let answer = json!({"steps":[{"kind":"text","text":"Read it."}]});
    let first = if queued {
        json!({"steps":[{"kind":"text","text":"Working."},{"kind":"await_file","path":go}],
            "error":{"code":-32000,"message":"Authentication required"}})
    } else {
        answer.clone()
    };
    let script = |name: &str, modes: bool| {
        write_named_script(
            &dir.0,
            name,
            &json!({
                "modes":modes, "models":[{"id":"writer","name":"Writer"}],"default_model":"writer",
                "turns":[first,answer,answer]
            }),
        )
    };
    let oc = |id: &str| {
        opencode_instance(
            id,
            id,
            &dir.0.join(id),
            &script(&format!("{id}.json"), true),
            Some(&log),
            None,
            json!({}),
        )
    };
    let settings = json!({"version":SETTINGS_VERSION,"instances":[oc("oc-a"),oc("oc-c"),
        acp_instance("acp-b","B",&script("b.json",false),Some(&log))]});
    let (_, lever) = start_with_settings(&dir.0, &settings, &[]);
    let mut peer = handshake(&lever.person);
    wait_for_instances(&mut peer, |r| {
        r["instances"].as_array().is_some_and(|rows| {
            rows.iter().filter(|i| i["state"] == "signed-in").count() == 2
                && rows.iter().any(|i| i["id"] == "acp-b" && i["state"] == "ready")
        })
    });
    let folder = dir.0.join("Book");
    let opened = ask_lever(&mut peer, json!({"op":"open-project","path":folder,"create":true}));
    assert_eq!(opened["reply"], "project-saved", "{opened}");
    let project = &opened["project"];
    let (thread, turn) = send_req(
        &mut peer,
        &json!({"op":"send","project":project,"conversation":project,
        "cwd":folder,"draft_key":"begin","text":"Start","instance":"oc-a",
        "mode":"full-access","expected_mode":"full-access"}),
    );
    if queued {
        read_until(&mut peer, |frame| frame["event"] == "text" && frame["thread"] == thread);
        let waiting = ask_lever(
            &mut peer,
            json!({"op":"send","thread":thread,"conversation":project,
            "draft_key":"waiting","text":"First in line","expected_mode":"full-access"}),
        );
        assert_eq!(waiting["reply"], "queued", "{waiting}");
        std::fs::write(go, "").unwrap();
        let events = turn_events(&mut peer, &thread, turn);
        assert_eq!(events.last().unwrap()["event"], "failed", "{events:?}");
    } else {
        assert_eq!(text_of(&turn_events(&mut peer, &thread, turn)), "Read it.");
    }
    let shown = if target == "acp-b" {
        "full-access"
    } else {
        let pending = set_model_req(&mut peer, &thread, Some("acp-b"), "writer");
        assert_eq!(pending["mode"], "ask-first", "{pending}");
        "ask-first"
    };
    let offer = ask_lever(&mut peer, json!({"op":"models","instance":target,"cwd":folder}));
    assert_eq!(offer["reply"], "models", "{offer}");
    let before = resume(&mut peer, &thread);
    assert_eq!(before["mode"], shown, "{before}");
    let waiting = |r: &Value| r["turns"][0]["queued"].as_array().map_or(0, Vec::len);
    assert_eq!(waiting(&before), usize::from(queued), "{before}");
    let mut message = json!({"op":"send","thread":thread,"conversation":project,"draft_key":"index",
        "text":"Check the index","instance":target,"expected_mode":shown});
    let refused = ask_lever(&mut peer, message.clone());
    assert_eq!(refused["code"], "invalid-mode", "{refused}");
    let after = resume(&mut peer, &thread);
    for field in ["instance", "session_instance", "mode", "model", "pending_move", "moves"] {
        assert_eq!(after[field], before[field], "{field}: {after}");
    }
    assert_eq!(after["turns"].as_array().unwrap().len(), 1, "{after}");
    assert_eq!(waiting(&after), usize::from(queued), "{after}");
    assert_eq!(stub_prompts(&log).len(), 1);

    message["mode"] = json!("ask-first");
    message["expected_mode"] = json!("ask-first");
    let accepted = ask_lever(&mut peer, message.clone());
    assert_eq!(accepted["reply"], if queued { "queued" } else { "sent" }, "{accepted}");
    let last = if queued { 3 } else { 2 };
    for turn in 2..=last {
        assert_eq!(text_of(&turn_events(&mut peer, &thread, turn)), "Read it.");
    }
    let resumed = resume(&mut peer, &thread);
    assert_eq!(resumed["instance"], target, "{resumed}");
    assert_eq!(resumed["mode"], "ask-first", "{resumed}");
    let turns = resumed["turns"].as_array().unwrap();
    assert_eq!(turns.len(), last as usize);
    assert_eq!(turns.last().unwrap()["message"], "Check the index");
    assert!(turns[1..].iter().all(|turn| turn["mode"] == "ask-first"));
    if queued {
        assert_eq!(turns[1]["message"], "First in line");
    }
    let replay = ask_lever(&mut peer, message);
    assert_eq!(replay["reply"], "draft-resolved", "{replay}");
    assert_eq!(stub_prompts(&log).len(), last as usize);
}

#[test]
fn returning_to_the_session_cannot_restore_unseen_access() {
    check_transition("oc-a", false);
}

#[test]
fn returning_to_the_session_cannot_restore_unseen_access_with_messages_waiting() {
    check_transition("oc-a", true);
}

#[test]
fn retargeting_a_pending_move_cannot_restore_unseen_access() {
    check_transition("oc-c", false);
}

#[test]
fn a_move_that_tightens_access_also_needs_the_mode_shown() {
    check_transition("acp-b", false);
}
