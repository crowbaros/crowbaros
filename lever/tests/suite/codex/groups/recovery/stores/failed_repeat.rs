use super::*;

fn repeat(parent: &str, task: &Value) -> Value {
    decision(parent, task, json!({"kind":"send-again","task":task["id"]}))
}

#[test]
fn a_failed_repeat_reports_the_original_reply_when_the_delegate_changes_workspace() {
    let dir = TempDir::new();
    let home = dir.0.join("reviewer");
    let delegate_instance = parent_instance(&dir.0, &home, false);
    let (mut lever, mut peer, parent) = delegate_parent_with_instances(&dir.0, vec![delegate_instance.clone()]);
    wait_for_instance_state(&mut peer, "source", "signed-in");
    call(&mut peer, json!({"op":"models","instance":"source","cwd":"/tmp"}));
    let fragment = format!("First line\n{}📘more", "a".repeat(4084));
    std::fs::write(home.join("partial-finding"), &fragment).unwrap();
    let mut request = limited_task(&parent, "first", "wait");
    request["assignments"][0]["instance"] = json!("source");
    let receipt = call(&mut peer, request);
    let child = receipt["tasks"][0]["child"].as_str().unwrap();
    wait_until("the original multiline answer", || {
        resume(&mut peer, child)["turns"][0]["answer"] == fragment
    });
    lever.kill_and_wait();
    let lever = start_with_instances(&dir.0, vec![delegate_instance]);
    let mut peer = handshake(&lever.person);
    wait_for_instance_state(&mut peer, "source", "signed-in");
    for id in ["fixture", "source"] {
        call(&mut peer, json!({"op":"models","instance":id,"cwd":"/tmp"}));
    }
    let held = &tasks(&mut peer, &parent)[0];
    assert_eq!(held["recovery"]["state"], "uncertain", "{held}");
    let mut drawer = handshake(&lever.surface);
    resume(&mut drawer, &parent);
    let again = repeat(&parent, held);
    std::fs::write(home.join("hold-review"), "").unwrap();
    let accepted = call(&mut peer, again.clone());
    assert_eq!(accepted["reply"], "ok", "{accepted}");
    wait_until("the resumed reviewer", || home.join("checking-review").exists());
    std::fs::write(home.join("workspace"), "other").unwrap();
    std::fs::remove_file(home.join("hold-review")).unwrap();
    let failed = task_ended(&mut drawer, &receipt);
    assert_eq!(failed["state"], "failed", "{failed}");
    let result = &report(&mut drawer, &parent, 1)[0];
    assert_eq!(std::fs::read_to_string(home.join("reviews")).unwrap(), "wait\n");
    assert_eq!(result["state"], "failed");
    assert_eq!(result["child"], json!({"thread":child,"turn":2}));
    assert_eq!(result["partial"], fragment[..4095], "{result}");
    assert_eq!(result["truncated"], true);
    assert!(result["answer"].is_null() && result.get("next_task_result").is_none());
    assert_eq!(result["progress_turn"], 1);
    assert_eq!(result["prompt_may_have_been_sent"], true);
    let current = tasks(&mut peer, &parent);
    let opened = resume(&mut drawer, &parent);
    assert_eq!(opened["turns"][0]["tasks"], current);
    for task in [&failed, &current[0]] {
        assert_eq!(task["state"], "failed");
        assert_eq!(task["child"], result["child"]);
        assert_eq!(task["activity"], "First line");
        assert_eq!(task["progress_turn"], 1);
        assert_eq!(task["prompt_may_have_been_sent"], true);
    }
    let message = opened["turns"][1]["message"].as_str().unwrap();
    assert!(message.contains("Do not repeat an uncertain action.") && message.contains("progress_turn"));
    assert!(!message.contains("person chose to return"));
    assert_eq!(call(&mut peer, again)["code"], "refused");
    assert_eq!(call(&mut peer, repeat(&parent, &current[0]))["code"], "refused");
    let listed = terminal(&dir.0, &lever, &["tasks", &parent], "", true);
    assert!(listed.contains("Last progress from turn 1 · First line"), "{listed}");
    assert!(listed.contains("An earlier prompt may have been sent"), "{listed}");
    assert!(!listed.contains("--send-again") && !listed.contains("--remaining"));
    let read = json!({"name":"task_result","arguments":{"task":receipt["tasks"][0]["task"]}});
    let n = send_calls(&dir.0, &mut peer, &parent, json!([read]));
    let page = &tool_results(&mut peer, &parent, n)["replies"][0];
    assert_eq!(page["partial"], result["partial"]);
    assert_eq!(page["progress_turn"], 1);
    assert_eq!(page["prompt_may_have_been_sent"], true);
    assert_eq!(page["truncated"], true);
    assert_eq!(std::fs::read_to_string(home.join("reviews")).unwrap(), "wait\n");
    expect_delivery(&store(&lever), "delivered");
}

#[test]
fn a_failed_repeat_preserves_progress_across_earlier_blocked_repeats_and_restart() {
    for marker in ["tools-error", "different-id", "required-approval"] {
        let dir = TempDir::new();
        let (mut lever, mut peer, parent, receipt) = blocked_repeat(&dir);
        let held = &tasks(&mut peer, &parent)[0];
        let mut drawer = handshake(&lever.surface);
        resume(&mut drawer, &parent);
        std::fs::write(dir.0.join(marker), "").unwrap();
        let again = repeat(&parent, held);
        assert_eq!(call(&mut peer, again.clone())["reply"], "ok");
        let failed = task_ended(&mut drawer, &receipt);
        assert_eq!(failed["state"], "failed", "{marker} {failed}");
        let result = &report(&mut drawer, &parent, 1)[0];
        assert_eq!(std::fs::read_to_string(dir.0.join("reviews")).unwrap(), "wait\n");
        assert_eq!(result["partial"], "waiting", "{marker} {result}");
        assert_eq!(result["progress_turn"], 1);
        assert_eq!(result["child"]["turn"], 3);
        assert_eq!(result["prompt_may_have_been_sent"], true);
        assert_eq!(result["truncated"], false);
        std::fs::remove_file(dir.0.join(marker)).unwrap();
        let (lever, mut peer) = restart(&dir.0, &mut lever);
        let saved = &tasks(&mut peer, &parent)[0];
        assert_eq!(saved["recovery"]["state"], "claimed");
        assert_eq!(saved["state"], "failed");
        assert_eq!(saved["activity"], "waiting");
        assert_eq!(saved["progress_turn"], 1);
        assert_eq!(saved["prompt_may_have_been_sent"], true);
        assert_eq!(call(&mut peer, again)["code"], "refused");
        assert_eq!(resume(&mut peer, &parent)["turns"].as_array().unwrap().len(), 2);
        assert_eq!(std::fs::read_to_string(dir.0.join("reviews")).unwrap(), "wait\n");
        expect_delivery(&store(&lever), "delivered");
    }
}

#[test]
fn a_failed_repeat_without_public_progress_still_warns_about_the_previous_prompt() {
    let dir = TempDir::new();
    let (mut lever, mut peer, parent) = delegate_parent(&dir.0);
    let receipt = call(&mut peer, limited_task(&parent, "first", "Which change?"));
    wait_until("a private question", || tasks(&mut peer, &parent)[0]["waiting"] == true);
    let (lever, mut peer) = restart(&dir.0, &mut lever);
    let held = &tasks(&mut peer, &parent)[0];
    let mut drawer = handshake(&lever.surface);
    resume(&mut drawer, &parent);
    std::fs::write(dir.0.join("tools-error"), "").unwrap();
    assert_eq!(call(&mut peer, repeat(&parent, held))["reply"], "ok");
    let failed = task_ended(&mut drawer, &receipt);
    assert_eq!(failed["state"], "failed", "{failed}");
    let result = &report(&mut drawer, &parent, 1)[0];
    assert_eq!(
        std::fs::read_to_string(dir.0.join("reviews")).unwrap(),
        "Which change?\n"
    );
    for task in [result, &failed, &tasks(&mut peer, &parent)[0]] {
        assert_eq!(task["prompt_may_have_been_sent"], true, "{task}");
        assert!(task.get("activity").is_none() && task.get("progress_turn").is_none());
        assert!(task.get("partial").is_none() && task["answer"].is_null());
    }
    let history = resume(&mut drawer, &parent);
    let message = history["turns"][1]["message"].as_str().unwrap();
    assert!(message.contains("Do not repeat an uncertain action."));
    assert!(!message.contains("person chose to return"));
    let listed = terminal(&dir.0, &lever, &["tasks", &parent], "", true);
    assert!(listed.contains("An earlier prompt may have been sent"), "{listed}");
    for private in ["Which change", "Codex has a question", "Last progress"] {
        assert!(!message.contains(private) && !listed.contains(private));
    }
}

#[test]
fn deleting_a_reported_child_also_removes_its_progress_turn_from_the_event() {
    let dir = TempDir::new();
    let (lever, mut peer, parent, receipt) = blocked_repeat(&dir);
    let mut drawer = handshake(&lever.surface);
    resume(&mut drawer, &parent);
    let held = &tasks(&mut peer, &parent)[0];
    let release = decision(&parent, held, json!({"kind":"return-results"}));
    assert_eq!(call(&mut peer, release)["reply"], "ok");
    assert_eq!(report(&mut drawer, &parent, 1)[0]["progress_turn"], 1);
    let delete = json!({"op":"delete","thread":receipt["tasks"][0]["child"]});
    assert_eq!(call(&mut peer, delete)["reply"], "deleted");
    let deleted = read_until(&mut drawer, |event| {
        event["event"] == "task"
            && event["task"]["id"] == receipt["tasks"][0]["task"]
            && event["task"]["child"].is_null()
    });
    assert!(deleted["task"].get("progress_turn").is_none(), "{deleted}");
    assert_eq!(deleted["task"], tasks(&mut peer, &parent)[0]);
    assert_eq!(deleted["task"]["state"], "interrupted");
    assert_eq!(deleted["task"]["prompt_may_have_been_sent"], true);
    let listed = terminal(&dir.0, &lever, &["tasks", &parent], "", true);
    assert!(listed.contains("prompt may have been sent"), "{listed}");
    assert!(!listed.contains("This repeat") && !listed.contains("Last progress") && !listed.contains("--send-again"));
}

#[test]
fn an_initial_failure_and_a_failure_after_dispatch_have_no_earlier_progress() {
    for dispatched in [false, true] {
        let dir = TempDir::new();
        let (lever, mut peer, parent, request) = if dispatched {
            let (lever, mut peer, parent, _) = blocked_repeat(&dir);
            std::fs::write(dir.0.join("fail-finding"), "").unwrap();
            let request = repeat(&parent, &tasks(&mut peer, &parent)[0]);
            (lever, peer, parent, request)
        } else {
            let (lever, peer, parent) = delegate_parent(&dir.0);
            std::fs::write(dir.0.join("tools-error"), "").unwrap();
            let request = limited_task(&parent, "first", "wait");
            (lever, peer, parent, request)
        };
        let mut drawer = handshake(&lever.surface);
        resume(&mut drawer, &parent);
        let reply = call(&mut peer, request);
        assert_eq!(reply["reply"], if dispatched { "ok" } else { "delegated" });
        let result = &report(&mut drawer, &parent, 1)[0];
        let saved = &tasks(&mut peer, &parent)[0];
        for task in [result, saved] {
            assert_eq!(task["state"], "failed", "{task}");
            for field in ["progress_turn", "activity", "partial", "prompt_may_have_been_sent"] {
                assert!(task.get(field).is_none(), "{field} in {task}");
            }
        }
        let listed = terminal(&dir.0, &lever, &["tasks", &parent], "", true);
        assert!(!listed.contains("earlier prompt") && !listed.contains("Last progress"));
        if dispatched {
            assert_eq!(std::fs::read_to_string(dir.0.join("reviews")).unwrap(), "wait\nwait\n");
        } else {
            assert!(!dir.0.join("reviews").exists());
        }
    }
}
