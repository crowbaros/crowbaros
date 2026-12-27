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
fn task_workspace_regression_a_fresh_call_can_recover_its_thread_socket_after_reconnecting() {
    let dir = TempDir::new();
    let (mut desk, _, task) = assigned(&dir.0, false);
    let turn = begin(
        &mut desk,
        &dir.0,
        json!([
            {"name":"desktop_context","arguments":{}}, arrange(&task, "bring_here")
        ]),
    );
    disconnect(&desk);
    fs::write(dir.0.join("placed"), "").unwrap();
    let result = tool_results(&mut desk.peer, &desk.parent, turn);
    assert!(desk.fulcrum.state.lock().unwrap().manager_connections >= 2);
    assert_eq!(result["replies"][1]["arranged"], true, "{result}");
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
        "empty visit" => {
            {
                let mut state = desk.fulcrum.state.lock().unwrap();
                state.visiting = Some("empty".into());
                state.version += 1;
            }
            desk.fulcrum.wait_manager_told();
        }
        "socket" => disconnect(&desk),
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
fn task_workspace_regression_an_empty_visit_is_part_of_what_the_person_approved() {
    review("empty visit");
}

#[test]
fn task_workspace_regression_only_an_unchanged_approval_reaches_the_worker() {
    for change in ["none", "declined", "owner", "assignment", "socket"] {
        review(change);
    }
}
