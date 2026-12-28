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

fn locked_event(keyring: &std::sync::Arc<MemoryKeyring>) -> (Working, String) {
    event_after_restart(keyring, false)
}

fn event_after_restart(keyring: &std::sync::Arc<MemoryKeyring>, process: bool) -> (Working, String) {
    let (mut work, thread) = linked(keyring);
    let reply = work.calls_tool(
        &thread,
        "set_wait",
        json!({"on":"file_changed","path":"proof.txt","note":"Read the proof."}),
    );
    assert_eq!(reply["ok"], true, "{reply}");
    work.finishes(&thread, 2);
    keyring.set_locked(true);
    if process {
        assert_eq!(
            work.pair
                .db
                .execute(
                    "UPDATE waits SET kind='process_exited',what='Printer exits',
             spec=json_object('note','Check the print job','pid',?1,'start_time',0,'goal_folder',spec->'$.goal_folder')
             WHERE kind='file_changed' AND json_type(spec,'$.goal_folder')='array'",
                    [std::process::id()],
                )
                .unwrap(),
            1
        );
    }
    let path = work.pair.project.join("proof.txt");
    let mut work = work.restart_as(|store, harness, fulcrum, dir, log| {
        std::fs::write(path, "Printed.").unwrap();
        let mut service = serve_two(
            store,
            harness,
            fulcrum.sock.clone(),
            &dir.0,
            configured(&dir.0),
            keyring,
        );
        catalog::settle_instances(&mut service, log);
        service
    });
    if process {
        work.rows_until(|w| w.pair.count("waits WHERE pending IS NOT NULL") == 1);
    }
    let watch = by_person(&mut work.pair, &json!({"op":"waits","watch":true}));
    assert_eq!(watch["waits"][0]["came"], true, "{watch}");
    pending(&mut work, &thread);
    assert_eq!(work.pair.count("waits WHERE pending IS NOT NULL AND held IS NULL"), 1);
    (work, thread)
}

#[test]
fn goal_continuation_an_event_after_restart_waits_for_the_keyring() {
    let keyring = MemoryKeyring::unlocked();
    let (mut work, thread) = locked_event(&keyring);
    std::fs::write(work.pair.project.join("proof.txt"), "Reprinted.").unwrap();
    set_lock(&mut work, &keyring, false);
    assert!(work.opens(&thread, 3, MODEL).contains("proof.txt"));
    done_once(&mut work, &thread);
    assert_eq!(
        work.pair
            .count("goal_turns WHERE dispatch_attempted AND wake_event->>'$.file.observed.bytes'=8"),
        1
    );
}

fn replace_proof(work: &Working) -> TempDir {
    let private = TempDir::new();
    let outside = private.0.join("draft");
    std::fs::write(&outside, b"private draft").unwrap();
    let link = work.pair.project.join("link");
    std::os::unix::fs::symlink(&outside, &link).unwrap();
    std::fs::rename(link, work.pair.project.join("proof.txt")).unwrap();
    private
}

#[test]
fn goal_continuation_retries_a_failed_folder_hold_without_another_event() {
    let keyring = MemoryKeyring::unlocked();
    let (mut work, thread) = linked(&keyring);
    let reply = work.calls_tool(
        &thread,
        "set_wait",
        json!({"on":"file_changed","path":"proof.txt","note":"Read the proof."}),
    );
    assert_eq!(reply["ok"], true, "{reply}");
    work.finishes(&thread, 2);
    let outside = TempDir::new();
    let path = work.pair.project.join("proof.txt");
    let db = rusqlite::Connection::open(work.pair.db.path().unwrap()).unwrap();
    let mut work = work.restart_as(|store, harness, fulcrum, dir, log| {
        std::os::unix::fs::symlink(&outside.0, path).unwrap();
        db.execute_batch(
            "CREATE TRIGGER refuse_hold BEFORE UPDATE OF held ON waits WHEN NEW.held='goal-folder'
             BEGIN SELECT RAISE(ABORT, 'full'); END;",
        )
        .unwrap();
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
    let watch = by_person(&mut work.pair, &json!({"op":"waits","watch":true}));
    assert_eq!(watch["waits"].as_array().unwrap().len(), 1);
    assert_eq!(work.pair.count("waits WHERE pending IS NULL AND held IS NULL"), 1);
    db.execute_batch("DROP TRIGGER refuse_hold").unwrap();
    let path = work.pair.project.join("proof.txt");
    std::fs::remove_file(&path).unwrap();
    std::fs::write(&path, "Another proof.").unwrap();
    work.rows_until(|w| w.pair.count("waits WHERE held='goal-folder'") == 1);
    assert_eq!(work.pair.count("goal_wakes WHERE failures=1 AND held='goal-folder'"), 1);
    assert_eq!(
        work.text("SELECT max(turn_number)||'' FROM turns WHERE thread_id=?1", &thread),
        "2"
    );
}

#[test]
fn goal_continuation_a_live_file_hold_survives_a_failed_write() {
    let keyring = MemoryKeyring::unlocked();
    let (mut work, thread) = linked(&keyring);
    let reply = work.calls_tool(
        &thread,
        "set_wait",
        json!({"on":"file_changed","path":"proof.txt","repeat":true,"note":"Read each proof."}),
    );
    assert_eq!(reply["ok"], true, "{reply}");
    work.finishes(&thread, 2);
    work.pair
        .db
        .execute_batch(
            "CREATE TRIGGER refuse_hold BEFORE UPDATE OF held ON waits WHEN NEW.held='goal-folder'
         BEGIN SELECT RAISE(ABORT, 'folder hold refused'); END;",
        )
        .unwrap();
    let _outside = replace_proof(&work);
    let log = work.pair._dir.0.join("lever.log");
    let deadline = Instant::now() + LIMIT;
    work.rows_until(|_| {
        assert!(Instant::now() < deadline, "No attempt to hold the live file event");
        std::fs::read_to_string(&log).unwrap().contains("folder hold refused")
    });
    assert_eq!(work.pair.count("waits WHERE pending IS NULL AND held IS NULL"), 1);
    work.pair.db.execute_batch("DROP TRIGGER refuse_hold").unwrap();
    work.rows_until(|w| w.pair.count("waits WHERE held='goal-folder'") == 1);
    assert_eq!(work.pair.count("goal_wakes WHERE failures=1 AND held='goal-folder'"), 1);
    assert_eq!(
        work.text("SELECT max(turn_number)||'' FROM turns WHERE thread_id=?1", &thread),
        "2"
    );
}

#[test]
fn goal_continuation_a_keyring_lock_after_claim_stops_the_prompt() {
    let keyring = MemoryKeyring::unlocked();
    let (mut work, thread) = locked_event(&keyring);
    set_lock(&mut work, &keyring, false);
    work.rows_until(|w| w.pair.count("goal_turns WHERE wake_wait IS NOT NULL") == 1);
    set_lock(&mut work, &keyring, true);
    open_on(&mut work, &thread, &thread, FULL, MODEL);
    assert!(work.prompt_in(&thread, 3).is_none());
    assert_eq!(work.pair.count("goal_turns WHERE wake_hold='goal-access' AND NOT dispatch_attempted AND wake_event->>'$.file.observed.bytes'=8"), 1);
}

fn replace_project(work: &Working) -> std::path::PathBuf {
    let path = &work.pair.project;
    let moved = path.with_file_name("saved-proof-project");
    std::fs::rename(path, &moved).unwrap();
    std::fs::create_dir(path).unwrap();
    moved
}

#[test]
fn goal_continuation_a_process_exit_keeps_the_working_folder_through_dispatch() {
    let keyring = MemoryKeyring::unlocked();
    let (mut work, thread) = event_after_restart(&keyring, true);
    set_lock(&mut work, &keyring, false);
    work.rows_until(|w| w.pair.count("goal_turns WHERE wake_wait IS NOT NULL") == 1);
    assert_eq!(
        work.pair
            .count("goal_turns WHERE wake_event->>'$.event'='process_exited'"),
        1
    );
    replace_project(&work);
    open_on(&mut work, &thread, &thread, FULL, MODEL);
    assert!(work.prompt_in(&thread, 3).is_none());
    assert_eq!(work.pair.count("goal_turns WHERE wake_hold='goal-folder' AND NOT dispatch_attempted AND wake_event->>'$.event'='process_exited'"), 1);
}

#[test]
fn goal_continuation_a_link_after_claim_stops_the_prompt() {
    let keyring = MemoryKeyring::unlocked();
    let (mut work, thread) = locked_event(&keyring);
    set_lock(&mut work, &keyring, false);
    work.rows_until(|w| w.pair.count("goal_turns WHERE wake_wait IS NOT NULL") == 1);
    let _outside = replace_proof(&work);
    open_on(&mut work, &thread, &thread, FULL, MODEL);
    assert!(work.prompt_in(&thread, 3).is_none());
    assert_eq!(work.pair.count("goal_turns WHERE wake_hold='goal-folder' AND NOT dispatch_attempted AND wake_event->>'$.file.observed.bytes'=8"), 1);
}

#[test]
fn goal_continuation_a_saved_event_cannot_reopen_an_unsafe_path_after_unlock() {
    let keyring = MemoryKeyring::unlocked();
    let (mut work, thread) = locked_event(&keyring);
    let _outside = replace_proof(&work);
    set_lock(&mut work, &keyring, false);
    work.rows_until(|w| w.pair.count("waits WHERE pending IS NOT NULL AND held IS NULL") == 0);
    assert_eq!(work.pair.count("waits WHERE held='goal-folder'"), 1);
    assert_eq!(
        work.pair.count("goal_wakes WHERE receipt->>'$.file.observed.bytes'=8"),
        1
    );
    assert_eq!(
        work.text("SELECT max(turn_number)||'' FROM turns WHERE thread_id=?1", &thread),
        "2"
    );
    assert!(
        !work
            .pair
            .harness
            .calls()
            .iter()
            .any(|call| matches!(call,RecordedCall::SendPrompt{thread_id,..} if thread_id==&thread))
    );
}

fn group(keyring: &std::sync::Arc<MemoryKeyring>) -> (Working, String, String) {
    let (mut work, thread) = linked(keyring);
    let reply = work.calls_tool(&thread, "delegate", request("group", &[assign("fake")]));
    let saved = receipt(&reply);
    let child = saved["tasks"][0]["child"].as_str().unwrap_or_else(|| panic!("{saved}"));
    work.opens(child, 1, MODEL);
    work.finishes(&thread, 2);
    (work, thread, child.to_owned())
}

#[test]
fn goal_continuation_a_group_report_waits_for_the_keyring() {
    let keyring = MemoryKeyring::unlocked();
    let (mut work, thread, child) = group(&keyring);
    set_lock(&mut work, &keyring, true);
    work.finishes(&child, 1);
    work.rows_until(|w| w.task_of(&child) == "done");
    pending(&mut work, &thread);
    set_lock(&mut work, &keyring, false);
    assert!(work.prompt_in(&thread, 3).unwrap().contains("Answer 1"));
    done_once(&mut work, &thread);
}

fn report_hold(work: &mut Working, thread: &str, child: &str) -> (Value, String) {
    let project = work.text("SELECT project_id FROM threads WHERE id=?1", thread);
    let goals = json!({"op":"project-goals","version":1,"project":project,"thread":thread});
    let row = work.row_of(thread, child);
    let page = person(&mut work.pair, &goals);
    let entry = &page["goals"][0]["continuations"][0];
    assert_eq!(entry["state"], "held", "{page}");
    (
        row["recovery"]["return_hold"].clone(),
        entry["reason"].as_str().unwrap().to_owned(),
    )
}

#[test]
fn goal_continuation_a_replaced_folder_holds_a_report_even_with_another_project_folder() {
    enum Check {
        Watch,
        OpenGoals,
        Return,
    }
    for check in [Check::Watch, Check::OpenGoals, Check::Return] {
        let keyring = MemoryKeyring::unlocked();
        let (mut work, thread, child) = group(&keyring);
        let project = work.text("SELECT project_id FROM threads WHERE id=?1", &thread);
        let other = work.pair.project.with_file_name("proof-archive");
        std::fs::create_dir(&other).unwrap();
        let add = json!({"op":"add-project-folder","project":project,"path":other});
        let reply = by_person(&mut work.pair, &add);
        assert_eq!(reply["reply"], "project-saved", "{reply}");
        let original = replace_project(&work);
        work.finishes(&child, 1);
        work.rows_until(|w| w.pair.count("goal_wakes WHERE held IS NOT NULL") == 1);
        assert_eq!(work.pair.count("goal_wakes WHERE held='goal-folder'"), 1);
        let hold = |work: &mut Working| report_hold(work, &thread, &child);
        let (reason, explanation) = hold(&mut work);
        assert_eq!(reason, "folder", "{explanation}");
        assert!(explanation.contains("original folder"), "{explanation}");
        let denied = work.brings_up(&thread, &child);
        assert_eq!(denied["reply"], "error", "{denied}");
        let path = &work.pair.project;
        std::fs::remove_dir(path).unwrap();
        std::fs::rename(original, path).unwrap();
        if !matches!(check, Check::Return) {
            if matches!(check, Check::Watch) {
                let watch = by_person(&mut work.pair, &json!({"op":"projects","watch":true}));
                assert_eq!(watch["reply"], "projects", "{watch}");
            } else {
                hold(&mut work);
            }
            let rows = work.rows_until(|w| w.pair.count("goal_wakes WHERE held='goal-folder'") == 0);
            assert!(
                rows.iter().any(|r| r["child"]["thread"] == child
                    && r["recovery"]["state"] == "held"
                    && r["recovery"]["return_hold"].is_null()),
                "{rows:?}"
            );
            let (reason, explanation) = hold(&mut work);
            assert_eq!(reason, Value::Null, "{explanation}");
            assert!(!explanation.contains("original folder"), "{explanation}");
        }
        assert_eq!(
            work.text("SELECT max(turn_number)||'' FROM turns WHERE thread_id=?1", &thread),
            "2"
        );
        let sent = work.brings_up(&thread, &child);
        assert_ne!(sent["reply"], "error", "{sent}");
        assert!(work.prompt_in(&thread, 3).unwrap().contains("Answer 1"));
        done_once(&mut work, &thread);
    }
}

#[test]
fn goal_continuation_a_group_report_names_a_removed_instance() {
    let keyring = MemoryKeyring::unlocked();
    let (mut work, thread, child) = group(&keyring);
    set_lock(&mut work, &keyring, true);
    work.finishes(&child, 1);
    work.rows_until(|w| w.task_of(&child) == "done");
    pending(&mut work, &thread);
    keyring.set_locked(false);
    let removed = by_person(&mut work.pair, &json!({"op":"remove-instance","id":"secret"}));
    assert_eq!(removed["reply"], "ok", "{removed}");
    catalog::settle_instances(&mut work.pair.service, &mut work.pair.log);
    work.pair.service.on_wake(&mut work.pair.log);
    assert_eq!(work.task_of(&child), "done");
    assert_eq!(work.pair.count("goal_wakes WHERE held='goal-access'"), 1);
    let hold = |work: &mut Working| report_hold(work, &thread, &child);
    let (reason, explanation) = hold(&mut work);
    assert_eq!(reason, "access", "{explanation}");
    assert!(explanation.contains("harness changed"), "{explanation}");
    let reply = work.brings_up(&thread, &child);
    assert_eq!(reply["reply"], "error", "{reply}");
    let add = json!({"op":"add-instance","instance":{"id":"secret","name":"Secret","kind":"opencode",
        "program":"secret","config_dir":work.pair._dir.0.join("protected"),"sensitive_env":["API_KEY"]}});
    let restored = work
        .pair
        .service
        .handle_request(PERSON, true, false, &add, &mut work.pair.log)
        .reply
        .unwrap();
    assert_eq!(restored["reply"], "instance", "{restored}");
    keyring.seed("secret", "API_KEY", "example");
    catalog::settle_instances(&mut work.pair.service, &mut work.pair.log);
    for locked in [false, true, false] {
        set_lock(&mut work, &keyring, locked);
        let (reason, explanation) = hold(&mut work);
        let expected = if locked { json!("access") } else { Value::Null };
        assert_eq!(reason, expected, "{explanation}");
        assert_eq!(explanation.contains("harness changed"), locked, "{explanation}");
    }
    assert_eq!(
        work.text("SELECT max(turn_number)||'' FROM turns WHERE thread_id=?1", &thread),
        "2"
    );
}

#[test]
fn goal_continuation_a_group_report_waits_for_new_model_settings() {
    let (mut work, thread, child) = group(&MemoryKeyring::unlocked());
    let send = json!({"op":"send","text":"Another job","cwd":work.pair.project,"mode":FULL,"instance":"secret"});
    let reply = by_person(&mut work.pair, &send);
    let other = reply["thread"].as_str().unwrap_or_else(|| panic!("{reply}"));
    work.opens(other, 1, MODEL);
    let enable = json!({"op":"set-free-models","instance":"secret","enabled":true});
    let reply = by_person(&mut work.pair, &enable);
    assert_eq!(reply["reply"], "free-models", "{reply}");
    work.finishes(&child, 1);
    work.rows_until(|w| w.task_of(&child) == "done");
    pending(&mut work, &thread);
    work.finishes(other, 1);
    assert!(work.opens(&thread, 3, MODEL).contains("Answer 1"));
    done_once(&mut work, &thread);
}

#[test]
fn goal_continuation_a_person_cannot_release_a_denied_report() {
    let (mut work, thread, child) = group(&MemoryKeyring::unlocked());
    work.pair
        .db
        .execute(
            "INSERT INTO requests (id,thread_id,turn_number,kind,title,answers,state,answer,seq)
         VALUES ('decision',?1,1,'request_secret','Publish','[]','answered','declined',1)",
            [&child],
        )
        .unwrap();
    work.finishes(&child, 1);
    work.rows_until(|w| w.pair.count("goal_wakes WHERE held='goal-denied'") == 1);
    let before = work.row_of(&thread, &child);
    assert_eq!(before["recovery"]["return_hold"], "declined", "{before}");
    let reply = work.brings_up(&thread, &child);
    assert_eq!(reply["reply"], "error", "{reply}");
    assert!(
        reply["message"].as_str().is_some_and(|m| m.contains("declined")),
        "{reply}"
    );
    work.pair.service.on_wake(&mut work.pair.log);
    assert_eq!(work.row_of(&thread, &child)["recovery"], before["recovery"]);
    assert_eq!(work.pair.count("goal_wakes WHERE held='goal-denied'"), 1);
    assert_eq!(
        work.text("SELECT max(turn_number)||'' FROM turns WHERE thread_id=?1", &thread),
        "2"
    );
}
