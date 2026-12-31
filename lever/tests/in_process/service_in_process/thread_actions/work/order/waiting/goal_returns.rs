mod alternatives;
mod integration;

use super::*;

mod admission;

fn configured(dir: &std::path::Path) -> SettingsManager {
    let mut value = two_harnesses(dir);
    let protected = &mut value["instances"][1];
    protected["kind"] = json!("opencode");
    protected["config_dir"] = json!(dir.join("protected"));
    SettingsManager::in_memory(serde_json::from_value(value).unwrap())
}

fn linked(keyring: &std::sync::Arc<MemoryKeyring>) -> (Working, String) {
    start_linked(working_on_two_harnesses(keyring, configured), "secret")
}

fn start_linked(work: Working, instance: &str) -> (Working, String) {
    start_in(work, instance, false)
}

fn start_in(mut work: Working, instance: &str, copy: bool) -> (Working, String) {
    let project = work.text("SELECT project_id FROM threads WHERE id=?1", &work.parent);
    let mut send = json!({"op":"send","project":project,"conversation":project,"draft_key":"proof",
        "text":"Check the proof.","cwd":work.pair.project,"mode":FULL,"instance":instance});
    let workspace = if copy {
        let made = by_person(
            &mut work.pair,
            &json!({"op":"create-project-copy","project":project,"key":"proof"}),
        );
        assert_eq!(made["reply"], "project-copy", "{made}");
        let id = &made["copy"]["id"];
        let path = &made["copy"]["working"]["path"];
        send["cwd"] = path.clone();
        send["workspace"] = json!({"type":"existing_copy","id":id});
        json!({"type":"existing_copy","id":id,"path":path})
    } else {
        json!({"type":"root","folder":work.pair.project})
    };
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
        "expected_mode":FULL,"workspace":workspace,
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
    event_in(keyring, false, false)
}

fn event_in(keyring: &std::sync::Arc<MemoryKeyring>, process: bool, copy: bool) -> (Working, String) {
    let (mut work, thread) = start_in(working_on_two_harnesses(keyring, configured), "secret", copy);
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
    let cwd = work.text("SELECT cwd FROM threads WHERE id=?1", &thread);
    let path = std::path::Path::new(&cwd).join("proof.txt");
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
fn a_goal_reminder_keeps_its_access_choice_and_folder_checks_after_restart() {
    for (copy, changed) in [(false, false), (true, false), (false, true)] {
        let keyring = MemoryKeyring::unlocked();
        let (mut work, thread) = event_in(&keyring, false, copy);
        work.pair
            .db
            .execute("UPDATE threads SET mode='auto' WHERE id=?1", [&thread])
            .unwrap();
        work.pair
            .db
            .execute("UPDATE goal_wakes SET mode='auto' WHERE wait_id IS NOT NULL", [])
            .unwrap();
        set_lock(&mut work, &keyring, false);
        work.rows_until(|w| w.pair.count("goal_turns WHERE wake_wait IS NOT NULL") == 1);
        open_on(&mut work, &thread, &thread, "auto", MODEL);
        work.pair.selected(HarnessEvent::ModeSetFailed {
            thread_id: thread.clone(),
            turn: Some(3),
            message: "Auto disabled.".into(),
        });
        let request = work.text(
            "SELECT id FROM requests WHERE thread_id=?1 AND kind='choose-access' AND state='waiting'",
            &thread,
        );
        let mut work = work.restart_as(|store, harness, fulcrum, dir, log| {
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
        if changed {
            replace_project(&work);
        }
        let reply = person(
            &mut work.pair,
            &json!({"op":"answer","thread":thread,"request":request,"answer":"plan"}),
        );
        assert_eq!(reply["reply"], "ok", "{reply}");
        open_on(&mut work, &thread, &thread, "plan", MODEL);
        let prompt = work.prompt_in(&thread, 3);
        if changed {
            assert!(prompt.is_none());
            assert_eq!(
                work.pair
                    .count("goal_turns WHERE wake_hold='goal-folder' AND NOT dispatch_attempted"),
                1
            );
        } else {
            assert!(prompt.is_some());
            assert_eq!(
                work.pair
                    .count("goal_turns WHERE wake_mode='plan' AND dispatch_attempted AND wake_wait IS NOT NULL"),
                1
            );
            done_once(&mut work, &thread);
        }
    }
}

#[test]
fn an_unanswered_sign_in_check_after_a_goal_claim_lets_the_turn_finish() {
    for (id, initial, expected) in [
        ("local-only", InstanceState::SignedIn, "sign-in-unknown"),
        ("work", InstanceState::NotSignedIn, "not-signed-in"),
    ] {
        let extra = vec![json!({"id":id,"name":"Work","kind":"claude-code","program":"example"})];
        let (mut pair, gate) = Pair::during_startup_check(FULL, initial, extra);
        gate.release();
        catalog::settle_instances(&mut pair.service, &mut pair.log);
        pair.harness.send_models_to_the_asker();
        offer_model(&mut pair, id, MODEL);
        let working = Working {
            parent: pair.caller.clone(),
            child: pair.caller.clone(),
            pair,
        };
        let (mut work, thread) = start_linked(working, id);
        let reply = work.calls_tool(
            &thread,
            "set_wait",
            json!({"on":"file_changed","path":"proof.txt","note":"Read the proof."}),
        );
        assert_eq!(reply["ok"], true);
        work.finishes(&thread, 2);
        work.pair.harness.mark_exited(&thread);
        work.pair.service.on_wake(&mut work.pair.log);
        std::fs::write(work.pair.project.join("proof.txt"), "Printed.").unwrap();
        work.rows_until(|w| w.pair.count("goal_turns WHERE wake_wait IS NOT NULL") == 1);
        work.pair.start_gated_probe(&gate, InstanceState::SignInUnknown);
        gate.release();
        catalog::settle_instances(&mut work.pair.service, &mut work.pair.log);
        let status = person(&mut work.pair, &json!({"op":"status"}));
        assert_eq!(status["harnesses"][1]["state"], expected);
        open_on(&mut work, &thread, &thread, FULL, MODEL);
        let prompt = work.prompt_in(&thread, 3);
        assert_eq!(work.pair.count("goal_turns WHERE wake_hold='goal-access'"), 0);
        assert!(prompt.unwrap().contains("proof.txt"));
        done_once(&mut work, &thread);
    }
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
    let (mut work, thread) = event_in(&keyring, true, false);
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

fn decline_request(work: &Working, child: &str) {
    work.pair
        .db
        .execute(
            "INSERT INTO requests (id,thread_id,turn_number,kind,title,answers,state,answer,seq)
         VALUES ('decision',?1,1,'request_secret','Publish','[]','answered','declined',1)",
            [child],
        )
        .unwrap();
}

#[test]
fn goal_continuation_a_person_cannot_release_a_denied_report() {
    let (mut work, thread, child) = group(&MemoryKeyring::unlocked());
    decline_request(&work, &child);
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

fn claimed_reader() -> (Working, String, String) {
    let (mut work, thread) = start_linked(parent_on(HarnessKind::OpenCode, FULL), "fake");
    let (reader, _) = work.child_of(&thread, "read", &asks("codex", "commands"));
    let (part, _) = work.child_of(&reader, "part", &assign("codex"));
    work.finishes(&thread, 2);
    work.finishes(&reader, 1);
    work.finishes(&part, 1);
    work.rows_until(|w| w.pair.count("goal_turns WHERE assignment IS NOT NULL AND wake_turn=1") == 1);
    assert_eq!(work.turn_state(&reader, 2), "working");
    work.pair.harness.take_calls();
    (work, thread, reader)
}

#[test]
fn a_promoted_reader_rechecks_its_session_and_receives_its_claimed_report_once() {
    for changed in [false, true] {
        let (mut work, _, reader) = claimed_reader();
        let task = work.task_id(&reader);
        open_on(&mut work, &reader, &reader, "read-only+never", "gpt");
        let pair = &mut work.pair;
        pair.service.start_prompt_checks_for_test(&mut pair.log);
        let old = pair
            .service
            .hold_prompt_folder_for_test(&reader)
            .expect("an assignment folder check");
        old(&mut pair.service);
        pair.service.expire_project_checks_for_test();
        let promoted = by_person(pair, &json!({"op":"promote","thread":reader,"task":task}));
        assert_eq!(promoted["reply"], "ok", "{promoted}");
        if changed {
            pair.harness.set_session_mode(&reader, FULL);
        }
        let prompt = work.prompt_in(&reader, 2);
        if changed {
            assert!(prompt.is_none());
            assert_eq!(work.turn_state(&reader, 2), "failed");
        } else {
            let prompt = prompt.expect("the independent reader receives the report");
            assert!(prompt.contains("Answer 1 of"), "{prompt}");
        }
        work.rows_until(|_| true);
        assert_eq!(
            work.pair
                .harness
                .calls()
                .iter()
                .filter(|call| matches!(call, RecordedCall::SendPrompt {thread_id,turn:2,..} if thread_id==&reader))
                .count(),
            usize::from(!changed)
        );
    }
}

#[test]
fn project_capacity_a_delegate_reclaims_its_place_before_its_return_prompt_is_sent() {
    let (mut work, thread, reader) = claimed_reader();
    let project = work.text("SELECT project_id FROM threads WHERE id=?1", &thread);
    let query = json!({"op":"project-goals","version":1,"project":project,"thread":thread});
    let before = person(&mut work.pair, &query);
    let waiting = &before["capacity"];
    assert_eq!(waiting["running"], 0, "{waiting}");
    assert_eq!(waiting["waiting"], 1);
    assert_eq!(waiting["waiting_with_place"], 1);
    assert_eq!(
        waiting["tasks"][0]["waiting_for"],
        "Holding a project place · Waiting to start"
    );
    work.opens(&reader, 2, "gpt");
    let after = person(&mut work.pair, &query);
    let running = &after["capacity"];
    assert_eq!(running["running"], 1, "{running}");
    assert_eq!(running["waiting"], 0);
    assert_eq!(running["tasks"][0]["task"], waiting["tasks"][0]["task"]);
    assert!(running["tasks"][0].get("waiting_for").is_none());
}

#[test]
fn project_capacity_an_unsaved_return_is_waiting_for_storage() {
    let (mut work, thread, reader) = claimed_reader();
    let project = work.text("SELECT project_id FROM threads WHERE id=?1", &thread);
    let query = json!({"op":"project-goals","version":1,"project":project,"thread":thread});
    work.pair
        .db
        .execute_batch(
            "CREATE TRIGGER deny_ending BEFORE UPDATE OF state ON turns WHEN NEW.state != 'working'
         BEGIN SELECT RAISE(ABORT,'full'); END;
         CREATE TRIGGER lose_prompt_receipt BEFORE UPDATE OF prompted ON turns
         WHEN NEW.prompted AND NOT OLD.prompted BEGIN SELECT RAISE(ABORT,'lost'); END;",
        )
        .unwrap();
    work.opens(&reader, 2, "gpt");
    assert_eq!(person(&mut work.pair, &query)["capacity"]["running"], 1);
    work.pair.harness.push_event(HarnessEvent::PromptFinished {
        thread_id: reader.clone(),
        turn: 2,
        outcome: TurnOutcome::Done,
    });
    work.pair.service.on_harness_readable(&mut work.pair.log);
    assert_eq!(work.turn_state(&reader, 2), "working");
    let page = person(&mut work.pair, &query);
    let capacity = &page["capacity"];
    assert_eq!(capacity["waiting_with_place"], 1, "{page}");
    assert_eq!(
        capacity["tasks"][0]["waiting_for"],
        "Holding a project place · Saving the result"
    );
    work.pair
        .db
        .execute_batch("DROP TRIGGER deny_ending; DROP TRIGGER lose_prompt_receipt")
        .unwrap();
    work.rows_until(|w| w.turn_state(&reader, 2) == "done");
    assert_eq!(person(&mut work.pair, &query)["capacity"]["waiting_with_place"], 0);
}

#[test]
fn project_capacity_a_delayed_report_does_not_hide_the_dispatched_return() {
    let (mut work, thread, reader) = claimed_reader();
    let project = work.text("SELECT project_id FROM threads WHERE id=?1", &thread);
    let query = json!({"op":"project-goals","version":1,"project":project,"thread":thread});
    work.pair
        .db
        .execute_batch(
            "CREATE TRIGGER lose_prompt_receipt BEFORE UPDATE OF prompted ON turns
         WHEN NEW.prompted AND NOT OLD.prompted BEGIN SELECT RAISE(ABORT,'lost'); END;",
        )
        .unwrap();
    work.opens(&reader, 2, "gpt");
    assert_eq!(
        work.text(
            "SELECT prompted||'' FROM turns WHERE thread_id=?1 AND turn_number=2",
            &reader
        ),
        "0"
    );
    let before = person(&mut work.pair, &query);
    assert_eq!(before["capacity"]["running"], 1, "{before}");
    work.pair.harness.report_own_turns();
    work.pair.harness.push_event(HarnessEvent::OwnTurnBegan {
        thread_id: reader.clone(),
        message: String::new(),
        source: crowbar_lever::harness::OwnTurnSource::Report {
            turn: 1,
            reference: "report-1".into(),
        },
    });
    work.pair.service.on_harness_readable(&mut work.pair.log);
    assert_eq!(work.turn_state(&reader, 3), "working");
    assert_eq!(work.turn_state(&reader, 2), "working");
    let during = person(&mut work.pair, &query);
    assert_eq!(during["capacity"]["running"], 1, "{during}");
    assert_eq!(during["capacity"]["waiting"], 0);
    assert_eq!(
        during["capacity"]["tasks"][0]["task"],
        before["capacity"]["tasks"][0]["task"]
    );
    work.pair.harness.push_event(HarnessEvent::OwnTurnFinished {
        thread_id: reader.clone(),
        outcome: TurnOutcome::Done,
    });
    work.pair.service.on_harness_readable(&mut work.pair.log);
    assert_eq!(work.turn_state(&reader, 3), "done");
    let after = person(&mut work.pair, &query);
    assert_eq!(after["capacity"]["running"], 1, "{after}");
    assert_eq!(after["capacity"]["waiting"], 0);
}

#[test]
fn goal_continuation_a_read_only_child_receives_only_its_own_return_and_marks_the_attempt_before_sending() {
    let (mut work, thread, reader) = claimed_reader();
    let project = work.text("SELECT project_id FROM threads WHERE id=?1", &thread);
    work.pair
        .db
        .execute_batch(
            "CREATE TRIGGER lose_prompt_receipt BEFORE UPDATE OF prompted ON turns
         WHEN NEW.prompted AND NOT OLD.prompted BEGIN SELECT RAISE(ABORT,'lost'); END;",
        )
        .unwrap();
    let prompt = work.opens(&reader, 2, "gpt");
    assert!(
        prompt.contains("Answer 1 of") && prompt.contains("Continue only your assignment."),
        "{prompt}"
    );
    assert!(
        !prompt.contains("Review the proof") && !prompt.contains("Check the next revision."),
        "{prompt}"
    );
    assert_eq!(
        work.pair
            .count("goal_turns WHERE assignment IS NOT NULL AND wake_turn=1 AND dispatch_attempted"),
        1
    );
    assert_eq!(
        work.text(
            "SELECT prompted||'' FROM turns WHERE thread_id=?1 AND turn_number=2",
            &reader
        ),
        "0"
    );
    let mut work = work.restart_with_every_harness(HarnessKind::OpenCode);
    let page = person(
        &mut work.pair,
        &json!({"op":"project-goals","version":1,"project":project,"thread":thread}),
    );
    let entries = page["goals"][0]["continuations"]
        .as_array()
        .unwrap_or_else(|| panic!("{page}"));
    assert!(
        entries.iter().any(|r| r["thread"] == reader
            && r["return_turn"] == 2
            && r["reason"].as_str().is_some_and(|s| s.contains("may have reached"))),
        "{entries:?}"
    );
    assert!(
        !work
            .pair
            .harness
            .calls()
            .iter()
            .any(|c| matches!(c, RecordedCall::SendPrompt {thread_id,..} if thread_id==&reader))
    );
}

#[test]
fn goal_continuation_a_refusal_after_claim_holds_a_read_only_childs_report() {
    let (mut work, _, reader) = claimed_reader();
    decline_request(&work, &reader);
    open_on(&mut work, &reader, &reader, "read-only+never", "gpt");
    assert!(work.prompt_in(&reader, 2).is_none());
    assert_eq!(
        work.pair
            .count("goal_turns WHERE wake_hold='goal-denied' AND NOT dispatch_attempted"),
        1
    );
}

#[test]
fn goal_continuation_a_later_message_precedes_a_read_only_childs_claimed_report() {
    let (mut work, _, reader) = claimed_reader();
    work.pair.harness.set_decline_steer(true);
    let queued = person(
        &mut work.pair,
        &json!({"op":"send","thread":reader,"text":"Wait for my notes."}),
    );
    assert_eq!(queued["reply"], "queued", "{queued}");
    open_on(&mut work, &reader, &reader, "read-only+never", "gpt");
    assert!(work.prompt_in(&reader, 2).is_none());
    assert_eq!(
        work.pair
            .count("goal_turns WHERE wake_hold='goal-message' AND NOT dispatch_attempted"),
        1
    );
}

#[test]
fn goal_continuation_a_read_only_child_rechecks_the_project_before_dispatch() {
    for remove in [true, false] {
        let (mut work, thread, reader) = claimed_reader();
        let project = work.text("SELECT project_id FROM threads WHERE id=?1", &thread);
        if remove {
            let removed = by_person(&mut work.pair, &json!({"op":"remove-project","project":project}));
            assert_eq!(removed["reply"], "ok", "{removed}");
        } else {
            replace_project(&work);
        }
        open_on(&mut work, &reader, &reader, "read-only+never", "gpt");
        assert!(work.prompt_in(&reader, 2).is_none(), "removed {remove}");
        assert_eq!(
            work.pair
                .count("goal_turns WHERE wake_hold='goal-folder' AND NOT dispatch_attempted"),
            1,
            "removed {remove}"
        );
    }
}

#[test]
fn goal_continuation_opening_goals_rechecks_all_the_owners_held_reports() {
    let (mut work, thread) = linked(&MemoryKeyring::unlocked());
    let project = work.text("SELECT project_id FROM threads WHERE id=?1", &thread);
    let (first, _) = work.child_of(&thread, "first", &assign("fake"));
    let (second, _) = work.child_of(&thread, "second", &assign("fake"));
    work.finishes(&thread, 2);
    let original = replace_project(&work);
    work.finishes(&first, 1);
    work.finishes(&second, 1);
    let held = "goal_wakes WHERE held='goal-folder'";
    work.rows_until(|w| w.pair.count(held) == 2);
    std::fs::remove_dir(&work.pair.project).unwrap();
    std::fs::rename(original, &work.pair.project).unwrap();
    let page = person(
        &mut work.pair,
        &json!({"op":"project-goals","version":1,"project":project,"thread":thread}),
    );
    assert_eq!(page["goals"][0]["continuations"].as_array().unwrap().len(), 2, "{page}");
    work.pair.harness.take_calls();
    work.rows_until(|w| w.pair.count(held) == 0);
    assert_eq!(work.pair.count("task_groups WHERE delivery='held'"), 2);
    assert_eq!(
        work.text("SELECT max(turn_number)||'' FROM turns WHERE thread_id=?1", &thread),
        "2"
    );
}

#[test]
fn goal_continuation_a_copy_replaced_after_claim_keeps_the_reason_for_withholding_the_return() {
    let keyring = MemoryKeyring::unlocked();
    let (mut work, thread) = event_in(&keyring, false, true);
    set_lock(&mut work, &keyring, false);
    work.rows_until(|w| {
        w.pair
            .count("goal_turns WHERE wake_wait IS NOT NULL AND copy_id IS NOT NULL")
            == 1
    });
    let cwd = std::path::PathBuf::from(work.text("SELECT cwd FROM threads WHERE id=?1", &thread));
    std::fs::rename(&cwd, cwd.with_file_name("saved-working-copy")).unwrap();
    std::fs::create_dir(&cwd).unwrap();
    open_on(&mut work, &thread, &thread, FULL, MODEL);
    assert!(work.prompt_in(&thread, 3).is_none());
    assert_eq!(
        work.pair
            .count("goal_turns WHERE wake_hold='goal-folder' AND NOT dispatch_attempted AND wake_wait IS NOT NULL"),
        1
    );
}

#[test]
fn goal_continuation_declined_interrupted_work_remains_held_after_the_parent_reads_it() {
    let (mut work, thread) = start_linked(parent_on(HarnessKind::OpenCode, FULL), "fake");
    let steps = [
        assign("fake"),
        asks("codex", "commands"),
        step("fake", "Check the final proof", &[2]),
    ];
    let result = receipt(&work.calls_tool(&thread, "delegate", request("group", &steps)));
    let child = result["tasks"][0]["child"]
        .as_str()
        .unwrap_or_else(|| panic!("{result}"));
    let other = result["tasks"][1]["child"]
        .as_str()
        .unwrap_or_else(|| panic!("{result}"));
    work.opens(child, 1, MODEL);
    work.opens(other, 1, "gpt");
    decline_request(&work, child);
    work.breaks_off(other, 1);
    work.breaks_off(child, 1);
    let (read, _) = work.reads(&thread, child);
    assert_eq!(read["state"], "interrupted", "{read}");
    work.finishes(&thread, 2);
    assert_eq!(
        work.pair
            .count("tasks WHERE state='interrupted' AND read_turn=2 AND return_turn IS NULL"),
        1
    );
    let before = work.row_of(&thread, child);
    assert_eq!(
        work.pair.count("tasks WHERE ended_at IS NULL AND child_thread IS NULL"),
        1,
        "{result}"
    );
    let reply = work.brings_up(&thread, child);
    assert_eq!(reply["reply"], "error", "{reply} {before}");
    assert_eq!(before["recovery"]["return_hold"], "declined", "{before}");
    assert_eq!(work.row_of(&thread, child)["recovery"], before["recovery"]);
    assert_eq!(
        work.pair.count("tasks WHERE ended_at IS NULL AND child_thread IS NULL"),
        1
    );
    assert_eq!(work.pair.count("goal_turns WHERE wake_turn=2"), 0);
    let project = work.text("SELECT project_id FROM threads WHERE id=?1", &thread);
    let page = person(
        &mut work.pair,
        &json!({"op":"project-goals","version":1,"thread":thread,"project":project}),
    );
    let entries = page["goals"][0]["continuations"].as_array().unwrap();
    let item = entries
        .iter()
        .find(|item| item["task"] == result["tasks"][0]["task"])
        .unwrap_or_else(|| panic!("{page}"));
    assert!(item["reason"].as_str().unwrap().contains("declined"), "{item}");
    let corrected = person(
        &mut work.pair,
        &json!({"op":"change-goal","version":1,"project":project,"thread":thread,"key":format!("{:032x}",12),
            "change":{"kind":"correct","goal":page["goals"][0]["goal"],"expected_revision":1,"text":"Prepare a digital proof"}}),
    );
    assert_eq!(corrected["goal"]["revision"], 2, "{corrected}");
    let page = person(
        &mut work.pair,
        &json!({"op":"project-goals","version":1,"thread":thread,"project":project}),
    );
    let item = page["goals"][0]["continuations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["task"] == result["tasks"][0]["task"])
        .unwrap_or_else(|| panic!("{page}"));
    let reason = item["reason"].as_str().unwrap().to_ascii_lowercase();
    assert_eq!(reason.matches("earlier instructions").count(), 1, "{item}");
}

#[test]
fn goal_continuation_reading_a_declined_interruption_releases_only_the_other_reports() {
    for (report, ends_later) in [("group", false), ("group", true), ("each", false), ("each", true)] {
        let (mut work, thread) = start_linked(parent_on(HarnessKind::OpenCode, FULL), "fake");
        let (middle, _) = work.child_of(&thread, "middle", &assign("fake"));
        let mut group = request("proof", &[assign("fake"), assign("fake")]);
        group["report"] = json!(report);
        let given = receipt(&work.calls_tool(&middle, "delegate", group));
        let [whole, broken] = [0, 1].map(|n| {
            let child = given["tasks"][n]["child"].as_str().unwrap();
            work.opens(child, 1, MODEL);
            child
        });
        if !ends_later {
            work.finishes(whole, 1);
        }
        decline_request(&work, broken);
        work.breaks_off(broken, 1);
        assert_eq!(work.reads(&middle, broken).0["state"], "interrupted");
        work.finishes(&middle, 1);
        if ends_later {
            work.finishes(whole, 1);
        }
        work.rows_until(|w| {
            w.pair.count("goal_wakes WHERE held='goal-denied'") == 1
                || w.pair.count("goal_turns WHERE assignment IS NOT NULL AND wake_turn=1") == 1
        });
        assert_eq!(
            work.pair.count("goal_wakes WHERE held='goal-denied'"),
            0,
            "{report} {ends_later}"
        );
        let prompt = work.prompt_in(&middle, 2).unwrap();
        let results = prompt.lines().find(|line| line.starts_with('[')).unwrap();
        let evidence: Vec<Value> = serde_json::from_str(results).unwrap();
        assert_eq!(evidence.len(), 1, "{prompt}");
        assert_eq!(evidence[0]["id"], work.task_id(whole));
        assert_eq!(evidence[0]["answer"], format!("Answer 1 of {whole}."));
        assert!(prompt.contains(&work.task_id(broken)), "{prompt}");
        work.finishes(&middle, 2);
        assert_eq!(work.task_of(&middle), "done");
        assert_eq!(work.brings_up(&middle, broken)["reply"], "error");
        assert_eq!(
            work.pair
                .count("tasks WHERE state='interrupted' AND read_turn=1 AND return_turn IS NULL"),
            1
        );
    }
}

fn review_child(work: &mut Working, thread: &str, copy: bool) -> String {
    if copy {
        let path = work.text("SELECT cwd FROM threads WHERE id=?1", thread);
        super::super::super::copies::reads_models(&mut work.pair, std::path::Path::new(&path));
    }
    work.child_of(thread, "review", &assign("fake")).0
}

#[test]
fn goal_continuation_a_shared_copy_follows_the_assignment_through_its_own_wait() {
    let (mut work, thread) = start_in(
        working_on_two_harnesses(&MemoryKeyring::unlocked(), configured),
        "secret",
        true,
    );
    let child = review_child(&mut work, &thread, true);
    let copy = work.text("SELECT copy_id FROM threads WHERE id=?1", &thread);
    assert_eq!(
        work.text("SELECT goal_copy_id FROM tasks WHERE child_thread=?1", &child),
        copy
    );
    assert_eq!(work.pair.count("threads WHERE copy_id IS NOT NULL"), 1);
    let reply = work.calls_tool(
        &child,
        "set_wait",
        json!({"on":"file_changed","path":"proof.txt","note":"Read the proof."}),
    );
    assert_eq!(reply["ok"], true, "{reply}");
    let cwd = work.text("SELECT cwd FROM threads WHERE id=?1", &child);
    let project = work.text("SELECT project_id FROM threads WHERE id=?1", &thread);
    let query = json!({"op":"project-goals","version":1,"thread":thread,"project":project});
    let waiting = person(&mut work.pair, &query);
    work.finishes(&child, 1);
    std::fs::write(std::path::Path::new(&cwd).join("proof.txt"), "Printed.").unwrap();
    work.rows_until(|w| w.pair.count("goal_turns WHERE wake_wait IS NOT NULL") == 1);
    let prompt = work.prompt_in(&child, 2).unwrap();
    work.finishes(&child, 2);
    let page = person(&mut work.pair, &query);
    assert!(
        prompt
            .lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .any(|value| value["copy"] == copy && value["folder"] == cwd && value["assignment"].is_string()),
        "{prompt}"
    );
    let saved = waiting["goals"][0]["continuations"].as_array().unwrap();
    assert!(
        saved.iter().any(|item| item["copy"] == copy
            && item["thread"] == child
            && item["folder"] == cwd
            && item["wait"].is_string()),
        "{waiting}"
    );
    let entries = page["goals"][0]["continuations"].as_array().unwrap();
    assert!(
        entries.iter().any(|item| item["copy"] == copy
            && item["reason"].as_str().unwrap().contains("copy")
            && item["thread"] == child
            && item["return_turn"] == 2
            && item["folder"] == cwd),
        "{page}"
    );
}

#[test]
fn goal_continuation_an_archived_owner_blocks_a_claimed_reader_at_the_project() {
    let (mut work, thread, reader) = claimed_reader();
    assert_eq!(
        work.pair
            .db
            .execute("UPDATE threads SET archived=1 WHERE id=?1", [thread])
            .unwrap(),
        1
    );
    open_on(&mut work, &reader, &reader, "read-only+never", "gpt");
    assert!(work.prompt_in(&reader, 2).is_none());
    assert_eq!(
        work.pair
            .count("goal_turns WHERE wake_hold='goal-folder' AND NOT dispatch_attempted"),
        1
    );
}

#[test]
fn goal_continuation_changed_harness_settings_hold_the_claimed_report_for_access() {
    for copy in [false, true] {
        let keyring = MemoryKeyring::unlocked();
        let (mut work, thread) = start_in(working_on_two_harnesses(&keyring, configured), "secret", copy);
        let child = review_child(&mut work, &thread, copy);
        work.finishes(&thread, 2);
        set_lock(&mut work, &keyring, true);
        work.finishes(&child, 1);
        work.rows_until(|w| w.task_of(&child) == "done");
        pending(&mut work, &thread);
        set_lock(&mut work, &keyring, false);
        work.rows_until(|w| w.pair.count("goal_turns WHERE wake_turn=2") == 1);
        open_on(&mut work, &thread, &thread, FULL, MODEL);
        let changed = by_person(
            &mut work.pair,
            &json!({"op":"set-free-models","instance":"secret","enabled":true}),
        );
        assert_eq!(changed["reply"], "free-models", "{changed}");
        assert!(work.prompt_in(&thread, 3).is_none(), "{copy}");
        assert_eq!(work.turn_state(&thread, 3), "failed");
        assert_eq!(
            work.pair
                .count("goal_turns WHERE wake_turn=2 AND wake_hold='goal-access' AND NOT dispatch_attempted"),
            1,
            "{copy}"
        );
    }
}

#[test]
fn group_pause_checks_the_assignment_again_before_a_goal_wait_dispatches() {
    resume_goal_wait(true, WaitTiming::Claimed);
}

#[test]
fn group_pause_rechecks_a_goal_wait_that_fires_while_paused() {
    resume_goal_wait(true, WaitTiming::WhilePaused);
}

#[test]
fn group_pause_releases_a_valid_goal_wait_once() {
    resume_goal_wait(false, WaitTiming::Claimed);
}

#[test]
fn group_pause_keeps_a_due_goal_wait_attached_when_its_prompt_ends() {
    resume_goal_wait(false, WaitTiming::BeforeTurnEnds);
}

#[test]
fn group_pause_checks_a_due_goal_wait_when_its_prompt_ends() {
    resume_goal_wait(true, WaitTiming::BeforeTurnEnds);
}

#[test]
fn group_pause_holds_a_deadline_reached_in_the_wake_that_finishes_the_assignment() {
    for revoke in [false, true] {
        resume_goal_wait(revoke, WaitTiming::SameWake);
    }
}

enum WaitTiming {
    Claimed,
    WhilePaused,
    BeforeTurnEnds,
    SameWake,
}

fn resume_goal_wait(revoke: bool, timing: WaitTiming) {
    let claimed = matches!(timing, WaitTiming::Claimed);
    let clock = matches!(timing, WaitTiming::SameWake);
    let finishes_paused = clock || matches!(timing, WaitTiming::BeforeTurnEnds);
    let (mut work, parent) = start_linked(parent_on(HarnessKind::OpenCode, FULL), "fake");
    let (middle, _) = work.child_of(&parent, "middle", &assign("fake"));
    let group = work.row_of(&parent, &middle)["group"].clone();
    if !finishes_paused {
        work.child_of(&middle, "index", &assign("fake"));
    }
    let reply = work.calls_tool(
        &middle,
        "set_wait",
        if clock {
            json!({"on":"time","in_minutes":60,"note":"Check this chapter."})
        } else {
            json!({"on":"file_changed","path":"chapter.txt","note":"Check this chapter."})
        },
    );
    assert_eq!(reply["ok"], true, "{reply}");
    if !finishes_paused {
        work.finishes(&middle, 1);
    }
    let wake = |w: &Working| std::fs::write(w.pair.project.join("chapter.txt"), "Ready.").unwrap();
    if claimed {
        work.pair.harness.hold_next_prompt_check();
        wake(&work);
        work.rows_until(|w| {
            w.pair
                .harness
                .calls()
                .iter()
                .any(|c| matches!(c, RecordedCall::PromptCheck { turn: 2 }))
        });
        assert_eq!(work.pair.count("goal_turns WHERE wake_wait IS NOT NULL"), 1);
    }
    let control = |op: &str| json!({"op":op,"thread":parent,"group":group});
    let pause = by_person(&mut work.pair, &control("pause-group"));
    assert_eq!(pause["reply"], "ok", "{pause}");
    if !claimed {
        if clock {
            assert_eq!(
                work.pair
                    .db
                    .execute("UPDATE waits SET next_at=1 WHERE thread_id=?1", [&middle])
                    .unwrap(),
                1
            );
        } else {
            wake(&work);
            work.rows_until(|w| w.pair.count("waits WHERE pending IS NOT NULL") == 1);
        }
        if finishes_paused {
            work.finishes(&middle, 1);
            work.rows_until(|_| true);
            assert_eq!(work.row_of(&parent, &middle)["state"], "working");
        }
        assert_eq!(work.pair.count("goal_turns WHERE wake_wait IS NOT NULL"), 0);
    }
    let pair = &mut work.pair;
    if revoke {
        let rules = json!({"op":"set-project-delegation","expected":[],
            "projects":[{"folder":pair.project,"allowed":["codex"]}]});
        assert_eq!(by_person(pair, &rules)["reply"], "ok");
    }
    if claimed {
        pair.harness.push_event(HarnessEvent::PromptAccessReady {
            thread_id: middle.clone(),
            session_id: middle.clone(),
            turn: 2,
        });
        pair.service.on_harness_readable(&mut pair.log);
    }
    let resumed = by_person(pair, &control("resume-group"));
    assert_eq!(resumed["reply"], "ok", "{resumed}");
    assert_eq!(work.prompt_in(&middle, 2).is_some(), !revoke);
    assert_eq!(work.turn_state(&middle, 2), if revoke { "failed" } else { "working" });
    if revoke {
        assert_eq!(
            work.pair
                .count("goal_turns WHERE wake_wait IS NOT NULL AND wake_hold='goal-access' AND NOT dispatch_attempted"),
            1
        );
    }
    assert_eq!(
        work.pair
            .harness
            .calls()
            .iter()
            .filter(|c| matches!(c, RecordedCall::SendPrompt { thread_id, turn: 2, .. } if thread_id == &middle))
            .count(),
        usize::from(!revoke)
    );
}

fn nested_reminder(goal: bool) -> (Working, String, String, String) {
    let work = parent_on(HarnessKind::OpenCode, FULL);
    let (mut work, parent) = if goal {
        start_linked(work, "fake")
    } else {
        let parent = work.parent.clone();
        (work, parent)
    };
    let (middle, _) = work.child_of(&parent, "middle", &assign("opencode"));
    let (child, _) = work.child_of(&middle, "index", &assign("fake"));
    let reply = work.calls_tool(
        &child,
        "set_wait",
        json!({"on":"time","in_minutes":60,"note":"Check this chapter."}),
    );
    assert_eq!(reply["ok"], true, "{reply}");
    work.finishes(&child, 1);
    (work, parent, middle, child)
}

fn wake_nested_reminder(work: &Working, child: &str) {
    assert_eq!(
        work.pair
            .db
            .execute("UPDATE waits SET next_at=1 WHERE thread_id=?1", [child])
            .unwrap(),
        1
    );
}

fn wait_for_reminder_check(work: &mut Working, child: &str) {
    let release = hold_reminder_check(work, child);
    release(&mut work.pair.service);
}

fn hold_reminder_check(work: &mut Working, child: &str) -> impl FnOnce(&mut Service) + use<> {
    let deadline = Instant::now() + LIMIT;
    let pair = &mut work.pair;
    loop {
        pair.service.on_harness_readable(&mut pair.log);
        pair.service.on_wake(&mut pair.log);
        if let Some(release) = pair.service.hold_prompt_folder_for_test(child) {
            return release;
        }
        assert!(Instant::now() < deadline, "no folder check");
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn check_reminder_failure(work: &mut Working, child: &str, reason: &str) {
    assert!(work.prompt_in(child, 2).is_none());
    let error = work.text("SELECT error FROM turns WHERE thread_id=?1 AND turn_number=2", child);
    assert!(error.contains(reason), "{error}");
    assert_eq!(
        work.pair
            .count("goal_turns WHERE wake_wait IS NOT NULL AND wake_hold IS NULL AND NOT dispatch_attempted"),
        1
    );
}

#[test]
fn a_nested_goal_reminder_rechecks_the_same_assignment_when_a_report_advances_its_turn() {
    for revoke in [false, true] {
        let (mut work, parent, middle, child) = nested_reminder(true);
        let task = work.task_id(&middle);
        wake_nested_reminder(&work, &child);
        let release = hold_reminder_check(&mut work, &child);
        work.finishes(&middle, 1);
        assert!(work.prompt_in(&middle, 2).unwrap().contains("Answer 1"));
        let row = work.row_of(&parent, &middle);
        assert_eq!(row["id"], task);
        assert_eq!(row["child"]["turn"], 2);
        if revoke {
            let pair = &mut work.pair;
            let rules = json!({"op":"set-project-delegation","expected":[],
                "projects":[{"folder":pair.project,"allowed":["fake"]}]});
            assert_eq!(by_person(pair, &rules)["reply"], "ok");
        }
        release(&mut work.pair.service);
        if revoke {
            check_access_hold(&mut work, &child);
        } else {
            assert!(work.prompt_in(&child, 2).is_some());
            assert_eq!(
                work.pair
                    .count("goal_turns WHERE wake_wait IS NOT NULL AND wake_hold IS NULL AND dispatch_attempted"),
                1
            );
        }
    }
}

fn move_goal_parent(work: &mut Working, parent: &str) {
    work.finishes(parent, 2);
    let stage = json!({"op":"set-model","thread":parent,"instance":"opencode","model":"opencode/sample-free"});
    let reply = person(&mut work.pair, &stage);
    assert_eq!(reply["reply"], "model-set", "{reply}");
}

#[test]
fn a_nested_goal_reminder_records_the_outer_parents_pending_move() {
    let (mut work, parent, _, child) = nested_reminder(true);
    move_goal_parent(&mut work, &parent);
    wake_nested_reminder(&work, &child);
    check_access_hold(&mut work, &child);
}

#[test]
fn a_nested_goal_report_records_the_outer_parents_pending_move() {
    let (mut work, parent, _, child) = nested_reminder(true);
    wake_nested_reminder(&work, &child);
    assert!(work.prompt_in(&child, 2).is_some());
    let (leaf, _) = work.child_of(&child, "leaf", &assign("fake"));
    work.finishes(&child, 2);
    move_goal_parent(&mut work, &parent);
    work.finishes(&leaf, 1);
    assert!(work.prompt_in(&child, 3).is_none());
    assert_eq!(
        work.pair
            .count("goal_turns WHERE turn=3 AND wake_turn=2 AND wake_hold='goal-access' AND NOT dispatch_attempted"),
        1
    );
}

#[test]
fn a_nested_goal_reminder_keeps_a_storage_failure_reading_the_ancestor_thread() {
    let (mut work, _, middle, child) = nested_reminder(true);
    work.pair.harness.hold_next_prompt_check();
    wake_nested_reminder(&work, &child);
    work.rows_until(|w| w.pair.count("goal_turns WHERE wake_wait IS NOT NULL") == 1);
    assert_eq!(
        work.pair
            .db
            .execute(
                "UPDATE threads SET harness_name=CAST(harness_name AS BLOB) WHERE id=?1",
                [&middle]
            )
            .unwrap(),
        1
    );
    work.pair.harness.push_event(HarnessEvent::PromptAccessReady {
        thread_id: child.clone(),
        session_id: child.clone(),
        turn: 2,
    });
    check_reminder_failure(&mut work, &child, "could not query thread");
}

#[test]
fn a_nested_goal_reminder_keeps_a_storage_failure_checking_the_childs_session() {
    let (mut work, _, _, child) = nested_reminder(true);
    wake_nested_reminder(&work, &child);
    let release = hold_reminder_check(&mut work, &child);
    assert_eq!(
        work.pair
            .db
            .execute(
                "UPDATE tasks SET chosen=CAST('full-access' AS BLOB) WHERE child_thread=?1",
                [&child]
            )
            .unwrap(),
        1
    );
    release(&mut work.pair.service);
    check_reminder_failure(&mut work, &child, "children at work");
}

#[test]
fn a_nested_goal_reminder_records_an_unconfirmed_parent_session() {
    let (mut work, parent, _, child) = nested_reminder(true);
    wake_nested_reminder(&work, &child);
    let release = hold_reminder_check(&mut work, &child);
    work.pair.harness.set_session_mode(&parent, "ask-first");
    release(&mut work.pair.service);
    check_access_hold(&mut work, &child);
}

#[test]
fn a_nested_goal_reminder_reports_a_missing_folder_without_claiming_a_timeout() {
    let (mut work, _, _, child) = nested_reminder(true);
    work.pair.harness.hold_next_prompt_check();
    wake_nested_reminder(&work, &child);
    work.rows_until(|w| w.pair.count("goal_turns WHERE wake_wait IS NOT NULL") == 1);
    let path = &work.pair.project;
    std::fs::rename(path, path.with_file_name("saved-proof-project")).unwrap();
    work.pair.harness.push_event(HarnessEvent::PromptAccessReady {
        thread_id: child.clone(),
        session_id: child.clone(),
        turn: 2,
    });
    check_reminder_failure(&mut work, &child, "task folder");
}

#[test]
fn a_nested_goal_report_preserves_a_folder_timeout_after_resume() {
    let (mut work, parent) = start_linked(parent_on(HarnessKind::OpenCode, FULL), "fake");
    let (middle, _) = work.child_of(&parent, "middle", &assign("fake"));
    let (child, _) = work.child_of(&middle, "index", &assign("fake"));
    work.finishes(&middle, 1);
    let group = work.row_of(&parent, &middle)["group"].clone();
    let control = |op: &str| json!({"op":op,"thread":parent,"group":group});
    assert_eq!(by_person(&mut work.pair, &control("pause-group"))["reply"], "ok");
    work.pair.harness.hold_next_prompt_check();
    work.finishes(&child, 1);
    assert_eq!(by_person(&mut work.pair, &control("resume-group"))["reply"], "ok");
    work.rows_until(|w| w.pair.count("goal_turns WHERE turn=2 AND wake_turn=1") == 1);
    work.pair.harness.push_event(HarnessEvent::PromptAccessReady {
        thread_id: middle.clone(),
        session_id: middle.clone(),
        turn: 2,
    });
    wait_for_reminder_check(&mut work, &middle);
    work.pair.service.expire_project_checks_for_test();
    assert!(work.prompt_in(&middle, 2).is_none());
    let error = work.text("SELECT error FROM turns WHERE thread_id=?1 AND turn_number=2", &middle);
    assert!(error.contains("in time"), "{error}");
    assert_eq!(
        work.pair
            .count("goal_turns WHERE turn=2 AND wake_turn=1 AND wake_hold IS NULL AND NOT dispatch_attempted"),
        1
    );
}

#[test]
fn a_nested_goal_reminder_preserves_the_folder_timeout() {
    let (mut work, _, _, child) = nested_reminder(true);
    wake_nested_reminder(&work, &child);
    wait_for_reminder_check(&mut work, &child);
    work.pair.service.expire_project_checks_for_test();
    check_reminder_failure(&mut work, &child, "in time");
}

#[test]
fn a_nested_goal_reminder_distinguishes_unreadable_and_changed_assignments() {
    for during in [false, true] {
        for unreadable in [false, true] {
            let (mut work, parent, _, child) = nested_reminder(true);
            wake_nested_reminder(&work, &child);
            if during {
                wait_for_reminder_check(&mut work, &child);
            }
            let change = "UPDATE meta SET value=CASE WHEN ?2 THEN CAST(value AS BLOB) ELSE 'other' END
                          WHERE key='task_project:'||(SELECT id FROM task_groups WHERE parent_thread=?1)";
            assert_eq!(work.pair.db.execute(change, (&parent, unreadable)).unwrap(), 1);
            if unreadable {
                check_reminder_failure(&mut work, &child, "assignment queue");
            } else {
                check_access_hold(&mut work, &child);
            }
        }
    }
}

fn check_access_hold(work: &mut Working, child: &str) {
    assert!(work.prompt_in(child, 2).is_none());
    assert_eq!(
        work.pair
            .count("goal_turns WHERE wake_wait IS NOT NULL AND wake_hold='goal-access' AND NOT dispatch_attempted"),
        1,
    );
}

#[test]
fn a_nested_goal_reminder_keeps_the_hold_when_either_assignment_loses_access() {
    for allowed in ["fake", "opencode"] {
        let (mut work, _, _, child) = nested_reminder(true);
        let pair = &mut work.pair;
        let rules = json!({"op":"set-project-delegation","expected":[],
            "projects":[{"folder":pair.project,"allowed":[allowed]}]});
        assert_eq!(by_person(pair, &rules)["reply"], "ok");
        wake_nested_reminder(&work, &child);
        check_access_hold(&mut work, &child);
    }
}

#[test]
fn a_nested_goal_report_records_lost_access_before_or_during_its_folder_check() {
    for during in [false, true] {
        let (mut work, parent, _, middle) = nested_reminder(true);
        wake_nested_reminder(&work, &middle);
        assert!(work.prompt_in(&middle, 2).is_some());
        let (leaf, _) = work.child_of(&middle, "leaf", &assign("fake"));
        work.finishes(&middle, 2);
        work.pair.harness.hold_next_prompt_check();
        work.finishes(&leaf, 1);
        work.rows_until(|w| {
            w.pair
                .harness
                .calls()
                .iter()
                .any(|c| matches!(c, RecordedCall::PromptCheck { turn: 3 }))
        });
        assert_eq!(
            work.pair
                .count("goal_turns WHERE turn=3 AND wake_turn=2 AND wake_hold IS NULL"),
            1
        );
        work.pair.harness.push_event(HarnessEvent::PromptAccessReady {
            thread_id: middle.clone(),
            session_id: middle.clone(),
            turn: 3,
        });
        if during {
            wait_for_reminder_check(&mut work, &middle);
        }
        assert_eq!(
            work.pair
                .db
                .execute("UPDATE threads SET project_state='unavailable' WHERE id=?1", [&parent])
                .unwrap(),
            1
        );
        assert!(work.prompt_in(&middle, 3).is_none());
        assert_eq!(
            work.pair.count(
                "goal_turns WHERE turn=3 AND wake_turn=2 AND wake_hold='goal-access' AND NOT dispatch_attempted"
            ),
            1
        );
    }
}

#[test]
fn a_nested_reminder_checks_both_assignments_before_a_fresh_session_takes_the_handoff() {
    for goal in [false, true] {
        for allowed in [&["opencode", "fake"][..], &["fake"], &["opencode"]] {
            check_assignment_handoff(goal, false, allowed);
        }
    }
}

#[test]
fn a_nested_report_checks_both_assignments_before_a_fresh_session_takes_the_handoff() {
    for goal in [false, true] {
        for allowed in [&["opencode", "fake"][..], &["fake"], &["opencode"]] {
            check_assignment_handoff(goal, true, allowed);
        }
    }
}

fn retire_for_handoff(work: &mut Working, middle: &str) {
    work.pair.harness.set_pending_schedule(Some(middle.to_owned()));
    work.finishes(middle, 2);
    work.pair.harness.mark_exited(middle);
    work.rows_until(|w| {
        w.text(
            "SELECT (needs_handoff AND harness_session_id IS NULL)||'' FROM threads WHERE id=?1",
            middle,
        ) == "1"
    });
    work.pair.harness.set_pending_schedule(None);
}

fn check_assignment_handoff(goal: bool, report: bool, allowed: &[&str]) {
    let (mut work, _, _, middle) = nested_reminder(goal);
    wake_nested_reminder(&work, &middle);
    assert!(work.prompt_in(&middle, 2).is_some());
    let (leaf, _) = work.child_of(&middle, "check", &assign("fake"));
    let task = work.task_id(&leaf);
    if !report {
        let reply = work.calls_tool(
            &middle,
            "set_wait",
            json!({"on":"time","in_minutes":60,"note":"Check the second chapter."}),
        );
        assert_eq!(reply["ok"], true, "{reply}");
    }
    retire_for_handoff(&mut work, &middle);
    let pair = &mut work.pair;
    let rules = json!({"op":"set-project-delegation","expected":[],
        "projects":[{"folder":pair.project,"allowed":allowed}]});
    assert_eq!(by_person(pair, &rules)["reply"], "ok");
    if report {
        work.finishes(&leaf, 1);
    } else {
        wake_nested_reminder(&work, &middle);
    }
    work.rows_until(|w| w.pair.count("turns WHERE turn_number=3") == 1);
    assert_eq!(work.text(
        "SELECT d.task FROM task_input_turns d JOIN turns t ON t.id=d.turn WHERE t.thread_id=?1 AND t.turn_number=3", &middle
    ),work.task_id(&middle));
    open_on(&mut work, &middle, "fresh", FULL, MODEL);
    let prompt = work.prompt_in(&middle, 3);
    assert_eq!(
        prompt.is_some(),
        allowed.len() == 2,
        "{goal} {report} {allowed:?} {}",
        work.text(
            "SELECT coalesce(error,'') FROM turns WHERE thread_id=?1 AND turn_number=3",
            &middle
        )
    );
    if let Some(prompt) = prompt {
        assert!(prompt.contains(&task), "{prompt}");
        assert!(
            prompt.contains(if report {
                "Answer 1 of"
            } else {
                "Check the second chapter."
            }),
            "{prompt}"
        );
    } else {
        assert_eq!(work.turn_state(&middle, 3), "failed");
        assert_eq!(
            work.pair.count(
                "goal_turns WHERE turn=3 AND wake_turn=2 AND wake_hold='goal-access' AND NOT dispatch_attempted"
            ),
            i64::from(goal)
        );
    }
}

#[test]
fn a_report_to_an_open_nested_assignment_checks_its_own_and_its_parents_access() {
    for (instance, choice) in [("fake", assign("fake")), ("codex", asks("codex", "commands"))] {
        for allowed in [&["opencode", instance][..], &[instance], &["opencode"]] {
            let (mut work, parent) = start_linked(parent_on(HarnessKind::OpenCode, FULL), "fake");
            let (outer, _) = work.child_of(&parent, "outer", &assign("opencode"));
            let (middle, _) = work.child_of(&outer, "middle", &choice);
            let (leaf, _) = work.child_of(&middle, "leaf", &assign(instance));
            work.finishes(&middle, 1);
            let pair = &mut work.pair;
            let rules = json!({"op":"set-project-delegation","expected":[],
            "projects":[{"folder":pair.project,"allowed":allowed}]});
            assert_eq!(by_person(pair, &rules)["reply"], "ok");
            work.finishes(&leaf, 1);
            if instance == "codex" {
                open_on(&mut work, &middle, &middle, "read-only+never", "gpt");
            }
            let sent = work.prompt_in(&middle, 2).is_some();
            assert_eq!(
                work.text("SELECT child_turn||'' FROM tasks WHERE child_thread=?1", &middle),
                "2"
            );
            assert_eq!(sent, allowed.len() == 2, "{allowed:?}");
            if !sent {
                assert_eq!(work.turn_state(&middle, 2), "failed");
                assert_eq!(
                    work.pair.count(
                        "goal_turns WHERE turn=2 AND wake_turn=1 AND wake_hold='goal-access' AND NOT dispatch_attempted"
                    ),
                    1
                );
            }
        }
    }
}

#[test]
fn a_reminder_keeps_its_handoff_across_promotion_and_restart_during_an_access_choice() {
    for (promote, restart, revoke) in [
        (true, false, false),
        (false, true, false),
        (true, true, false),
        (false, true, true),
        (true, true, true),
    ] {
        let mut work = parent_on(HarnessKind::ClaudeCode, FULL);
        let parent = work.parent.clone();
        let (middle, _) = work.child_of(&parent, "middle", &assign("fake"));
        let wait = |work: &mut Working, note: &str| {
            let reply = work.calls_tool(&middle, "set_wait", json!({"on":"time","in_minutes":60,"note":note}));
            assert_eq!(reply["ok"], true, "{reply}");
        };
        wait(&mut work, "Check the first chapter.");
        work.finishes(&middle, 1);
        wake_nested_reminder(&work, &middle);
        assert!(work.prompt_in(&middle, 2).is_some());
        work.child_of(&middle, "check", &assign("fake"));
        wait(&mut work, "Check the second chapter.");
        retire_for_handoff(&mut work, &middle);
        work.pair
            .db
            .execute("UPDATE threads SET mode='auto' WHERE id=?1", [&middle])
            .unwrap();
        wake_nested_reminder(&work, &middle);
        work.rows_until(|w| w.pair.count("turns WHERE turn_number=3") == 1);
        open_on(&mut work, &middle, "fresh", "auto", MODEL);
        work.pair.selected(HarnessEvent::ModeSetFailed {
            thread_id: middle.clone(),
            turn: Some(3),
            message: "Auto is unavailable.".into(),
        });
        let request = work.text(
            "SELECT id FROM requests WHERE thread_id=?1 AND kind='choose-access' AND state='waiting'",
            &middle,
        );
        if promote {
            let given = work.task_id(&middle);
            let reply = person(&mut work.pair, &json!({"op":"promote","thread":middle,"task":given}));
            assert_eq!(reply["reply"], "ok", "{reply}");
        }
        if restart {
            work = work.restart_with_every_harness(HarnessKind::ClaudeCode);
        }
        let reply = person(
            &mut work.pair,
            &json!({"op":"answer","thread":middle,"request":request,"answer":"ask-first"}),
        );
        assert_eq!(reply["reply"], "ok", "{reply}");
        if revoke {
            assert_eq!(
                work.pair
                    .db
                    .execute("UPDATE threads SET project_state='unavailable' WHERE id=?1", [&parent])
                    .unwrap(),
                1
            );
        }
        open_on(&mut work, &middle, "fresh", "ask-first", MODEL);
        if revoke && !promote {
            assert!(work.prompt_in(&middle, 3).is_none());
            assert_eq!(work.turn_state(&middle, 3), "failed");
            continue;
        }
        let prompt = work.prompt_in(&middle, 3).unwrap_or_else(|| {
            panic!(
                "promote={promote} restart={restart} revoke={revoke} {}",
                work.text(
                    "SELECT coalesce(error,'') FROM turns WHERE thread_id=?1 AND turn_number=3",
                    &middle
                )
            )
        });
        assert!(
            prompt.contains("Check the first chapter.") && prompt.contains("Check the second chapter."),
            "{prompt}"
        );
        done_once(&mut work, &middle);
    }
}

#[test]
fn a_report_outside_a_goal_fails_when_the_parent_has_a_staged_harness_change() {
    for staged in [false, true] {
        let mut work = parent_on(HarnessKind::OpenCode, FULL);
        let parent = work.parent.clone();
        let (middle, _) = work.child_of(&parent, "middle", &assign("fake"));
        let (leaf, _) = work.child_of(&middle, "leaf", &assign("fake"));
        work.finishes(&middle, 1);
        work.finishes(&parent, 1);
        if staged {
            let reply = person(
                &mut work.pair,
                &json!({"op":"set-model","thread":parent,"instance":"opencode","model":"opencode/sample-free"}),
            );
            assert_eq!(reply["reply"], "model-set", "{reply}");
        }
        work.finishes(&leaf, 1);
        let prompt = work.prompt_in(&middle, 2);
        if staged {
            assert!(prompt.is_none());
            assert_eq!(work.turn_state(&middle, 2), "failed");
            let error = work.text("SELECT error FROM turns WHERE thread_id=?1 AND turn_number=2", &middle);
            assert!(
                error.contains("The parent, its access or the folder changed"),
                "{error}"
            );
        } else {
            assert!(prompt.unwrap().contains("Answer 1"));
        }
        assert_eq!(work.pair.count("goal_turns WHERE wake_hold IS NOT NULL"), 0);
    }
}
