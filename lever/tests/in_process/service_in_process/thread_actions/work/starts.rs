use super::*;

pub(super) const DELAY: Duration = Duration::from_secs(600);

fn waiting() -> Working {
    let mut pair = parent("full-access");
    pair.service.set_start_again_after(DELAY);
    let reply = pair.response(&give(&pair, "one", None));
    let child = accepted(&reply);
    offer_high(&pair, "child");
    drive_init_and_session(
        &mut pair.service,
        &pair.harness,
        &mut pair.log,
        &child,
        "child",
        "full-access",
    );
    let working = Working {
        parent: pair.caller.clone(),
        pair,
        child,
    };
    fail_folder_check(working, 1)
}

pub(super) fn fail_folder_check(mut working: Working, start: u8) -> Working {
    let child = working.child.clone();
    let deadline = Instant::now() + LIMIT;
    let mut answered = 0;
    let failed = "SELECT starts||start_failure||last_start_failed FROM tasks WHERE child_thread=?1";
    while working.text(failed, &child) != format!("{start}folder-check1") {
        assert!(Instant::now() < deadline, "{:?}", working.pair.harness.calls());
        let pair = &mut working.pair;
        let calls = pair.harness.calls();
        for call in &calls[answered..] {
            if let RecordedCall::SetSessionModel {
                thread_id,
                turn: Some(turn),
                model,
                ..
            } = call
                && *thread_id == child
            {
                pair.harness.push_event(HarnessEvent::ModelSet {
                    thread_id: child.clone(),
                    turn: Some(*turn),
                    model: model.clone(),
                    catalog: None,
                });
            }
        }
        answered = calls.len();
        pair.service.expire_project_checks_for_test();
        pair.service.on_harness_readable(&mut pair.log);
        pair.service.on_wake(&mut pair.log);
        std::thread::sleep(Duration::from_millis(1));
    }
    working
}

#[test]
fn files_changed_while_work_waits_to_start_again_are_not_counted_as_the_childs() {
    let mut working = waiting();
    let (parent, child) = (working.parent.clone(), working.child.clone());
    let project = working.pair.project.clone();
    std::fs::write(project.join("during-the-wait.md"), "the person's\n").unwrap();
    working.pair.service.start_again_after(DELAY * 4, &mut working.pair.log);
    working.pair.harness.take_calls();
    assert!(working.open(1, "full-access").is_some());
    std::fs::write(project.join("during-the-work.md"), "someone's\n").unwrap();
    working.end(&child, 1);
    working.end(&parent, 1);
    let results = working.prompt_in(&parent, 2).unwrap();
    let evidence: Value = serde_json::from_str(results.lines().find(|line| line.starts_with('[')).unwrap()).unwrap();
    assert_eq!(evidence[0]["files"]["comparison"], "complete", "{results}");
    let unattributed = evidence[0]["files"]["unattributed"].to_string();
    assert!(unattributed.contains("during-the-work.md"), "{results}");
    assert!(!unattributed.contains("during-the-wait.md"), "{results}");
}

#[test]
fn work_made_independent_while_it_waits_starts_no_harness() {
    let mut working = waiting();
    let child = working.child.clone();
    assert_eq!(working.promote()["reply"], "ok");
    let spawned = working.pair.harness.spawns();
    working.pair.service.start_again_after(DELAY * 4, &mut working.pair.log);
    working.settle(&child);
    assert_eq!(working.pair.harness.spawns(), spawned);
    assert_eq!(working.task(), "failed");
    let task = json!({"op":"tasks","thread":working.parent});
    let task = person(&mut working.pair, &task)["tasks"][0].clone();
    assert!(task["error"].as_str().unwrap().contains("became independent"), "{task}");
}

#[test]
fn work_that_never_starts_reports_no_changed_files() {
    exhausted_starts(false);
}

#[test]
fn project_capacity_exhausted_starts_wait_for_the_failed_outcome_to_save() {
    exhausted_starts(true);
}

fn exhausted_starts(delayed: bool) {
    let mut working = waiting();
    let (parent, child) = (working.parent.clone(), working.child.clone());
    for start in [2, 3] {
        working.pair.service.start_again_after(DELAY * 4, &mut working.pair.log);
        offer_high(&working.pair, "child");
        let pair = &mut working.pair;
        drive_init_and_session(
            &mut pair.service,
            &pair.harness,
            &mut pair.log,
            &child,
            "child",
            "full-access",
        );
        std::fs::write(pair.project.join("notes.md"), format!("{start}")).unwrap();
        if delayed && start == 3 {
            pair.db
                .execute_batch(
                    "CREATE TRIGGER deny_failure BEFORE UPDATE OF state ON tasks
                 WHEN NEW.state='failed' BEGIN SELECT RAISE(ABORT,'full'); END;",
                )
                .unwrap();
        }
        working = fail_folder_check(working, start);
    }
    if delayed {
        let project = working.text("SELECT project_id FROM threads WHERE id=?1", &parent);
        let send = json!({"op":"send","project":project,"conversation":project,"draft_key":format!("{:032x}", 1),
            "text":"Check the project.","cwd":working.pair.project,"mode":"full-access","instance":"fake"});
        let sent = asking::by_person(&mut working.pair, &send);
        assert_eq!(sent["reply"], "sent", "{sent}");
        let query = json!({"op":"project-goals","version":1,"project":project,"thread":sent["thread"]});
        let page = person(&mut working.pair, &query);
        assert_eq!(page["reply"], "project-goals", "{page}");
        let capacity = &page["capacity"];
        assert_eq!(capacity["running"], 0, "{capacity}");
        assert_eq!(capacity["waiting"], 1);
        assert_eq!(capacity["waiting_with_place"], 1);
        assert_eq!(
            capacity["tasks"][0]["waiting_for"],
            "Holding a project place · Saving the result"
        );
        working.pair.db.execute_batch("DROP TRIGGER deny_failure").unwrap();
    }
    working.settle(&child);
    assert_eq!(working.task(), "failed");
    assert_eq!(
        working.text(
            "SELECT count(*)||'' FROM turn_changes c JOIN turns t ON t.id=c.turn_id WHERE t.thread_id=?1",
            &child
        ),
        "0"
    );
    working.end(&parent, 1);
    let results = working.prompt_in(&parent, 2).unwrap();
    assert!(
        results.contains("\"prompt_sent\":false") && !results.contains("notes.md"),
        "{results}"
    );
}

#[test]
fn a_start_retry_waits_until_due_and_reuses_the_same_assignment() {
    let mut working = waiting();
    let child = working.child.clone();
    let task = working.task_id(&child);
    let spawned = working.pair.harness.spawns();
    working.pair.service.start_again_after(DELAY / 2, &mut working.pair.log);
    assert_eq!(working.pair.harness.spawns(), spawned);
    assert_eq!(
        working.text("SELECT starts||'' FROM tasks WHERE child_thread=?1", &child),
        "1"
    );
    working.pair.service.start_again_after(DELAY * 4, &mut working.pair.log);
    working.pair.harness.take_calls();
    assert!(working.open(1, "full-access").is_some());
    assert_eq!(working.task_id(&child), task);
    assert_eq!(
        working.text("SELECT starts||'' FROM tasks WHERE child_thread=?1", &child),
        "2"
    );
    assert_eq!(working.pair.count("tasks"), 1);
}

#[test]
fn stopping_a_group_while_a_start_waits_prevents_the_retry() {
    let mut working = waiting();
    let child = working.child.clone();
    let group = working.text("SELECT group_id FROM tasks WHERE child_thread=?1", &child);
    let stop = json!({"op":"stop-group","thread":working.parent,"group":group});
    let spawned = working.pair.harness.spawns();
    let reply = person(&mut working.pair, &stop);
    assert_eq!(reply["reply"], "ok", "{reply}");
    working.pair.service.start_again_after(DELAY * 4, &mut working.pair.log);
    working.settle(&child);
    assert_eq!(working.task(), "stopped");
    assert_eq!(working.pair.harness.spawns(), spawned);
    assert_eq!(
        working.text("SELECT starts||'' FROM tasks WHERE child_thread=?1", &child),
        "1"
    );
}
