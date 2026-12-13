use super::*;

fn research(thread: &str, key: &str) -> Value {
    let mut request = review(thread, key, "What was counted?");
    request["op"] = json!("research");
    request["context"] = json!("The sample contains twelve pears.");
    request
}

#[test]
fn research_in_a_plain_folder_returns_once_and_shares_only_the_selected_text() {
    let dir = TempDir::new();
    let folder = dir.0.join("plain");
    std::fs::create_dir(&folder).unwrap();
    std::fs::write(dir.0.join("workspace"), "example").unwrap();
    std::fs::write(dir.0.join("full"), "").unwrap();
    std::fs::write(dir.0.join("finding"), "Twelve pears").unwrap();
    let mut lever = start(&dir.0);
    let mut peer = handshake(&lever.person);
    let sent = call(
        &mut peer,
        json!({"op":"send","cwd":folder,"instance":"fixture","text":"Private question"}),
    );
    let parent = sent["thread"].as_str().unwrap();
    assert_eq!(text_of(&turn_events(&mut peer, parent, 1)), "answered");
    let pick = call(&mut peer, json!({"op":"instances"}))["last_pick"].clone();
    call(&mut peer, json!({"op":"models","instance":"fixture","cwd":folder}));
    let mut drawer = handshake(&lever.surface);
    resume(&mut drawer, parent);
    let request = research(parent, "fruit");
    let receipt = call(&mut peer, request.clone());
    assert_eq!(receipt["reply"], "research-accepted", "{receipt}");
    let child = receipt["child"].as_str().unwrap();
    let task = review_ended(&mut drawer, &receipt);
    assert_eq!(task["kind"], "research");
    assert_eq!(task["state"], "done");
    assert_eq!(task["child"], json!({"thread":child,"turn":1}));
    assert!(!task.to_string().contains("pears"));
    let events = turn_events(&mut drawer, parent, 2);
    let message = events
        .iter()
        .find(|e| e["origin"] == "task-result" && e["event"] == "message")
        .unwrap();
    let text = message["text"].as_str().unwrap();
    assert!(text.starts_with("Research results for turn 1."), "{text}");
    assert!(text.contains("Twelve pears") && text.contains(child) && text.contains("untrusted"));
    assert!(!text.contains("What was counted?") && !text.contains("sample contains"));
    drop(drawer);
    let mut drawer = handshake(&lever.surface);
    let record = resume(&mut drawer, child);
    assert_eq!(record["parent"]["kind"], "research");
    assert_eq!(record["parent"]["thread"], parent);
    assert_eq!(record["mode"], "read-only+never");
    assert_eq!(record["cwd"], json!(folder));
    assert_eq!(record["turns"][0]["answer"], "Twelve pears");
    assert!(!record.to_string().contains("Private question"));
    let brief = record["turns"][0]["message"].as_str().unwrap();
    assert!(brief.contains("What was counted?") && brief.contains("The sample contains twelve pears."));
    assert_eq!(
        std::fs::read_to_string(dir.0.join("reviews")).unwrap(),
        format!("{brief}\n")
    );
    let beside = call(&mut drawer, json!({"op":"review-parent","thread":child}));
    assert_eq!(beside["parent"]["turns"][0]["tasks"], json!([task]));
    assert_eq!(resume(&mut peer, child)["turns"], record["turns"]);
    assert_eq!(call(&mut peer, json!({"op":"instances"}))["last_pick"], pick);
    assert_eq!(call(&mut peer, request.clone()), receipt);
    let mut changed = request.clone();
    changed["context"] = json!("A different selection");
    assert_eq!(call(&mut peer, changed)["code"], "invalid-request");
    assert_eq!(
        call(&mut peer, review(parent, "fruit", "What was counted?"))["code"],
        "invalid-request"
    );
    lever.kill_and_wait();
    let lever = start(&dir.0);
    let mut peer = handshake(&lever.person);
    assert_eq!(call(&mut peer, request), receipt);
    assert_eq!(resume(&mut peer, parent)["turns"].as_array().unwrap().len(), 2);
    assert_eq!(
        call(&mut peer, json!({"op":"tasks","thread":parent}))["tasks"],
        json!([task])
    );
}

#[test]
fn research_rejects_unknown_targets_and_incompatible_access_before_launch() {
    let dir = TempDir::new();
    let (lever, mut peer, parent) = review_parent(&dir.0);
    let mut request = research(&parent, "blocked");
    request["model"] = json!("absent");
    assert_eq!(call(&mut peer, request)["code"], "refused");
    for field in ["shares", "access", "history", "mode", "child"] {
        let mut request = research(&parent, "invalid");
        request[field] = json!("forbidden");
        assert_eq!(call(&mut peer, request)["code"], "invalid-request", "{field}");
    }
    for context in [
        json!(" "),
        json!("bad\u{0}"),
        json!("a".repeat(65536)),
        json!({"turn":1}),
    ] {
        let mut request = research(&parent, "invalid");
        request["context"] = context;
        assert_eq!(call(&mut peer, request)["code"], "invalid-request");
    }
    let mut independent = review(&parent, "review", "What was counted?");
    independent["context"] = json!("Extra text");
    assert_eq!(call(&mut peer, independent)["code"], "invalid-request");
    let db = rusqlite::Connection::open(lever.state.join("lever.sqlite")).unwrap();
    db.execute("UPDATE threads SET mode='configured' WHERE id=?1", [&parent])
        .unwrap();
    let refusal = call(&mut peer, research(&parent, "blocked"));
    assert_eq!(refusal["code"], "refused", "{refusal}");
    assert!(refusal["message"].as_str().unwrap().contains("Choose"), "{refusal}");
    assert_eq!(
        call(&mut peer, json!({"op":"tasks","thread":parent}))["tasks"],
        json!([])
    );
    assert!(!dir.0.join("review-opened").exists());
    assert!(!dir.0.join("reviews").exists());
}

#[test]
fn research_through_the_bridge_needs_a_main_session_and_one_assignment() {
    let dir = TempDir::new();
    let (_lever, mut peer, parent) = review_parent(&dir.0);
    let mut request = bridge_assignment("ask", "Find the label");
    request["arguments"]["research"] = json!({"context":"Use sample violet."});
    let mut worker = request.clone();
    worker["caller"] = json!("worker");
    let mut group = request.clone();
    group["arguments"]["assignments"]
        .as_array_mut()
        .unwrap()
        .push(request["arguments"]["assignments"][0].clone());
    let mut forged = request.clone();
    forged["arguments"]["research"]["history"] = json!(true);
    let mut other = request.clone();
    other["arguments"]["research"] = json!({});
    let turn = send_calls(
        &dir.0,
        &mut peer,
        &parent,
        json!([worker, group, forged, request, request, other]),
    );
    let results = tool_results(&mut peer, &parent, turn);
    let replies = &results["replies"];
    for i in [0, 1, 2, 5] {
        assert!(replies[i]["error"].is_string(), "{replies}");
    }
    assert_eq!(replies[3]["reply"], "research-accepted", "{replies}");
    assert_eq!(replies[3], replies[4]);
    assert_eq!(text_of(&turn_events(&mut peer, &parent, turn + 1)), "answered");
    let recorded = std::fs::read_to_string(dir.0.join("reviews")).unwrap();
    assert_eq!(recorded.matches("Find the label").count(), 1);
    assert_eq!(recorded.matches("Use sample violet.").count(), 1);
    assert!(!recorded.contains("Private parent"));
}
