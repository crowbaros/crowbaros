// SPDX-License-Identifier: MIT
use super::*;

fn assigned(dir: &Path, review: bool) -> (Desk, String, Value) {
    if review {
        fs::write(dir.join("never-asks"), "").unwrap();
    }
    let mut desk = start(dir, &json!([]), &[], Vec::new());
    let mut watcher = desk.watch();
    let (receipt, child) = desk.give();
    assert_eq!(task_ended(&mut watcher, &receipt)["state"], "done");
    assert_eq!(text_of(&turn_events(&mut watcher, &desk.parent, 2)), "answered");
    desk.owns("0x2", &child);
    desk.fulcrum.open_window("0x2", "sample", "Chapter", 0);
    desk.fulcrum.wait_manager_told();
    (desk, child, receipt["tasks"][0]["task"].clone())
}

fn arrange(task: &Value, action: &str) -> Value {
    json!({"name":"task_workspace","arguments":{"task":task,"action":action,"window":"0x2","workspace":1}})
}

fn begin(desk: &mut Desk, dir: &Path, calls: Value) -> u64 {
    fs::write(dir.join("bridge-apart"), "").unwrap();
    let turn = send_calls(dir, &mut desk.peer, &desk.parent, calls);
    wait_until("the bridge to start", || dir.join("bridge-up").exists());
    real_client::place_in_group(&thread_groups(dir), &desk.parent);
    turn
}

fn disconnect(desk: &Desk) {
    desk.fulcrum.state.lock().unwrap().disconnect_manager = true;
    wait_until("the manager connection to drop", || {
        !desk.fulcrum.state.lock().unwrap().disconnect_manager
    });
}

fn visit(desk: &Desk, child: &str) {
    {
        let mut state = desk.fulcrum.state.lock().unwrap();
        state.visiting = Some(child.into());
        state.version += 1;
    }
    desk.fulcrum.wait_manager_told();
}

#[test]
fn an_empty_visit_names_the_first_child_even_with_only_its_siblings_window_left() {
    for bring in [false, true] {
        let dir = TempDir::new();
        let mut desk = start(&dir.0, &json!([]), &[], Vec::new());
        let mut watcher = desk.watch();
        let mut request = assignment(&desk.parent);
        request["report"] = json!("group");
        let first = request["assignments"][0].clone();
        let mut second = first.clone();
        second["brief"] = json!("Open another chapter.");
        request["assignments"] = json!([first, second]);
        let receipt = call(&mut desk.peer, request);
        assert_eq!(receipt["reply"], "delegated", "{receipt}");
        let tasks = &receipt["tasks"];
        let one = tasks[0]["child"].as_str().unwrap();
        let two = tasks[1]["child"].as_str().unwrap();
        assert_ne!(one, two);
        assert_eq!(text_of(&turn_events(&mut watcher, &desk.parent, 2)), "answered");
        desk.owns("0x1", one);
        desk.owns("0x2", two);
        desk.fulcrum.open_window("0x1", "sample", "Chapter", 0);
        desk.fulcrum.open_window("0x2", "sample", "Chapter", 0);
        visit(&desk, one);
        desk.fulcrum.close_window("0x1");
        desk.fulcrum.wait_manager_told();
        let back =
            |task: &Value| json!({"name":"task_workspace","arguments":{"action":"return","task":task,"workspace":1}});
        let selected = if bring {
            arrange(&tasks[1]["task"], "bring_here")
        } else {
            back(&tasks[0]["task"])
        };
        let turn = begin(
            &mut desk,
            &dir.0,
            json!([
                {"name":"desktop_context","arguments":{}}, back(&tasks[1]["task"]), selected
            ]),
        );
        fs::write(dir.0.join("placed"), "").unwrap();
        let result = tool_results(&mut desk.peer, &desk.parent, turn);
        let replies = &result["replies"];
        assert_eq!(replies[0]["visiting"], one, "{result}");
        assert_eq!(replies[0]["windows"].as_array().unwrap().len(), 1);
        assert_eq!(replies[0]["windows"][0]["thread"], two);
        assert!(replies[1]["error"].is_string(), "{result}");
        assert_eq!(replies[2]["arranged"], true, "{result}");
        let action: Value = serde_json::from_str(&fs::read_to_string(dir.0.join("arranged")).unwrap()).unwrap();
        let owner = if bring { two } else { one };
        assert_eq!(
            action[3]["expected"],
            json!({"thread":owner,"workspace":1,"visiting":one})
        );
        if bring {
            assert_eq!(action[2], json!(["windows", "move"]));
            assert_eq!(action[3]["window"], "0x2");
        } else {
            assert_eq!(action[2], json!(["workspaces", "show"]));
            assert!(action[3].get("window").is_none());
        }
    }
}

#[test]
fn task_workspace_regression_the_worker_cannot_focus_a_window_moved_after_selection() {
    let dir = TempDir::new();
    let (mut desk, _, task) = assigned(&dir.0, false);
    let hold = dir.0.join("pause-arrangement");
    fs::write(&hold, "").unwrap();
    let turn = begin(&mut desk, &dir.0, json!([arrange(&task, "visit")]));
    fs::write(dir.0.join("placed"), "").unwrap();
    wait_until("the worker to receive the selection", || {
        dir.0.join("arranging").exists()
    });
    desk.fulcrum.close_window("0x2");
    desk.fulcrum.open_window("0x2", "sample", "Chapter", 3);
    desk.fulcrum.wait_manager_told();
    {
        let state = desk.fulcrum.state.lock().unwrap();
        let window = &state.windows[0].0;
        fs::write(
            dir.0.join("placement"),
            json!([state.window_owners[&window.id], window.workspace]).to_string(),
        )
        .unwrap();
    }
    fs::remove_file(hold).unwrap();
    let result = tool_results(&mut desk.peer, &desk.parent, turn);
    assert!(result["replies"][0]["error"].is_string(), "{result}");
    assert!(!dir.0.join("arranged").exists());
}

#[test]
fn task_workspace_caller_cannot_end_an_empty_visit_if_replaced_during_socket_acquisition() {
    let dir = TempDir::new();
    let (mut desk, child, task) = assigned(&dir.0, false);
    visit(&desk, &child);
    desk.fulcrum.close_window("0x2");
    desk.fulcrum.wait_manager_told();
    let back = json!({"name":"task_workspace","arguments":{"task":task,"action":"return","workspace":1}});
    let turn = begin(&mut desk, &dir.0, json!([back]));
    let connections = {
        let mut state = desk.fulcrum.state.lock().unwrap();
        fs::remove_file(state.thread_socket_paths.remove(&desk.parent).unwrap()).unwrap();
        state.disconnect_opening_socket = Some(desk.parent.clone());
        state.manager_connections
    };
    fs::write(dir.0.join("placed"), "").unwrap();
    let result = tool_results(&mut desk.peer, &desk.parent, turn);
    let state = desk.fulcrum.state.lock().unwrap();
    assert!(state.disconnect_opening_socket.is_none());
    assert!(state.manager_connections > connections);
    assert!(state.thread_socket_paths.contains_key(&desk.parent));
    assert!(state.windows.is_empty());
    assert_eq!(state.visiting.as_deref(), Some(child.as_str()));
    assert!(state.input.is_empty());
    drop(state);
    assert!(
        !dir.0.join("arranged").exists(),
        "stale return reached the worker: {}",
        result["replies"]
    );
    assert!(
        result["replies"][0]["error"]
            .as_str()
            .is_some_and(|message| message.contains("live main session") && message.contains("new turn")),
        "{result}"
    );
}

#[test]
fn task_workspace_regression_a_fresh_call_can_recover_its_thread_socket_after_reconnecting() {
    let dir = TempDir::new();
    let (mut desk, child, task) = assigned(&dir.0, false);
    let calls = json!([{"name":"desktop_context","arguments":{}}, arrange(&task, "bring_here")]);
    let turn = begin(&mut desk, &dir.0, calls.clone());
    disconnect(&desk);
    fs::write(dir.0.join("placed"), "").unwrap();
    let stale = tool_results(&mut desk.peer, &desk.parent, turn);
    assert!(desk.fulcrum.state.lock().unwrap().manager_connections >= 2);
    assert_eq!(stale["replies"][0]["windows"][0]["thread"], child, "{stale}");
    assert!(
        stale["replies"][1]["error"]
            .as_str()
            .is_some_and(|message| message.contains("live main session")),
        "{stale}"
    );
    assert!(!dir.0.join("arranged").exists());

    fs::remove_file(dir.0.join("placed")).unwrap();
    fs::remove_file(dir.0.join("bridge-up")).unwrap();
    let next = begin(&mut desk, &dir.0, calls);
    let missing = desk.fulcrum.thread_socket_path(&desk.parent);
    fs::remove_file(&missing).unwrap();
    fs::write(dir.0.join("placed"), "").unwrap();
    let result = tool_results(&mut desk.peer, &desk.parent, next);
    assert_eq!(result["replies"][0]["windows"][0]["thread"], child, "{result}");
    assert_eq!(result["replies"][1]["arranged"], true, "{result}");
    let socket = desk.fulcrum.thread_socket_path(&desk.parent);
    assert_ne!(socket, missing);
    let action: Value = serde_json::from_str(&fs::read_to_string(dir.0.join("arranged")).unwrap()).unwrap();
    assert_eq!(
        action,
        json!([desk.parent, socket, ["windows","move"], {"window":"0x2","workspace":1,"expected":{"thread":child,"workspace":1}}])
    );
}

fn review(change: &str) {
    let dir = TempDir::new();
    let (mut desk, child, task) = assigned(&dir.0, true);
    let turn = begin(&mut desk, &dir.0, json!([arrange(&task, "bring_here")]));
    fs::write(dir.0.join("placed"), "").unwrap();
    let parent = desk.parent.clone();
    let card = read_until(&mut desk.peer, |event| {
        (event["event"] == "request" && event["state"] == "waiting")
            || matches!(event["event"].as_str(), Some("done" | "failed"))
    });
    assert_eq!(
        card["title"], "Bring the child’s window to workspace 1?",
        "{change} {card}"
    );
    let mut drawer = desk.watch();
    match change {
        "owner" => {
            desk.owns("0x2", &parent);
            desk.fulcrum.close_window("0x2");
            desk.fulcrum.open_window("0x2", "sample", "New owner", 0);
            desk.fulcrum.wait_manager_told();
        }
        "moved" | "closed" => {
            desk.fulcrum.close_window("0x2");
            if change == "moved" {
                desk.fulcrum.open_window("0x2", "sample", "Chapter", 3);
            }
            desk.fulcrum.wait_manager_told();
        }
        "empty visit" => visit(&desk, "empty"),
        "socket" => disconnect(&desk),
        "caller" => {
            let group = thread_groups(&dir.0).join("threads").join(&parent).join("cgroup.procs");
            assert!(!fs::read_to_string(&group).unwrap().is_empty());
            fs::write(group, "").unwrap();
        }
        "session" => {
            let db = rusqlite::Connection::open(desk.lever.database()).unwrap();
            assert_eq!(
                db.execute("UPDATE threads SET harness_session_id='other' WHERE id=?1", [&parent])
                    .unwrap(),
                1
            );
        }
        "mode" => {
            let db = rusqlite::Connection::open(desk.lever.database()).unwrap();
            assert_eq!(
                db.execute("UPDATE threads SET mode='read-only' WHERE id=?1", [&parent])
                    .unwrap(),
                1
            );
        }
        "assignment" => {
            let promoted = call(&mut drawer, json!({"op":"promote","thread":child,"task":task}));
            assert_ne!(promoted["reply"], "error", "{promoted}");
        }
        "none" | "declined" => (),
        _ => unreachable!(),
    }
    let answer = if change == "declined" { "no" } else { "once" };
    let request = json!({"op":"answer","thread":parent,"request":card["request"],"answer":answer});
    assert_eq!(call(&mut drawer, request)["reply"], "ok", "{change}");
    let result = tool_results(&mut desk.peer, &parent, turn);
    if change == "none" {
        assert_eq!(result["replies"][0]["arranged"], true, "{result}");
    } else {
        assert!(result["replies"][0]["error"].is_string(), "{change} {result}");
    }
    assert_eq!(dir.0.join("arranged").exists(), change == "none", "{change}");
}

#[test]
fn task_workspace_caller_and_session_must_still_match_when_the_person_approves() {
    for change in ["caller", "session"] {
        review(change);
    }
}

#[test]
fn task_workspace_regression_an_empty_visit_is_part_of_what_the_person_approved() {
    review("empty visit");
}

#[test]
fn task_workspace_regression_only_an_unchanged_approval_reaches_the_worker() {
    for change in [
        "none",
        "declined",
        "owner",
        "moved",
        "closed",
        "assignment",
        "mode",
        "socket",
    ] {
        review(change);
    }
}
