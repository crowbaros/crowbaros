use super::*;
use crate::common::wait_until;
use std::fs;

fn start_project(peer: &mut UnixStream, folder: &Path, text: &str) -> String {
    fs::create_dir_all(folder).unwrap();
    let opened = call(peer, json!({"op":"open-project","path":folder}));
    assert_eq!(opened["reply"], "project-saved", "{opened}");
    let sent = call(
        peer,
        json!({"op":"send","project":opened["project"],"cwd":folder,"instance":"fixture","text":text}),
    );
    assert_eq!(sent["reply"], "sent", "{sent}");
    let parent = sent["thread"].as_str().unwrap().to_owned();
    turn_events(peer, &parent, 1);
    wait_until("the parent to match its project", || {
        let list = call(peer, json!({"op":"list"}));
        list["threads"]
            .as_array()
            .unwrap()
            .iter()
            .any(|thread| thread["thread"] == parent && thread["project"] == opened["project"])
    });
    read_models(peer, folder);
    parent
}

fn read_models(peer: &mut UnixStream, folder: &Path) {
    call(peer, json!({"op":"instances"}));
    let models = call(peer, json!({"op":"models","instance":"fixture","cwd":folder}));
    assert_eq!(models["reply"], "models", "{models}");
}

fn reviewer(parent: &str, key: &str, child: Option<&str>) -> Value {
    let mut request = limited_task(parent, key, "Check the figures in this edition.");
    request["assignments"][0]["role"] = json!("reviewer");
    if let Some(child) = child {
        request["assignments"][0]["continue_child"] = json!(child);
    } else {
        request["team"] = json!("proof");
    }
    request
}

fn members(peer: &mut UnixStream, parent: &str) -> Vec<Value> {
    let choices = call(peer, json!({"op":"delegate-targets","thread":parent}));
    assert_eq!(choices["reply"], "delegate-targets", "{choices}");
    let saved = &choices["saved"];
    assert!(
        saved["teams"]
            .as_array()
            .is_some_and(|teams| teams.iter().any(|team| team["name"] == "proof")),
        "{choices}"
    );
    saved["members"].as_array().cloned().unwrap_or_default()
}

fn run_review(peer: &mut UnixStream, parent: &str, key: &str, reuse: Option<&str>, next_turn: u64) -> Value {
    resume(peer, parent);
    let receipt = call(peer, reviewer(parent, key, reuse));
    assert_eq!(receipt["reply"], "delegated", "{receipt}");
    let task = task_ended(peer, &receipt);
    assert_eq!(task["state"], "done", "{task}");
    assert_eq!(task["role"]["team"], "proof", "{task}");
    assert_eq!(task["role"]["name"], "reviewer", "{task}");
    assert_eq!(task["role"]["supplied"], true, "{task}");
    turn_events(peer, parent, next_turn);
    receipt["tasks"][0].clone()
}

#[test]
fn a_saved_teammate_keeps_only_its_own_project_and_parent_across_restart() {
    let dir = TempDir::new();
    let book = dir.0.join("Book");
    let (mut lever, mut peer, parent, _) = start_proof(&dir.0);
    fs::write(dir.0.join("finding"), "One pear").unwrap();
    let first = run_review(&mut peer, &parent, "first", None, 2);
    let child = first["child"].as_str().unwrap();
    lever.kill_and_wait();
    let lever = start(&dir.0);
    let mut peer = handshake(&lever.person);
    read_models(&mut peer, &book);
    let saved = members(&mut peer, &parent);
    assert_eq!(saved.len(), 1, "{saved:?}");
    assert_eq!(saved[0]["team"], "proof");
    assert_eq!(saved[0]["role"], "reviewer");
    assert_eq!(saved[0]["task"], first["task"]);
    assert_eq!(saved[0]["child"], child);
    for (field, wrong) in [("role", "researcher"), ("model", "other"), ("effort", "low")] {
        let mut change = reviewer(&parent, "wrong", Some(child));
        change["assignments"][0][field] = json!(wrong);
        let reply = call(&mut peer, change);
        assert_eq!(reply["code"], "refused", "{reply}");
        assert!(
            reply["message"].as_str().unwrap().to_lowercase().contains("fresh"),
            "{reply}"
        );
    }
    let plain = another_assignment(&parent, child, "plain", "Continue without the role");
    assert_eq!(call(&mut peer, plain)["code"], "refused");
    fs::write(dir.0.join("finding"), "Two plums").unwrap();
    let next = run_review(&mut peer, &parent, "next", Some(child), 3);
    assert_eq!(next["child"], child);
    assert_ne!(first["task"], next["task"]);
    let read = |task: &Value| json!({"name":"task_result","arguments":{"task":task["task"]}});
    let n = send_calls(&dir.0, &mut peer, &parent, json!([read(&first), read(&next)]));
    let answers = tool_results(&mut peer, &parent, n);
    for (index, answer) in ["One pear", "Two plums"].iter().enumerate() {
        assert_eq!(answers["replies"][index]["answer"], *answer, "{answers}");
        assert_eq!(answers["replies"][index]["child"]["turn"], index + 1);
    }
    let sibling = start_project(&mut peer, &book, "Another parent");
    assert!(members(&mut peer, &sibling).is_empty());
    assert_eq!(
        call(&mut peer, reviewer(&sibling, "cross", Some(child)))["code"],
        "refused"
    );
    let other = start_project(&mut peer, &dir.0.join("Magazine"), "Review a different project");
    assert!(members(&mut peer, &other).is_empty());
    assert_eq!(
        call(&mut peer, reviewer(&other, "cross", Some(child)))["code"],
        "refused"
    );
    fs::write(dir.0.join("finding"), "Three dates").unwrap();
    let other_task = run_review(&mut peer, &other, "other", None, 2);
    let fresh = run_review(&mut peer, &parent, "fresh", None, n + 1);
    for task in [&other_task, &fresh] {
        let other_child = task["child"].as_str().unwrap();
        assert_ne!(other_child, child);
        let record = resume(&mut peer, other_child);
        assert_eq!(record["turns"].as_array().unwrap().len(), 1);
        let message = record["turns"][0]["message"].as_str().unwrap();
        assert!(!message.contains("One pear") && !message.contains("Two plums"));
    }
    assert_ne!(other_task["child"], fresh["child"]);
    let recent = members(&mut peer, &parent);
    assert_eq!(recent.len(), 1);
    assert_eq!(recent[0]["child"], fresh["child"]);
    let deleted = call(&mut peer, json!({"op":"delete","thread":fresh["child"]}));
    assert_eq!(deleted["reply"], "deleted", "{deleted}");
    let after_delete = members(&mut peer, &parent);
    assert!(
        after_delete.is_empty(),
        "An older reviewer reappeared: {after_delete:?}"
    );
    let request = reviewer(&parent, "gone", Some(fresh["child"].as_str().unwrap()));
    assert_eq!(call(&mut peer, request)["code"], "refused");
    let unchanged = call(
        &mut peer,
        json!({"op":"agent-home","action":"read","path":"global/teams/proof.json"}),
    );
    assert_eq!(unchanged["text"], PROOF);
    drop(lever);
}

const PROOF: &str = r#"{"members":[{"role":"reviewer"}]}"#;

fn start_proof(dir: &Path) -> (RunningLever, UnixStream, String, Value) {
    let book = dir.join("Book");
    fs::create_dir_all(dir.join("lever-home")).unwrap();
    fs::write(dir.join("full"), "").unwrap();
    fs::write(dir.join("workspace"), "example").unwrap();
    let lever = start(dir);
    let mut peer = handshake(&lever.person);
    let saved = call(
        &mut peer,
        json!({"op":"agent-home","action":"edit","path":"global/teams/proof.json",
        "text":PROOF}),
    );
    assert_eq!(saved["result"], "saved", "{saved}");
    let parent = start_project(&mut peer, &book, "Review the book");
    fs::write(dir.join("finding"), "A matching citation").unwrap();
    (lever, peer, parent, saved["revision"].clone())
}

#[test]
fn an_individual_return_keeps_the_original_team_revision_after_an_edit() {
    for personal in [false, true] {
        let dir = TempDir::new();
        let (_lever, mut peer, parent, original) = start_proof(&dir.0);
        let first = run_review(&mut peer, &parent, "first", None, 2);
        let child = first["child"].as_str().unwrap();
        let change = call(
            &mut peer,
            json!({"op":"agent-home","action":"edit","path":"global/teams/proof.json",
            "expected":original,"text":r#"{"members":[{"role":"researcher"}]}"#}),
        );
        assert_eq!(change["result"], "saved", "{change}");
        let role_revision = if personal {
            let saved = call(
                &mut peer,
                json!({"op":"agent-home","action":"edit","path":"global/roles/reviewer.md","text":"Check footnotes."}),
            );
            assert_eq!(saved["result"], "saved", "{saved}");
            saved["revision"].clone()
        } else {
            Value::Null
        };
        let second = run_review(&mut peer, &parent, "second", Some(child), 3);
        let rows = call(&mut peer, json!({"op":"tasks","thread":parent}));
        let rows = rows["tasks"].as_array().unwrap();
        let role = &rows.iter().find(|row| row["id"] == second["task"]).unwrap()["role"];
        assert_eq!(role["team_source"]["selected"], "global/teams/proof.json");
        assert_eq!(role["team_revision"], original, "{role}");
        let initial = &rows.iter().find(|row| row["id"] == first["task"]).unwrap()["role"];
        assert_eq!(initial["team_revision"], original);
        assert!(initial["revision"].is_null());
        assert_eq!(role["revision"], role_revision, "{role}");
    }
}

#[test]
fn a_saved_teammate_reports_the_required_message_profile_after_restart() {
    for messages in [true, false] {
        let dir = TempDir::new();
        let (mut lever, mut peer, parent, _) = start_proof(&dir.0);
        let mut request = reviewer(&parent, "first", None);
        request["messages"] = json!(messages);
        let first = call(&mut peer, request);
        assert_eq!(first["reply"], "delegated", "{first}");
        assert_eq!(task_ended(&mut peer, &first)["state"], "done");
        turn_events(&mut peer, &parent, 2);
        let child = first["tasks"][0]["child"].as_str().unwrap();
        lever.kill_and_wait();
        let lever = start(&dir.0);
        let mut peer = handshake(&lever.person);
        read_models(&mut peer, &dir.0.join("Book"));
        let saved = members(&mut peer, &parent);
        assert_eq!(saved.len(), 1, "{saved:?}");
        assert_eq!(saved[0]["child"], child);
        assert_eq!(saved[0]["messages"], messages, "{saved:?}");
        let member = &saved[0];
        let mut send = json!({"op":"send","thread":parent,"text":"Review once more.",
        "delegate":{"kind":"saved","choice":{"messages":!messages,"members":[{
            "role":member["role"],"target":member["target"],"access":member["access"],"continue_child":child
        }]}}});
        let wrong = call(&mut peer, send.clone());
        assert_eq!(wrong["code"], "refused", "{wrong}");
        send["delegate"]["choice"]["messages"] = member["messages"].clone();
        fs::write(dir.0.join("record-parent"), "").unwrap();
        let sent = call(&mut peer, send);
        assert_eq!(sent["reply"], "sent", "{sent}");
        turn_events(&mut peer, &parent, 3);
        let prompts = crate::codex::side::prompts(&dir.0);
        let mut next = prompts
            .iter()
            .flatten()
            .flat_map(|text| text.lines())
            .find_map(|line| line.strip_prefix("The person chose these assignments for this message: "))
            .map(|data| serde_json::from_str::<Value>(data).unwrap())
            .expect("the requested assignment in the parent’s prompt");
        assert_eq!(next["messages"], messages);
        assert_eq!(next["assignments"][0]["continue_child"], child);
        next["op"] = json!("delegate");
        next["thread"] = json!(parent);
        next["turn"] = sent["turn"].clone();
        next["key"] = json!("next");
        next["assignments"][0]["brief"] = json!("Check the revised figures.");
        let mut wrong = next.clone();
        wrong["messages"] = json!(!messages);
        let refused = call(&mut peer, wrong);
        assert_eq!(refused["code"], "refused", "{refused}");
        let receipt = call(&mut peer, next);
        assert_eq!(receipt["tasks"][0]["child"], child, "{receipt}");
        assert_eq!(task_ended(&mut peer, &receipt)["state"], "done");
        drop(lever);
    }
}

#[test]
fn a_read_only_teammate_with_a_stale_session_cannot_be_selected_for_return() {
    let dir = TempDir::new();
    let (lever, mut peer, parent, _) = start_proof(&dir.0);
    let first = run_review(&mut peer, &parent, "first", None, 2);
    let child = first["child"].as_str().unwrap();
    let original = members(&mut peer, &parent).pop().unwrap();
    assert_eq!(original["child"], child);
    let db = rusqlite::Connection::open(lever.database()).unwrap();
    let pick = json!({"kind":"saved","choice":{"members":[{
        "role":"reviewer","target":original["target"],"access":original["access"],"continue_child":child
    }]}});
    let send = json!({"op":"send","thread":parent,"text":"Review again.","delegate":pick});
    let mut offered = Vec::new();
    for (field, value) in [
        ("session_continuation_key", "NULL"),
        ("session_continuation_key", "'codex:invalid'"),
        ("mode", "'configured'"),
        ("cwd", "'/different'"),
    ] {
        let before: rusqlite::types::Value = db
            .query_row(&format!("SELECT {field} FROM threads WHERE id=?1"), [child], |r| {
                r.get(0)
            })
            .unwrap();
        db.execute(&format!("UPDATE threads SET {field}={value} WHERE id=?1"), [child])
            .unwrap();
        if !members(&mut peer, &parent).is_empty() {
            offered.push((field, value));
        }
        db.execute(
            &format!("UPDATE threads SET {field}=?2 WHERE id=?1"),
            rusqlite::params![child, before],
        )
        .unwrap();
        assert_eq!(members(&mut peer, &parent), std::slice::from_ref(&original));
    }
    db.execute("UPDATE threads SET session_continuation_key=NULL WHERE id=?1", [child])
        .unwrap();
    let sent = call(&mut peer, send);
    assert!(offered.is_empty() && sent["code"] == "refused", "{offered:?} {sent}");
}
