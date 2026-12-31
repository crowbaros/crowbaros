mod deleted_repeat;

use super::*;

fn claims(db: &rusqlite::Connection) -> i64 {
    db.query_row("SELECT count(*) FROM claims", [], |row| row.get(0))
        .unwrap()
}

fn failed_move(dir: &Path, other: &Path) -> (RunningLever, UnixStream, String, rusqlite::Connection) {
    failed_move_in(dir, other, Path::new("/tmp"))
}

fn failed_move_in(dir: &Path, other: &Path, cwd: &Path) -> (RunningLever, UnixStream, String, rusqlite::Connection) {
    let (lever, mut peer, parent) = setup_in(dir, other, cwd);
    let task = call(&mut peer, limited_task(&parent, "one", "part 1"));
    wait_until("the child to start", || dir.join("ready-1").exists());
    let mut watcher = handshake(&lever.person);
    resume(&mut watcher, &parent);
    let hold = other.join("hold-open");
    let tighten = other.join("tighten-before-prompt");
    std::fs::write(&hold, "").unwrap();
    std::fs::write(&tighten, "").unwrap();
    let n = open(&mut peer, &parent);
    wait_until("the destination to open", || other.join("opened").exists());
    let mut drawer = handshake(&lever.surface);
    let queued = call(
        &mut drawer,
        json!({"op":"send","thread":parent,"text":"First queued message"}),
    );
    assert_eq!(queued["reply"], "queued", "{queued}");
    let db = store(&lever);
    db.execute_batch(
        "CREATE TABLE claims (message TEXT);
         CREATE TRIGGER record_claim AFTER UPDATE OF state ON queued WHEN NEW.state='going'
         BEGIN INSERT INTO claims VALUES (NEW.text); END;",
    )
    .unwrap();
    std::fs::write(dir.join("release-1"), "").unwrap();
    assert_eq!(task_ended(&mut watcher, &task)["state"], "done");
    std::fs::remove_file(hold).unwrap();
    let events = turn_events(&mut peer, &parent, n);
    assert_eq!(events.last().unwrap()["event"], "failed", "{events:?}");
    expect_delivery(&db, "ready");
    assert!(resume(&mut drawer, &parent)["pending_move"].is_object());
    assert_eq!(claims(&db), 0);
    assert!(!other.join("parent-prompts").exists());
    std::fs::remove_file(tighten).unwrap();
    (lever, drawer, parent, db)
}

fn register_book(dir: &Path, book: &Path) {
    let mut seed = start_with_instances(dir, Vec::new());
    let mut surface = handshake(&seed.surface);
    let opened = call(&mut surface, json!({"op":"open-project","path":book}));
    assert_eq!(opened["reply"], "project-saved", "{opened}");
    seed.kill_and_wait();
}

#[test]
fn a_retry_on_a_home_catalog_can_deliver_a_message_in_its_checked_folder() {
    retry_on_home_catalog(Registration::BeforeQueue);
}

#[test]
fn a_retry_on_a_home_catalog_cannot_deliver_an_unchecked_message_to_a_new_project() {
    retry_on_home_catalog(Registration::BeforeRetry);
}

#[test]
fn a_retry_queued_on_a_home_catalog_stays_put_if_the_project_is_registered_between_turns() {
    retry_on_home_catalog(Registration::DuringDelivery);
}

enum Registration {
    BeforeQueue,
    BeforeRetry,
    DuringDelivery,
}

fn retry_on_home_catalog(registration: Registration) {
    use crate::claude_code::{claude_instance_json, wait_for_instance_state, write_stub_account};

    let dir = TempDir::new();
    let other = TempDir::new();
    let book = TempDir::new();
    let chapter = book.0.join("Chapter");
    std::fs::create_dir(&chapter).unwrap();
    if matches!(registration, Registration::BeforeQueue) {
        register_book(&dir.0, &book.0);
    }
    let (mut lever, _, parent, db) = failed_move_in(&dir.0, &other.0, &chapter);
    lever.kill_and_wait();
    if matches!(registration, Registration::BeforeRetry) {
        register_book(&dir.0, &book.0);
    }
    let cfg = dir.0.join("target");
    write_stub_account(&cfg, "person@example.org");
    let rules = if matches!(registration, Registration::DuringDelivery) {
        json!([{"contains":"First queued message","steps":[{
            "step":"ask_user_question","id":"chapter","questions":[{
                "header":"Chapter","question":"Which chapter?","multiSelect":false,
                "options":[{"label":"One","description":"First"},{"label":"Two","description":"Second"}]
            }]
        }]}])
    } else {
        json!([])
    };
    let script = crate::common::write_script(&dir.0, &json!({"rules":rules}));
    let destination = claude_instance_json("target", "Target", &script, None, Some(&cfg));
    let lever = start_with_instances(&dir.0, vec![codex_instance("other", "Other", &other.0), destination]);
    let mut peer = handshake(&lever.person);
    wait_for_instance_state(&mut peer, "target", "signed-in");
    let models = call(&mut peer, json!({"op":"models","instance":"target"}));
    assert_eq!(models["reply"], "models", "{models}");
    select(&mut peer, &parent, "target", "default");
    let mode = call(&mut peer, json!({"op":"set-mode","thread":parent,"mode":"full-access"}));
    assert_eq!(mode["reply"], "mode-set", "{mode}");
    let retry = call(&mut peer, json!({"op":"send","thread":parent,"text":"Retry this move"}));
    assert_eq!(retry["reply"], "queued", "{retry}");
    if matches!(registration, Registration::DuringDelivery) {
        let question = read_until(&mut peer, |event| {
            event["event"] == "request" && event["state"] == "waiting"
        });
        assert_eq!(question["thread"], parent);
        assert_eq!(claims(&db), 1);
        let mut drawer = handshake(&lever.surface);
        let opened = call(&mut drawer, json!({"op":"open-project","path":book.0}));
        assert_eq!(opened["reply"], "project-saved", "{opened}");
        let answer = call(
            &mut peer,
            json!({"op":"answer","thread":parent,"request":question["request"],"answer":"option-1"}),
        );
        assert_eq!(answer["reply"], "ok", "{answer}");
        let events = turn_events(&mut peer, &parent, 3);
        assert_eq!(events.last().unwrap()["event"], "done", "{events:?}");
        let record = resume(&mut peer, &parent);
        assert_eq!(claims(&db), 1);
        assert_eq!(record["turns"].as_array().unwrap().len(), 3);
        let waiting = &record["turns"][1]["queued"][0];
        assert_eq!(waiting["queued"], retry["queued"], "{waiting}");
        assert_eq!(waiting["state"], "queued");
    } else if matches!(registration, Registration::BeforeQueue) {
        assert!(claims(&db) > 0, "The original folder should allow the retry");
        for turn in 3..=4 {
            let events = turn_events(&mut peer, &parent, turn);
            assert_eq!(events.last().unwrap()["event"], "done", "{events:?}");
        }
        let record = resume(&mut peer, &parent);
        assert_eq!(record["session_instance"], "target");
        assert_eq!(record["turns"][2]["message"], "First queued message");
        assert_eq!(record["turns"][3]["message"], "Retry this move");
    } else {
        assert_eq!(claims(&db), 0);
        let record = resume(&mut peer, &parent);
        assert_eq!(record["turns"][1]["queued"].as_array().unwrap().len(), 2);
    }
}

#[test]
fn a_persons_move_retry_keeps_a_checked_queue_in_the_same_subfolder() {
    for replace in [false, true] {
        let dir = TempDir::new();
        let other = TempDir::new();
        let book = TempDir::new();
        let chapter = book.0.join("Chapter");
        std::fs::create_dir(&chapter).unwrap();
        register_book(&dir.0, &book.0);
        let (_lever, mut drawer, parent, db) = failed_move_in(&dir.0, &other.0, &chapter);
        if replace {
            std::fs::rename(&chapter, book.0.join("Original")).unwrap();
            std::fs::create_dir(&chapter).unwrap();
        }
        let retry = call(
            &mut drawer,
            json!({"op":"send","thread":parent,"text":"Retry this move"}),
        );
        assert_eq!(retry["reply"], "queued", "{retry}");
        if replace {
            assert_eq!(claims(&db), 0);
            assert!(!other.0.join("parent-prompts").exists());
        } else {
            assert!(claims(&db) > 0);
            wait_until("both checked messages to be delivered", || {
                std::fs::read_to_string(other.0.join("parent-prompts")).is_ok_and(|text| text.lines().count() >= 2)
            });
            let received = prompts(&other.0);
            assert!(received[0].contains("First queued message"));
            assert!(received[1].contains("Retry this move"));
        }
    }
}

#[test]
fn a_persons_move_retry_cannot_carry_an_unchecked_message_into_a_new_project() {
    let dir = TempDir::new();
    let other = TempDir::new();
    let book = TempDir::new();
    let (_lever, mut drawer, parent, db) = failed_move_in(&dir.0, &other.0, &book.0);
    let opened = call(&mut drawer, json!({"op":"open-project","path":book.0}));
    assert_eq!(opened["reply"], "project-saved", "{opened}");
    let retry = call(
        &mut drawer,
        json!({"op":"send","thread":parent,"text":"Retry this move"}),
    );
    assert_eq!(retry["reply"], "queued", "{retry}");
    assert_eq!(claims(&db), 0);
    let record = resume(&mut drawer, &parent);
    let waiting = record["turns"][1]["queued"].as_array().unwrap();
    assert_eq!(waiting.len(), 2, "{waiting:?}");
    assert!(waiting.iter().all(|row| row["state"] == "queued"));
    assert!(!other.0.join("parent-prompts").exists());
}

#[test]
fn opening_an_unrelated_project_does_not_stall_a_persons_queued_move_retry() {
    retry_with_ready_group(true);
}

#[test]
fn a_person_can_retry_a_failed_move_with_queued_input_and_a_ready_group() {
    retry_with_ready_group(false);
}

fn retry_with_ready_group(open_unrelated: bool) {
    let dir = TempDir::new();
    let other = TempDir::new();
    let unrelated = TempDir::new();
    let (lever, mut drawer, parent, db) = failed_move(&dir.0, &other.0);
    if open_unrelated {
        let opened = call(&mut drawer, json!({"op":"open-project","path":unrelated.0}));
        assert_eq!(opened["reply"], "project-saved", "{opened}");
    }
    let mut watcher = handshake(&lever.person);
    resume(&mut watcher, &parent);
    let retry = call(
        &mut drawer,
        json!({"op":"send","thread":parent,"text":"Retry this move"}),
    );
    assert_eq!(retry["reply"], "queued", "{retry}");
    assert!(claims(&db) > 0, "Lever left the first queued message waiting");
    wait_until("the retry, the queued message and the report", || {
        db.query_row("SELECT delivery='delivered' FROM task_groups", [], |row| {
            row.get::<_, bool>(0)
        })
        .unwrap()
    });
    for turn in 3..=5 {
        assert_eq!(text_of(&turn_events(&mut watcher, &parent, turn)), "answered");
    }
    let received = prompts(&other.0);
    assert_eq!(received.len(), 3, "{received:?}");
    assert_eq!(claims(&db), 2);
    assert!(received[0].contains("First queued message"));
    assert!(received[1].contains("Retry this move"));
    assert!(received[2].contains("Finding 1"));
    assert_eq!(resume(&mut drawer, &parent)["session_instance"], "other");
    expect_delivery(&db, "delivered");
}

fn retry_after_restart(named: bool, person: bool) {
    let dir = TempDir::new();
    let other = TempDir::new();
    let (destination, model, mode) = if named {
        (named_destination(&other.0, true, 0), "other-model", "full-access")
    } else {
        std::fs::write(other.0.join("full"), "").unwrap();
        std::fs::write(other.0.join("workspace"), "another").unwrap();
        (codex_instance("other", "Other", &other.0), "fixture", "unrestricted")
    };
    let (mut lever, mut peer, parent) = delegate_parent_with_instances(&dir.0, vec![destination.clone()]);
    let task = call(&mut peer, limited_task(&parent, "one", "part 1"));
    wait_until("the child to start", || dir.0.join("ready-1").exists());
    let db = store(&lever);
    db.execute_batch(
        "CREATE TRIGGER reject_move BEFORE UPDATE OF session_instance ON threads
         WHEN NEW.session_instance='other' BEGIN SELECT raise(ABORT,'write failed'); END;",
    )
    .unwrap();
    select(&mut peer, &parent, "other", model);
    let choose = call(&mut peer, json!({"op":"set-mode","thread":parent,"mode":mode}));
    assert_eq!(choose["reply"], "mode-set", "{choose}");
    let sent = call(&mut peer, json!({"op":"send","thread":parent,"text":"Try here"}));
    assert_eq!(sent["reply"], "sent", "{sent}");
    let events = turn_events(&mut peer, &parent, 2);
    assert_eq!(events.last().unwrap()["event"], "failed", "{events:?}");
    std::fs::write(dir.0.join("release-1"), "").unwrap();
    assert_eq!(task_ended(&mut peer, &task)["state"], "done");
    expect_delivery(&db, "ready");
    lever.kill_and_wait();
    db.execute_batch(
        "DROP TRIGGER reject_move;
         CREATE TABLE claims (message TEXT);
         CREATE TRIGGER record_claim AFTER UPDATE OF state ON queued WHEN NEW.state='going'
         BEGIN INSERT INTO claims VALUES (NEW.text); END;",
    )
    .unwrap();
    db.execute(
        "INSERT INTO queued (id,thread_id,turn_number,text,state,created_at,from_person)
         VALUES ('first',?1,2,'First message','queued',5,?2)",
        rusqlite::params![parent, person],
    )
    .unwrap();
    let lever = start_with_instances(&dir.0, vec![destination]);
    let mut peer = handshake(&lever.person);
    call(&mut peer, json!({"op":"instances"}));
    call(&mut peer, json!({"op":"models","instance":"other","cwd":"/tmp"}));
    expect_delivery(&db, "held");
    select(&mut peer, &parent, "other", model);
    let before = resume(&mut peer, &parent);
    assert_eq!(before["session_instance"], "fixture");
    assert_eq!(before["turns"].as_array().unwrap().len(), 2);
    assert_eq!(
        db.query_row("SELECT count(*) FROM claims", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        0
    );
    let target = dir.0.join("new");
    let project = json!({"op":"make-project","thread":parent,"path":target});
    for request in [
        project.clone(),
        json!({"op":"send","thread":parent,"cwd":target,"text":"Switch folders"}),
    ] {
        let blocked = call(&mut peer, request);
        assert_eq!(blocked["code"], "refused", "{blocked}");
        assert!(
            blocked["message"].as_str().unwrap().contains("original harness"),
            "{blocked}"
        );
    }
    assert!(!target.exists());
    let retry = json!({"op":"send","thread":parent,"text":"Retry after restart"});
    let reply = call(&mut peer, retry.clone());
    if person {
        assert_eq!(reply["reply"], "queued", "{reply}");
    } else {
        assert_eq!(reply["code"], "refused", "{reply}");
        assert!(reply["message"].as_str().unwrap().contains("another thread"));
        let remove = call(&mut peer, json!({"op":"unqueue","thread":parent,"queued":"first"}));
        assert_eq!(remove["reply"], "ok", "{remove}");
        assert_eq!(call(&mut peer, retry)["reply"], "sent");
    }
    for turn in 3..=if person { 4 } else { 3 } {
        let events = turn_events(&mut peer, &parent, turn);
        assert_eq!(events.last().unwrap()["event"], "done", "{events:?}");
    }
    let record = resume(&mut peer, &parent);
    assert_eq!(record["session_instance"], "other");
    assert!(record["pending_move"].is_null());
    let turns = record["turns"].as_array().unwrap();
    assert_eq!(turns.len(), if person { 4 } else { 3 });
    if person {
        assert_eq!(turns[2]["message"], "First message");
    }
    assert_eq!(turns.last().unwrap()["message"], "Retry after restart");
    expect_delivery(&db, "held");
    assert_eq!(call(&mut peer, project)["reply"], "project-made");
}

#[test]
fn a_restarted_task_move_to_configured_access_waits_for_the_persons_retry() {
    retry_after_restart(false, true);
    retry_after_restart(false, false);
}

#[test]
fn a_restarted_task_move_to_a_named_mode_waits_for_the_persons_retry() {
    retry_after_restart(true, true);
    retry_after_restart(true, false);
}

fn reopen(dir: &Path, other: &Path) -> (RunningLever, UnixStream) {
    let lever = start_with_instances(dir, vec![codex_instance("other", "Other", other)]);
    let mut peer = handshake(&lever.person);
    call(&mut peer, json!({"op":"instances"}));
    call(&mut peer, json!({"op":"models","instance":"fixture","cwd":"/tmp"}));
    (lever, peer)
}

#[test]
fn global_stop_drops_a_failed_moves_waiting_queue_before_cancellation() {
    for restart in [false, true] {
        let dir = TempDir::new();
        let other = TempDir::new();
        let (mut lever, mut peer, parent, db) = failed_move(&dir.0, &other.0);
        if restart {
            lever.kill_and_wait();
            (lever, peer) = reopen(&dir.0, &other.0);
        }
        let mut watcher = handshake(&lever.surface);
        resume(&mut watcher, &parent);
        let stop = call(&mut peer, json!({"op":"stop-all"}));
        assert_eq!(stop["stopped"], json!([parent]), "{stop}");
        let dropped = read_until(&mut watcher, |frame| {
            frame["event"] == "queued" && frame["thread"] == parent
        });
        assert_eq!(dropped["state"], "dropped", "{dropped}");
        expect_delivery(&db, "suppressed");
        select(&mut peer, &parent, "fixture", "fixture");
        let sent = call(
            &mut peer,
            json!({"op":"send","thread":parent,"text":"Continue on the source"}),
        );
        assert_eq!(sent["turn"], 3, "{sent}");
        assert_eq!(text_of(&turn_events(&mut peer, &parent, 3)), "answered");
        let turns = resume(&mut peer, &parent)["turns"].clone();
        assert_eq!(turns[1]["queued"][0]["state"], "dropped", "{turns}");
        assert_eq!(turns[2]["message"], "Continue on the source");
        assert_eq!(claims(&db), 0);
        assert!(!other.0.join("parent-prompts").exists());
    }
}

#[test]
fn a_personal_retry_waits_until_the_first_queued_message_can_be_read() {
    for from_person in [true, false] {
        let dir = TempDir::new();
        let other = TempDir::new();
        let (lever, mut peer, parent, db) = failed_move(&dir.0, &other.0);
        db.execute("UPDATE queued SET from_person=?1", [from_person]).unwrap();
        db.execute_batch("ALTER TABLE queued RENAME TO offline_queue").unwrap();
        let retry = json!({"op":"send","thread":parent,"text":"Try the move again"});
        let blocked = call(&mut peer, retry.clone());
        assert_eq!(blocked["code"], "storage-error", "{blocked}");
        db.execute_batch("ALTER TABLE offline_queue RENAME TO queued").unwrap();
        let before = resume(&mut peer, &parent);
        assert_eq!(before["session_instance"], "fixture");
        assert!(before["pending_move"].is_object());
        assert_eq!(before["turns"].as_array().unwrap().len(), 2);
        let waiting = before["turns"][1]["queued"].as_array().unwrap();
        assert_eq!(waiting.len(), 1);
        assert_eq!(waiting[0]["text"], "First queued message");
        assert_eq!(waiting[0]["state"], "queued");
        assert_eq!(claims(&db), 0);
        assert!(!other.0.join("parent-prompts").exists());
        expect_delivery(&db, "ready");

        let mut watcher = handshake(&lever.person);
        resume(&mut watcher, &parent);
        let reply = call(&mut peer, retry);
        if from_person {
            assert_eq!(reply["reply"], "queued", "{reply}");
            for n in 3..=5 {
                assert_eq!(text_of(&turn_events(&mut watcher, &parent, n)), "answered");
            }
            let received = prompts(&other.0);
            assert_eq!(received.len(), 3);
            assert!(received[0].contains("First queued message"));
            assert!(received[1].contains("Try the move again"));
            assert!(received[2].contains("Finding 1"));
            expect_delivery(&db, "delivered");
        } else {
            assert_eq!(reply["code"], "refused", "{reply}");
            assert!(reply["message"].as_str().unwrap().contains("another thread"));
            assert_eq!(claims(&db), 0);
            assert!(!other.0.join("parent-prompts").exists());
            expect_delivery(&db, "ready");
        }
    }
}

#[test]
fn global_stop_retries_unreadable_queues_before_allowing_more_input() {
    retry_unreadable_queue(true);
}

#[test]
fn thread_stop_retries_unreadable_queues_before_allowing_more_input() {
    retry_unreadable_queue(false);
}

fn retry_unreadable_queue(global: bool) {
    let dir = TempDir::new();
    let other = TempDir::new();
    let (_lever, mut peer, parent, db) = failed_move(&dir.0, &other.0);
    db.execute_batch(
        "CREATE TABLE at_drop (delivery TEXT);
         CREATE TRIGGER record_delivery AFTER UPDATE OF state ON queued WHEN NEW.state='dropped'
         BEGIN INSERT INTO at_drop SELECT delivery FROM task_groups; END;
         ALTER TABLE queued RENAME TO offline_queue",
    )
    .unwrap();
    let request = if global {
        json!({"op":"stop-all"})
    } else {
        json!({"op":"stop","thread":parent})
    };
    let stop = call(&mut peer, request);
    assert_eq!(stop["code"], "storage-error", "{stop}");
    let blocked = call(&mut peer, json!({"op":"send","thread":parent,"text":"Wait"}));
    assert_eq!(blocked["code"], "storage-error", "{blocked}");
    db.execute_batch("ALTER TABLE offline_queue RENAME TO queued").unwrap();
    wait_until("the pending Stop to drop the unreadable queue", || {
        db.query_row("SELECT state='dropped' FROM queued", [], |row| row.get::<_, bool>(0))
            .unwrap()
    });
    let delivery: String = db
        .query_row("SELECT delivery FROM at_drop", [], |row| row.get(0))
        .unwrap();
    assert_eq!(delivery, "suppressed");
    assert_eq!(claims(&db), 0);
    expect_delivery(&db, "suppressed");
}

#[test]
fn a_suppressed_report_leaves_its_working_assignments_in_the_handoff() {
    let dir = TempDir::new();
    let other = TempDir::new();
    let (lever, mut peer, parent) = setup(&dir.0, &other.0);
    let (n, receipt) = group(&mut peer, &dir.0, &parent, &["wait", "Which change?", "Private review"]);
    let tasks = &receipt["tasks"];
    let busy = tasks[0]["child"].as_str().unwrap();
    let waiting = tasks[1]["child"].as_str().unwrap();
    let db = store(&lever);
    wait_until("the two live assignments and one answer", || {
        resume(&mut peer, waiting)["turns"][0]["requests"][0]["state"] == "waiting"
            && resume(&mut peer, busy)["turns"][0]["answer"] == "waiting"
            && db
                .query_row("SELECT count(*) FROM tasks WHERE state='done'", [], |row| {
                    row.get::<_, i64>(0)
                })
                .unwrap()
                == 1
    });
    let (_, newer) = send(&mut peer, Some(&parent), "Another topic");
    assert_eq!(newer, n + 1);
    assert_eq!(text_of(&turn_events(&mut peer, &parent, newer)), "answered");
    assert_eq!(
        call(&mut peer, json!({"op":"stop","thread":parent,"turn":newer}))["reply"],
        "ok"
    );
    expect_delivery(&db, "suppressed");
    let moved = open(&mut peer, &parent);
    assert_eq!(text_of(&turn_events(&mut peer, &parent, moved)), "answered");
    let received = prompts(&other.0);
    for part in [
        busy,
        waiting,
        "waiting",
        "Which change should I check?",
        "Independent answer",
        "\"report_suppressed\":true",
    ] {
        assert!(received[0].contains(part), "missing {part} in {received:?}");
    }
    let heard: i64 = db
        .query_row("SELECT heard_turn FROM task_groups", [], |row| row.get(0))
        .unwrap();
    assert_eq!(heard as u64, moved);
    let req = resume(&mut peer, waiting)["turns"][0]["requests"][0]["request"].clone();
    let answer = json!({"op":"answer","thread":waiting,"request":req,"answer":"reply","responses":{"part":"Recovery"}});
    assert_eq!(call(&mut peer, answer)["reply"], "ok");
    assert_eq!(call(&mut peer, json!({"op":"stop","thread":busy}))["reply"], "ok");
    wait_until("the suppressed group to finish", || {
        db.query_row("SELECT count(*) FROM tasks WHERE ended_at IS NULL", [], |row| {
            row.get::<_, i64>(0)
        })
        .unwrap()
            == 0
    });
    expect_delivery(&db, "suppressed");
    assert_eq!(
        resume(&mut peer, &parent)["turns"].as_array().unwrap().len(),
        moved as usize
    );
    assert_eq!(prompts(&other.0).len(), 1);
}

#[test]
fn a_suppressed_report_still_requires_the_live_childs_original_folder() {
    let dir = TempDir::new();
    let other = TempDir::new();
    let (lever, mut peer, parent) = setup(&dir.0, &other.0);
    let task = working(&mut peer, &parent);
    let (_, newer) = send(&mut peer, Some(&parent), "Another topic");
    assert_eq!(text_of(&turn_events(&mut peer, &parent, newer)), "answered");
    assert_eq!(
        call(&mut peer, json!({"op":"stop","thread":parent,"turn":newer}))["reply"],
        "ok"
    );
    let db = store(&lever);
    expect_delivery(&db, "suppressed");
    db.execute("UPDATE task_groups SET folder_id='another folder'", [])
        .unwrap();
    let moved = open(&mut peer, &parent);
    let events = turn_events(&mut peer, &parent, moved);
    assert_eq!(events.last().unwrap()["event"], "failed", "{events:?}");
    assert!(!other.0.join("parent-prompts").exists());
    assert_eq!(
        resume(&mut peer, task["child"].as_str().unwrap())["turns"][0]["state"],
        "working"
    );
    assert_eq!(call(&mut peer, json!({"op":"stop","thread":parent}))["reply"], "ok");
}

#[test]
fn cancelling_a_move_waits_for_personal_access_before_sending_the_queue() {
    for from_person in [true, false] {
        let dir = TempDir::new();
        let other = TempDir::new();
        let (mut lever, _, parent, db) = failed_move(&dir.0, &other.0);
        lever.kill_and_wait();
        db.execute("UPDATE threads SET access_session_id=NULL", []).unwrap();
        db.execute("UPDATE queued SET from_person=?1", [from_person]).unwrap();
        let (_lever, mut peer) = reopen(&dir.0, &other.0);
        expect_delivery(&db, "held");
        select(&mut peer, &parent, "fixture", "fixture");
        assert!(resume(&mut peer, &parent)["pending_move"].is_null());
        assert_eq!(claims(&db), 0);
        let request = json!({"op":"send","thread":parent,"text":"Confirm the source"});
        let reply = call(&mut peer, request.clone());
        if from_person {
            assert_eq!(reply["reply"], "queued", "{reply}");
            wait_until("the earlier input and the new message to finish", || {
                db.query_row(
                    "SELECT count(*) FROM turns WHERE thread_id=?1 AND turn_number>2 AND state='done'",
                    [&parent],
                    |row| row.get::<_, i64>(0),
                )
                .unwrap()
                    == 2
            });
            assert_eq!(claims(&db), 2);
        } else {
            assert_eq!(reply["code"], "refused", "{reply}");
            assert!(reply["message"].as_str().unwrap().contains("another thread"), "{reply}");
            assert_eq!(claims(&db), 0);
            let id: String = db.query_row("SELECT id FROM queued", [], |row| row.get(0)).unwrap();
            assert_eq!(
                call(&mut peer, json!({"op":"unqueue","thread":parent,"queued":id}))["reply"],
                "ok"
            );
            assert_eq!(call(&mut peer, request)["turn"], 3);
            assert_eq!(text_of(&turn_events(&mut peer, &parent, 3)), "answered");
        }
        let record = resume(&mut peer, &parent);
        let turns = record["turns"].as_array().unwrap();
        assert_eq!(turns.len(), if from_person { 4 } else { 3 });
        if from_person {
            assert_eq!(turns[2]["message"], "First queued message");
        }
        assert_eq!(turns.last().unwrap()["message"], "Confirm the source");
        assert!(
            db.query_row(
                "SELECT access_instance='fixture' AND access_session_id=harness_session_id FROM threads WHERE id=?1",
                [&parent],
                |row| row.get::<_, bool>(0)
            )
            .unwrap()
        );
        expect_delivery(&db, "held");
        assert!(!other.0.join("parent-prompts").exists());
    }
}

#[test]
fn a_handoff_keeps_failed_repeat_evidence_apart_from_private_and_subsequent_work() {
    handoff_after_unsent_repeats("failed");
}

#[test]
fn a_handoff_keeps_stopped_repeat_evidence_apart_from_private_and_subsequent_work() {
    handoff_after_unsent_repeats("stopped");
}

fn end_before_dispatch(dir: &Path, peer: &mut UnixStream, parent: &str, index: usize, outcome: &str) {
    use super::super::recovery::{decision, tasks};

    let held = &tasks(peer, parent)[index];
    let repeat = decision(parent, held, json!({"kind":"send-again","task":held["id"]}));
    let marker = dir.join(if outcome == "failed" {
        "tools-error"
    } else {
        "hold-review"
    });
    std::fs::write(&marker, "").unwrap();
    assert_eq!(call(peer, repeat)["reply"], "ok");
    if outcome == "stopped" {
        wait_until("checking the repeated assignment", || {
            dir.join("checking-review").exists()
        });
        std::fs::remove_file(dir.join("checking-review")).unwrap();
        let stop = json!({"op":"stop","thread":held["child"]["thread"]});
        assert_eq!(call(peer, stop)["reply"], "ok");
        std::fs::remove_file(&marker).unwrap();
    }
    wait_until("the repeat to end before dispatch", || {
        tasks(peer, parent)[index]["state"] == outcome
    });
    if outcome == "failed" {
        std::fs::remove_file(marker).unwrap();
    }
}

fn handoff_after_unsent_repeats(outcome: &str) {
    use super::super::recovery::{decision, tasks};

    let dir = TempDir::new();
    let other = TempDir::new();
    let (mut lever, mut peer, parent) = setup(&dir.0, &other.0);
    let (_, receipt) = group(&mut peer, &dir.0, &parent, &["long command", "Which change?", "wait"]);
    let first = receipt["tasks"][0]["child"].as_str().unwrap();
    let last = receipt["tasks"][2]["child"].as_str().unwrap();
    wait_until("the command, private question and partial answer", || {
        let live = tasks(&mut peer, &parent);
        live[0]["activity"].as_str().is_some_and(|a| a.contains("cargo test"))
            && live[1]["waiting"] == true
            && resume(&mut peer, last)["turns"][0]["answer"] == "waiting"
    });
    lever.kill_and_wait();
    let (lever, mut peer) = reopen(&dir.0, &other.0);
    call(&mut peer, json!({"op":"models","instance":"other","cwd":"/tmp"}));
    let repeat = |task: &Value| decision(&parent, task, json!({"kind":"send-again","task":task["id"]}));
    for index in [0, 1] {
        end_before_dispatch(&dir.0, &mut peer, &parent, index, outcome);
        expect_delivery(&store(&lever), "held");
    }
    let follow = call(&mut peer, json!({"op":"send","thread":first,"text":"Private review"}));
    assert_eq!(follow["reply"], "sent", "{follow}");
    assert_eq!(text_of(&turn_events(&mut peer, first, 3)), "Independent answer");
    let held = tasks(&mut peer, &parent);
    let again = repeat(&held[2]);
    assert_eq!(call(&mut peer, again.clone())["reply"], "ok");
    wait_until("the one dispatched repeat", || {
        resume(&mut peer, last)["turns"][1]["answer"] == "waiting"
    });
    let turn = open(&mut peer, &parent);
    assert_eq!(text_of(&turn_events(&mut peer, &parent, turn)), "answered");
    let context = &prompts(&other.0)[0];
    let snapshot: Vec<Value> =
        serde_json::from_str(context.lines().find(|line| line.starts_with("[{")).unwrap()).unwrap();
    assert_eq!(snapshot.len(), 3);
    for task in &snapshot[..2] {
        assert_eq!(task["state"], outcome, "{task}");
        assert_eq!(task["child"]["turn"], 2);
        assert_eq!(task["prompt_may_have_been_sent"], true);
        assert_eq!(task["decisions"], json!([]));
    }
    assert_eq!(snapshot[0]["progress_turn"], 1);
    assert!(snapshot[0]["partial"].as_str().unwrap().contains("cargo test"));
    assert!(snapshot[1].get("partial").is_none() && snapshot[1].get("progress_turn").is_none());
    assert_eq!(snapshot[2]["progress"], "waiting");
    assert!(snapshot[2].get("progress_turn").is_none() && snapshot[2].get("partial").is_none());
    for private in ["Which change", "Question", "Private review", "Independent answer"] {
        assert!(!context.contains(private), "{private}");
    }
    assert!(context.contains("Do not repeat an uncertain action."));
    assert_eq!(context.contains("what can still be done"), outcome == "failed");
    assert!(!context.contains("person chose to return"));
    let stop = json!({"op":"stop-group","thread":parent,"group":receipt["group"]});
    assert_eq!(call(&mut peer, stop)["reply"], "ok");
    assert_eq!(call(&mut peer, again)["code"], "refused");
    wait_until("the stopped repeat", || {
        tasks(&mut peer, &parent)[2]["state"] == "stopped"
    });
    let stopped = tasks(&mut peer, &parent);
    assert!(stopped[2].get("progress_turn").is_none() && stopped[2].get("prompt_may_have_been_sent").is_none());
    expect_delivery(&store(&lever), "suppressed");
    assert_eq!(
        std::fs::read_to_string(dir.0.join("reviews")).unwrap().lines().count(),
        5
    );
}

#[test]
fn recovery_waits_for_the_person_to_finish_the_move_and_returns_only_to_the_new_parent_session() {
    use super::super::recovery::{decision, tasks};

    let dir = TempDir::new();
    let other = TempDir::new();
    let (mut lever, mut peer, parent) = setup(&dir.0, &other.0);
    std::fs::write(dir.0.join("hold-review"), "").unwrap();
    let accepted = call(&mut peer, limited_task(&parent, "one", "Private review"));
    wait_until("the original final check", || dir.0.join("checking-review").exists());
    lever.kill_and_wait();
    std::fs::remove_file(dir.0.join("hold-review")).unwrap();
    let (lever, mut peer) = reopen(&dir.0, &other.0);
    call(&mut peer, json!({"op":"models","instance":"other","cwd":"/tmp"}));
    let held = tasks(&mut peer, &parent);
    let action = json!({"kind":"resume","task":accepted["tasks"][0]["task"]});
    let before = decision(&parent, &held[0], action.clone());
    let marked = |peer: &mut UnixStream| {
        let list = call(peer, json!({"op":"list"}));
        let owner = list["threads"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["thread"] == parent)
            .unwrap();
        owner["result_on_hold"] == true
    };
    assert!(marked(&mut peer));
    select(&mut peer, &parent, "other", "fixture");
    assert!(!marked(&mut peer));
    select(&mut peer, &parent, "fixture", "fixture");
    assert!(marked(&mut peer));
    select(&mut peer, &parent, "other", "fixture");
    assert!(!marked(&mut peer));
    assert_eq!(call(&mut peer, before.clone())["code"], "refused");
    assert!(!dir.0.join("reviews").exists());
    let n = open(&mut peer, &parent);
    assert_eq!(text_of(&turn_events(&mut peer, &parent, n)), "answered");
    assert!(marked(&mut peer));
    let current = tasks(&mut peer, &parent);
    assert_eq!(call(&mut peer, before)["code"], "refused");
    let resume = decision(&parent, &current[0], action);
    let mut drawer = handshake(&lever.surface);
    crate::common::resume(&mut drawer, &parent);
    let result = call(&mut peer, resume);
    assert_eq!(result["reply"], "ok", "{result}");
    let results = report(&mut drawer, &parent, n);
    assert_eq!(results[0]["answer"], "Independent answer");
    assert_eq!(results[0]["id"], accepted["tasks"][0]["task"]);
    assert_eq!(results[0]["child"]["thread"], accepted["tasks"][0]["child"]);
    assert_eq!(
        std::fs::read_to_string(dir.0.join("reviews")).unwrap(),
        "Private review\n"
    );
    let received = prompts(&other.0);
    assert_eq!(received.len(), 2);
    assert!(received[1].contains("Independent answer") && !received[1].contains("Private review"));
}
