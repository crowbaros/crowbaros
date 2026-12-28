use super::*;

fn configured(dir: &std::path::Path) -> SettingsManager {
    let mut value = two_harnesses(dir);
    let protected = &mut value["instances"][1];
    protected["kind"] = json!("opencode");
    protected["config_dir"] = json!(dir.join("protected"));
    SettingsManager::in_memory(serde_json::from_value(value).unwrap())
}

fn linked(keyring: &std::sync::Arc<MemoryKeyring>) -> (Working, String) {
    let mut work = working_on_two_harnesses(keyring, configured);
    let project = work.text("SELECT project_id FROM threads WHERE id=?1", &work.parent);
    let send = json!({"op":"send","project":project,"conversation":project,"draft_key":"proof",
        "text":"Check the proof.","cwd":work.pair.project,"mode":FULL,"instance":"secret"});
    let sent = by_person(&mut work.pair, &send);
    let thread = sent["thread"].as_str().unwrap_or_else(|| panic!("{sent}")).to_owned();
    work.opens(&thread, 1, MODEL);
    let add = json!({"op":"change-goal","version":1,"project":project,"thread":thread,
        "key":format!("{:032x}",1),"change":{"kind":"add","turn":1,"text":"Review the proof"}});
    let saved = person(&mut work.pair, &add);
    let goal = &saved["goal"]["goal"];
    assert!(goal.is_string(), "{saved}");
    work.finishes(&thread, 1);
    let next = json!({"op":"send","thread":thread,"conversation":project,"draft_key":"review",
        "expected_mode":FULL,"workspace":{"type":"root","folder":work.pair.project},
        "goal":{"goal":goal,"expected_revision":1},"text":"Check the next revision."});
    let sent = by_person(&mut work.pair, &next);
    assert_eq!(sent["turn"], 2, "{sent}");
    work.prompt_in(&thread, 2).unwrap();
    (work, thread)
}

fn set_lock(work: &mut Working, keyring: &MemoryKeyring, locked: bool) {
    keyring.set_locked(locked);
    let pair = &mut work.pair;
    pair.service.on_keyring_changed(&mut pair.log);
    let deadline = Instant::now() + LIMIT;
    loop {
        catalog::settle_instances(&mut pair.service, &mut pair.log);
        let snapshot = by_person(pair, &json!({"op":"instances"}));
        let state = &snapshot["instances"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["id"] == "secret")
            .unwrap()["state"];
        if (state == "locked") == locked {
            break;
        }
        assert!(Instant::now() < deadline, "{state}");
        std::thread::yield_now();
    }
}

fn pending(work: &mut Working, thread: &str) {
    let pair = &mut work.pair;
    pair.service.on_wake(&mut pair.log);
    let result: (Option<String>, i64) = pair
        .db
        .query_row("SELECT held, failures FROM goal_wakes", [], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })
        .unwrap();
    assert_eq!(result, (None, 0));
    assert_eq!(
        work.text("SELECT max(turn_number)||'' FROM turns WHERE thread_id=?1", thread),
        "2"
    );
}

fn done_once(work: &mut Working, thread: &str) {
    work.finishes(thread, 3);
    let calls = work.pair.harness.calls();
    let starts = calls
        .iter()
        .filter(|call| matches!(call,RecordedCall::SendPrompt{thread_id,turn:3,..} if thread_id==thread));
    assert_eq!(starts.count(), 1);
}

#[test]
fn goal_continuation_an_event_after_restart_waits_for_the_keyring() {
    let keyring = MemoryKeyring::unlocked();
    let (mut work, thread) = linked(&keyring);
    let reply = work.calls_tool(
        &thread,
        "set_wait",
        json!({"on":"file_changed","path":"proof.txt","note":"Read the proof."}),
    );
    assert_eq!(reply["ok"], true, "{reply}");
    work.finishes(&thread, 2);
    keyring.set_locked(true);
    let path = work.pair.project.join("proof.txt");
    let mut work = work.restart_as(|store, harness, fulcrum, dir, log| {
        std::fs::write(path, "Printed.").unwrap();
        let mut service = serve_two(
            store,
            harness,
            fulcrum.sock.clone(),
            &dir.0,
            configured(&dir.0),
            &keyring,
        );
        catalog::settle_instances(&mut service, log);
        service
    });
    pending(&mut work, &thread);
    assert_eq!(work.pair.count("waits WHERE pending IS NOT NULL AND held IS NULL"), 1);
    set_lock(&mut work, &keyring, false);
    assert!(work.opens(&thread, 3, MODEL).contains("proof.txt"));
    done_once(&mut work, &thread);
}

#[test]
fn goal_continuation_a_group_report_waits_for_the_keyring() {
    let keyring = MemoryKeyring::unlocked();
    let (mut work, thread) = linked(&keyring);
    let reply = work.calls_tool(&thread, "delegate", request("group", &[assign("fake")]));
    let saved = receipt(&reply);
    let child = saved["tasks"][0]["child"].as_str().unwrap_or_else(|| panic!("{saved}"));
    work.opens(child, 1, MODEL);
    work.finishes(&thread, 2);
    set_lock(&mut work, &keyring, true);
    work.finishes(child, 1);
    work.rows_until(|w| w.task_of(child) == "done");
    pending(&mut work, &thread);
    set_lock(&mut work, &keyring, false);
    assert!(work.prompt_in(&thread, 3).unwrap().contains("Answer 1"));
    done_once(&mut work, &thread);
}
