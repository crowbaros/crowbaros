use super::*;
use crate::common::wait_until;

fn promote(receipt: &Value) -> Value {
    json!({"op":"promote","thread":receipt["tasks"][0]["child"],"task":receipt["tasks"][0]["task"]})
}

#[test]
fn usage_limit_home_child_can_schedule_a_retry_while_the_promoted_session_is_open() {
    let dir = TempDir::new();
    let home = dir.0.join("lever-home");
    let project = dir.0.join("Book");
    std::fs::create_dir(&home).unwrap();
    std::fs::create_dir(&project).unwrap();
    let (lever, mut peer, parent) = delegate_parent_in(&dir.0, Vec::new(), &home);
    let opened = call(&mut peer, json!({"op":"open-project","path":project}));
    assert_eq!(opened["reply"], "project-saved", "{opened}");
    let mut watcher = handshake(&lever.person);
    resume(&mut watcher, &parent);
    let mut task = limited_task(&parent, "count", "Count the entries.");
    task["assignments"][0]["access"] = json!("parent");
    let receipt = call(&mut peer, task);
    assert_eq!(receipt["reply"], "delegated", "{receipt}");
    let child = receipt["tasks"][0]["child"].as_str().unwrap();
    assert_eq!(task_ended(&mut watcher, &receipt)["state"], "done");
    assert_eq!(call(&mut peer, promote(&receipt))["reply"], "ok");
    let at = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
        + 3600;
    let error = json!({"message":"Try later","codexErrorInfo":"usageLimitExceeded"});
    let limits = json!({"primary":{"usedPercent":100,"resetsAt":at}});
    std::fs::write(dir.0.join("turn-error"), error.to_string()).unwrap();
    std::fs::write(dir.0.join("turn-limits"), limits.to_string()).unwrap();
    let turn = follow_up(&mut peer, child, "refused by the Model");
    turn_events(&mut peer, child, turn);
    let record = resume(&mut peer, child);
    assert_eq!(record["cwd"], json!(home));
    assert_eq!(record["turns"][1]["failure"]["resets_at"], at, "{record}");
    let retry = json!({"op":"send","thread":child,"retry":{"turn":turn,"at":at,"repeat":true}});
    let scheduled = call(&mut peer, retry);
    assert_eq!(scheduled["reply"], "ok", "{scheduled}");
    let waits = call(&mut peer, json!({"op":"waits","thread":child}));
    assert_eq!(waits["waits"][0]["retry_turn"], turn, "{waits}");
}

fn release(dir: &Path, index: u64) {
    std::fs::write(dir.join(format!("release-{index}")), "").unwrap();
}

fn wait_for_part(dir: &Path, index: u64) {
    wait_until("working review", || dir.join(format!("ready-{index}")).exists());
}

fn follow_up(peer: &mut UnixStream, child: &str, text: &str) -> u64 {
    let sent = call(peer, json!({"op":"send","thread":child,"text":text}));
    assert_eq!(sent["reply"], "sent", "{sent}");
    sent["turn"].as_u64().unwrap()
}

fn restart(dir: &Path, mut lever: RunningLever) -> (RunningLever, UnixStream) {
    lever.kill_and_wait();
    let lever = start(dir);
    let mut peer = handshake(&lever.person);
    call(&mut peer, json!({"op":"instances"}));
    call(&mut peer, json!({"op":"models","instance":"fixture","cwd":"/tmp"}));
    (lever, peer)
}

pub(crate) fn terminal<'a>(dir: &'a Path, lever: &RunningLever) -> impl Fn(&[&str], &str) -> (bool, String) + 'a {
    let socket_dir = dir.join("crowbar-lever");
    std::fs::create_dir(&socket_dir).unwrap();
    std::os::unix::fs::symlink(&lever.person, socket_dir.join("person")).unwrap();
    move |args, input| {
        let (reader, mut writer) = std::io::pipe().unwrap();
        std::io::Write::write_all(&mut writer, input.as_bytes()).unwrap();
        drop(writer);
        let output = std::process::Command::new(crate::common::built_example("terminal-client"))
            .env("XDG_RUNTIME_DIR", dir)
            .current_dir(dir)
            .args(args)
            .stdin(reader)
            .output()
            .unwrap();
        let stdout = String::from_utf8(output.stdout).unwrap();
        let stderr = String::from_utf8(output.stderr).unwrap();
        (output.status.success(), format!("{stdout}\n{stderr}"))
    }
}

#[test]
fn a_working_child_keeps_its_assignment_but_leaves_the_parents_stop_across_restart() {
    let dir = TempDir::new();
    let (lever, mut peer, parent) = delegate_parent(&dir.0);
    let mut drawer = handshake(&lever.surface);
    resume(&mut drawer, &parent);
    let request = limited_task(&parent, "first", "part 1");
    let receipt = call(&mut peer, request.clone());
    let child = receipt["tasks"][0]["child"].as_str().unwrap();
    wait_for_part(&dir.0, 1);
    let mut source = resume(&mut peer, child)["parent"].clone();
    assert_eq!(source["thread"], parent);
    assert_eq!(source["task"], receipt["tasks"][0]["task"]);
    assert!(source.get("independent").is_none());
    let replied = call(&mut drawer, promote(&receipt));
    assert_eq!(replied["reply"], "ok", "{replied}");
    let promoted = read_until(&mut drawer, |event| {
        event["event"] == "task" && event["task"]["independent"] == true
    });
    assert_eq!(promoted["task"]["id"], source["task"]);
    assert_eq!(promoted["task"]["state"], "working");
    source["independent"] = json!(true);
    assert_eq!(resume(&mut peer, child)["parent"], source);
    assert_eq!(call(&mut peer, request.clone()), receipt);
    assert_eq!(call(&mut peer, promote(&receipt))["code"], "refused");
    for stop in [
        json!({"op":"stop","thread":parent,"turn":1}),
        json!({"op":"stop","thread":parent}),
    ] {
        assert_eq!(call(&mut peer, stop)["reply"], "ok");
        assert_eq!(resume(&mut peer, child)["turns"][0]["state"], "working");
    }
    release(&dir.0, 1);
    let task = task_ended(&mut drawer, &receipt);
    assert_eq!(task["state"], "done");
    assert_eq!(task["independent"], true);
    assert_eq!(task["child"], json!({"thread":child,"turn":1}));
    assert_eq!(resume(&mut peer, child)["turns"][0]["answer"], "Finding 1");
    let (lever, mut peer) = restart(&dir.0, lever);
    let mut drawer = handshake(&lever.surface);
    assert_eq!(resume(&mut drawer, child)["parent"], source);
    assert_eq!(call(&mut peer, json!({"op":"tasks","thread":child}))["parent"], source);
    let list = call(&mut peer, json!({"op":"list"}));
    let row = list["threads"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["thread"] == child)
        .unwrap();
    assert_eq!(row["parent"], source);
    let second = follow_up(&mut peer, child, "part 2");
    wait_for_part(&dir.0, 2);
    assert_eq!(call(&mut peer, json!({"op":"stop","thread":parent}))["reply"], "ok");
    release(&dir.0, 2);
    assert_eq!(text_of(&turn_events(&mut drawer, child, second)), "Finding 2");
    assert_eq!(call(&mut peer, request), receipt);
    let record = resume(&mut peer, &parent);
    assert_eq!(record["turns"].as_array().unwrap().len(), 1);
    assert_eq!(record["turns"][0]["tasks"], json!([task]));
    assert_eq!(resume(&mut peer, child)["mode"], "read-only+never");
    for stop in [json!({"op":"stop","thread":child}), json!({"op":"stop-all"})] {
        let number = follow_up(&mut peer, child, "wait");
        let stopped = call(&mut peer, stop);
        assert_ne!(stopped["reply"], "error", "{stopped}");
        let events = turn_events(&mut drawer, child, number);
        assert_eq!(events.last().unwrap()["event"], "stopped", "{events:?}");
        assert_eq!(resume(&mut peer, &parent)["turns"][0]["tasks"], json!([task]));
    }
    drop(lever);
}

#[test]
fn promotion_frees_one_place_and_updates_the_watched_list_while_the_child_works() {
    let dir = TempDir::new();
    let (lever, mut peer, parent) = delegate_parent(&dir.0);
    let receipt = call(&mut peer, limited_task(&parent, "first", "part 1"));
    let child = receipt["tasks"][0]["child"].as_str().unwrap();
    wait_for_part(&dir.0, 1);
    for key in ["second", "third"] {
        assert_eq!(
            call(&mut peer, limited_task(&parent, key, "wait"))["reply"],
            "delegated"
        );
    }
    let fourth = limited_task(&parent, "fourth", "wait");
    assert_eq!(call(&mut peer, fourth.clone())["code"], "refused");
    let mut drawer = handshake(&lever.surface);
    let row = |list: &Value| {
        list["threads"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["thread"] == child)
            .cloned()
    };
    let before = row(&call(&mut drawer, json!({"op":"list","watch":true}))).expect("working child in the initial list");
    assert_eq!(before["parent"]["task"], receipt["tasks"][0]["task"]);
    assert!(before["parent"].get("independent").is_none());
    let rename = json!({"op":"rename","thread":parent,"title":"Review drafts"});
    assert_eq!(call(&mut peer, rename)["reply"], "ok");
    assert_eq!(call(&mut peer, promote(&receipt))["reply"], "ok");
    let changed = read_until(&mut drawer, |event| {
        event["event"] == "thread-changes" && row(event).is_some_and(|t| t["parent"]["independent"] == true)
    });
    let promoted = row(&changed).expect("promoted child in the matching update");
    assert_eq!(promoted["working"], true);
    assert_eq!(promoted["parent"]["task"], receipt["tasks"][0]["task"]);
    assert_eq!(call(&mut peer, fourth)["reply"], "delegated");
    assert_eq!(
        call(&mut peer, limited_task(&parent, "fifth", "wait"))["code"],
        "refused"
    );
    assert_eq!(call(&mut peer, json!({"op":"stop","thread":parent}))["reply"], "ok");
    resume(&mut drawer, child);
    release(&dir.0, 1);
    assert_eq!(text_of(&turn_events(&mut drawer, child, 1)), "Finding 1");
}

#[test]
fn promotion_on_either_side_of_delivery_preserves_one_original_result_and_no_cancellation_right() {
    for before in [true, false] {
        let dir = TempDir::new();
        let (lever, mut peer, parent) = delegate_parent(&dir.0);
        let mut watcher = handshake(&lever.person);
        resume(&mut watcher, &parent);
        let receipt = call(&mut peer, limited_task(&parent, "once", "part 1"));
        let child = receipt["tasks"][0]["child"].as_str().unwrap();
        wait_for_part(&dir.0, 1);
        let mut next = 2;
        if before {
            assert_eq!(call(&mut peer, promote(&receipt))["reply"], "ok");
            let cancel = json!({"name":"cancel_task","arguments":{"task":receipt["tasks"][0]["task"]}});
            let n = send_calls(&dir.0, &mut peer, &parent, json!([cancel]));
            let denied = tool_results(&mut peer, &parent, n);
            assert!(denied["replies"][0]["error"].is_string(), "{denied}");
            next = n + 1;
        }
        release(&dir.0, 1);
        let mut done = task_ended(&mut watcher, &receipt);
        assert_eq!(done["state"], "done");
        assert_eq!(text_of(&turn_events(&mut watcher, &parent, next)), "answered");
        if !before {
            let response = call(&mut peer, promote(&receipt));
            assert_eq!(response["reply"], "ok", "{response}");
            done["independent"] = json!(true);
        }
        let n = follow_up(&mut peer, child, "Private review");
        assert_eq!(text_of(&turn_events(&mut peer, child, n)), "Independent answer");
        let read = json!({"name":"task_result","arguments":{"task":receipt["tasks"][0]["task"]}});
        let n = send_calls(&dir.0, &mut peer, &parent, json!([read]));
        let result = tool_results(&mut peer, &parent, n);
        assert_eq!(result["replies"][0]["answer"], "Finding 1", "{result}");
        let (_lever, mut peer) = restart(&dir.0, lever);
        let record = resume(&mut peer, &parent);
        assert_eq!(record["turns"][0]["tasks"], json!([done]));
        let returns = record["turns"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|turn| turn["origin"] == "task-result")
            .collect::<Vec<_>>();
        assert_eq!(returns.len(), 1);
        assert!(returns[0]["message"].as_str().unwrap().contains("Finding 1"));
        assert!(!record.to_string().contains("Independent answer"));
    }
}

#[test]
fn a_failed_promotion_leaves_stop_attached_and_a_late_one_cannot_revive_the_task() {
    let dir = TempDir::new();
    let (lever, mut peer, parent) = delegate_parent(&dir.0);
    let mut watcher = handshake(&lever.person);
    resume(&mut watcher, &parent);
    let receipt = call(&mut peer, limited_task(&parent, "halt", "wait"));
    let child = receipt["tasks"][0]["child"].as_str().unwrap();
    wait_until("working review", || dir.0.join("reviews").exists());
    for request in [
        json!({"op":"promote","thread":child}),
        json!({"op":"promote","thread":child,"task":"stale"}),
        json!({"op":"promote","thread":parent,"task":receipt["tasks"][0]["task"]}),
        json!({"op":"promote","thread":child,"task":receipt["tasks"][0]["task"],"mode":"unrestricted"}),
    ] {
        assert_eq!(call(&mut peer, request)["reply"], "error");
    }
    let db = rusqlite::Connection::open(lever.database()).unwrap();
    crate::common::refuse_writes(&db, "INSERT ON promotions");
    assert_eq!(call(&mut peer, promote(&receipt))["code"], "storage-error");
    db.execute_batch("DROP TRIGGER refused").unwrap();
    assert_eq!(call(&mut peer, json!({"op":"stop","thread":parent}))["reply"], "ok");
    let mut stopped = task_ended(&mut watcher, &receipt);
    assert_eq!(stopped["state"], "stopped", "{stopped}");
    assert!(stopped.get("independent").is_none());
    let result = call(&mut peer, promote(&receipt));
    assert_eq!(result["reply"], "ok", "{result}");
    stopped["independent"] = json!(true);
    let (_lever, mut peer) = restart(&dir.0, lever);
    let record = resume(&mut peer, &parent);
    assert_eq!(record["turns"][0]["tasks"], json!([stopped]));
    assert_eq!(record["turns"].as_array().unwrap().len(), 1);
    assert_eq!(resume(&mut peer, child)["turns"][0]["state"], "stopped");
}

#[test]
fn archiving_then_deleting_the_source_cannot_stop_or_relax_a_promoted_delegate() {
    let dir = TempDir::new();
    let (lever, mut peer, parent) = delegate_parent(&dir.0);
    let receipt = call(&mut peer, limited_task(&parent, "keep", "part 1"));
    let child = receipt["tasks"][0]["child"].as_str().unwrap();
    wait_for_part(&dir.0, 1);
    assert_eq!(call(&mut peer, promote(&receipt))["reply"], "ok");
    let mut watcher = handshake(&lever.person);
    let source = resume(&mut watcher, child)["parent"].clone();
    assert_eq!(
        call(&mut peer, json!({"op":"archive","thread":parent}))["reply"],
        "archived"
    );
    let removed = call(&mut peer, json!({"op":"delete","thread":parent}));
    assert_eq!(removed["reply"], "deleted", "{removed}");
    release(&dir.0, 1);
    assert_eq!(text_of(&turn_events(&mut watcher, child, 1)), "Finding 1");
    let (_lever, mut peer) = restart(&dir.0, lever);
    let record = resume(&mut peer, child);
    assert_eq!(record["parent"], source);
    assert_eq!(record["mode"], "read-only+never");
    let mut beyond_reading = limited_task(child, "nested", "Another review");
    beyond_reading["assignments"][0]["access"] = json!("parent");
    for change in [
        json!({"op":"send","thread":child,"text":"Unsafe","mode":"unrestricted"}),
        json!({"op":"send","thread":child,"text":"Unsafe","cwd":"/"}),
        json!({"op":"set-mode","thread":child,"mode":"unrestricted"}),
        beyond_reading,
    ] {
        assert_eq!(call(&mut peer, change)["reply"], "error");
    }
    let n = follow_up(&mut peer, child, "Private review");
    assert_eq!(text_of(&turn_events(&mut peer, child, n)), "Independent answer");
    assert_eq!(resume(&mut peer, child)["mode"], "read-only+never");
    assert_eq!(
        std::fs::read_to_string(dir.0.join("reviews")).unwrap(),
        "part 1\nPrivate review\n"
    );
}

#[test]
fn the_terminal_explains_control_and_requires_yes_before_making_a_working_child_independent() {
    let dir = TempDir::new();
    let (lever, mut peer, parent) = delegate_parent(&dir.0);
    let mut watcher = handshake(&lever.surface);
    resume(&mut watcher, &parent);
    let receipt = call(&mut peer, limited_task(&parent, "confirm", "part 1"));
    let child = receipt["tasks"][0]["child"].as_str().unwrap();
    wait_for_part(&dir.0, 1);
    let terminal = terminal(&dir.0, &lever);
    for input in ["", "no\n", "y\n", "yes please\n"] {
        let (ok, prompt) = terminal(&["promote", child], input);
        assert!(!ok, "{prompt}");
        assert!(
            prompt.contains(&parent)
                && prompt.contains(child)
                && prompt.contains(receipt["tasks"][0]["task"].as_str().unwrap()),
            "{prompt}"
        );
        assert!(
            prompt.contains("read-only")
                && prompt.contains("attached threads")
                && prompt.contains("Stopping the parent"),
            "{prompt}"
        );
        assert!(prompt.contains("Type yes") && prompt.contains("Cancelled"), "{prompt}");
        assert!(resume(&mut peer, child)["parent"].get("independent").is_none());
    }
    let (ok, result) = terminal(&["promote", child], "yes\n");
    assert!(ok && result.contains("is independent"), "{result}");
    let (ok, refused) = terminal(&["promote", child], "yes\n");
    assert!(
        !ok && refused.contains("still attached") && !refused.contains("Type yes"),
        "{refused}"
    );
    assert!(terminal(&["tasks", child], "").1.contains("Independent"));
    assert!(terminal(&["tasks", &parent], "").1.contains("independent"));
    assert!(terminal(&["--list"], "").1.contains("(independent)"));
    assert!(terminal(&["--stop", &parent], "").0);
    release(&dir.0, 1);
    assert_eq!(task_ended(&mut watcher, &receipt)["state"], "done");
}

#[test]
fn promotion_cannot_overtake_a_stop_that_lever_has_yet_to_save() {
    let dir = TempDir::new();
    let (lever, mut peer, parent) = delegate_parent(&dir.0);
    let mut watcher = handshake(&lever.person);
    resume(&mut watcher, &parent);
    let receipt = call(&mut peer, limited_task(&parent, "retry", "wait"));
    wait_until("review prompt", || dir.0.join("reviews").exists());
    let db = rusqlite::Connection::open(lever.database()).unwrap();
    crate::common::refuse_writes(&db, "UPDATE OF stop_scope ON tasks");
    let stop = call(&mut peer, json!({"op":"stop","thread":parent}));
    assert_eq!(stop["code"], "storage-error", "{stop}");
    let denied = call(&mut peer, promote(&receipt));
    assert_eq!(denied["code"], "refused", "{denied}");
    db.execute_batch("DROP TRIGGER refused").unwrap();
    let task = task_ended(&mut watcher, &receipt);
    assert_eq!(task["state"], "stopped");
    assert!(task.get("independent").is_none());
    assert_eq!(resume(&mut peer, &parent)["turns"].as_array().unwrap().len(), 1);
}

#[test]
fn a_promoted_child_stays_out_of_the_cached_stop_path_when_storage_is_unavailable() {
    let dir = TempDir::new();
    let (lever, mut peer, parent) = delegate_parent(&dir.0);
    let mut watcher = handshake(&lever.person);
    resume(&mut watcher, &parent);
    let receipt = call(&mut peer, limited_task(&parent, "lost-link", "part 1"));
    let child = receipt["tasks"][0]["child"].as_str().unwrap();
    wait_for_part(&dir.0, 1);
    assert_eq!(call(&mut peer, promote(&receipt))["reply"], "ok");
    let db = rusqlite::Connection::open(lever.database()).unwrap();
    db.execute_batch("ALTER TABLE tasks RENAME TO offline_tasks").unwrap();
    let stop = call(&mut peer, json!({"op":"stop","thread":parent}));
    db.execute_batch("ALTER TABLE offline_tasks RENAME TO tasks").unwrap();
    assert_eq!(stop["code"], "storage-error", "{stop}");
    release(&dir.0, 1);
    let task = task_ended(&mut watcher, &receipt);
    assert_eq!(task["state"], "done", "{task}");
    assert_eq!(resume(&mut peer, child)["turns"][0]["answer"], "Finding 1");
}

#[test]
fn an_interrupted_independent_thread_resumes_only_on_the_persons_message() {
    let dir = TempDir::new();
    let (lever, mut peer, parent) = delegate_parent(&dir.0);
    let receipt = call(&mut peer, limited_task(&parent, "interrupted", "wait"));
    let child = receipt["tasks"][0]["child"].as_str().unwrap();
    wait_until("review prompt", || dir.0.join("reviews").exists());
    assert_eq!(call(&mut peer, promote(&receipt))["reply"], "ok");
    let (lever, mut peer) = restart(&dir.0, lever);
    let mut watcher = handshake(&lever.surface);
    let record = resume(&mut watcher, child);
    assert_eq!(record["parent"]["independent"], true);
    assert_eq!(record["turns"][0]["state"], "interrupted");
    assert_eq!(std::fs::read_to_string(dir.0.join("reviews")).unwrap(), "wait\n");
    let n = follow_up(&mut peer, child, "part 2");
    wait_for_part(&dir.0, 2);
    assert_eq!(call(&mut peer, json!({"op":"stop","thread":parent}))["reply"], "ok");
    release(&dir.0, 2);
    assert_eq!(text_of(&turn_events(&mut watcher, child, n)), "Finding 2");
    let record = resume(&mut peer, &parent);
    assert_eq!(record["turns"].as_array().unwrap().len(), 1);
    assert_eq!(record["turns"][0]["tasks"][0]["state"], "interrupted");
    drop(lever);
}

#[test]
fn promotion_before_a_prompt_keeps_project_checks_and_removes_the_parent_from_its_admission() {
    for restrict in [true, false] {
        let dir = TempDir::new();
        let (lever, mut peer, parent) = delegate_parent(&dir.0);
        let mut watcher = handshake(&lever.surface);
        resume(&mut watcher, &parent);
        let hold = dir.0.join("hold-review");
        std::fs::write(&hold, "").unwrap();
        let request = limited_task(&parent, "question", "One question");
        let receipt = call(&mut peer, request);
        assert_eq!(receipt["reply"], "delegated", "{receipt}");
        wait_until("checking the review", || dir.0.join("checking-review").exists());
        let reply = call(&mut peer, promote(&receipt));
        assert_eq!(reply["reply"], "ok", "{reply}");
        assert_eq!(
            call(&mut peer, json!({"op":"archive","thread":parent}))["reply"],
            "archived"
        );
        if restrict {
            let limit = call(
                &mut peer,
                json!({"op":"set-project-delegation","expected":[],"projects":[{"folder":"/tmp","allowed":[]}]}),
            );
            assert_eq!(limit["reply"], "ok", "{limit}");
        }
        std::fs::remove_file(&hold).unwrap();
        let task = task_ended(&mut watcher, &receipt);
        assert_eq!(task["access"], "commands");
        assert_eq!(task["independent"], true);
        assert_eq!(task["state"], if restrict { "failed" } else { "done" }, "{task}");
        assert_eq!(dir.0.join("reviews").exists(), !restrict);
    }
}

#[test]
fn usage_limit_plain_retry_precedes_an_unchecked_message_on_a_read_only_child() {
    let dir = TempDir::new();
    let (lever, mut peer, parent) = delegate_parent_in(&dir.0, Vec::new(), Path::new("/"));
    let mut watcher = handshake(&lever.person);
    resume(&mut watcher, &parent);
    let receipt = call(&mut peer, limited_task(&parent, "count", "Private review"));
    assert_eq!(receipt["reply"], "delegated", "{receipt}");
    let child = receipt["tasks"][0]["child"].as_str().unwrap();
    assert_eq!(task_ended(&mut watcher, &receipt)["state"], "done");
    assert_eq!(call(&mut peer, promote(&receipt))["reply"], "ok");
    let error = json!({"message":"Try later","codexErrorInfo":"usageLimitExceeded"});
    std::fs::write(dir.0.join("turn-error"), error.to_string()).unwrap();
    std::fs::write(dir.0.join("hold-error"), "").unwrap();
    let turn = follow_up(&mut peer, child, "refused by the Model");
    wait_until("the read-only prompt", || dir.0.join("turn-started").exists());
    let queued = call(&mut peer, json!({"op":"send","thread":child,"text":"Next question"}));
    assert_eq!(queued["reply"], "queued", "{queued}");
    std::fs::write(dir.0.join("release"), "").unwrap();
    let failed = turn_events(&mut peer, child, turn).pop().unwrap();
    assert_eq!(failed["failure"]["cause"], "usage-limit", "{failed}");
    std::fs::write(dir.0.join("finding"), "Independent answer").unwrap();
    let retry = call(
        &mut peer,
        json!({"op":"send","thread":child,"retry":{"turn":turn,"repeat":true}}),
    );
    assert_eq!(retry["turn"], 3, "{retry}");
    let events = turn_events(&mut peer, child, 3);
    assert_eq!(text_of(&events), "Independent answer", "{events:?}");
    wait_until("the waiting question after Retry", || {
        resume(&mut peer, child)["turns"][3]["state"] == "done"
    });
    let record = resume(&mut peer, child);
    assert_eq!(record["turns"][2]["message"], "refused by the Model");
    assert_eq!(record["turns"][3]["message"], "Next question");
    assert_eq!(record["mode"], "read-only+never");
}
