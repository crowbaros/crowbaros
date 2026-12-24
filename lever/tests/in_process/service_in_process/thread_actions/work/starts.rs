use super::*;

const PAUSE: Duration = Duration::from_secs(600);

fn waiting() -> Working {
    let mut pair = parent("full-access");
    pair.service.set_start_again_after(PAUSE);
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
    fail_folder_check(working)
}

fn fail_folder_check(mut working: Working) -> Working {
    let child = working.child.clone();
    let deadline = Instant::now() + Duration::from_secs(3);
    let mut answered = 0;
    while working.text("SELECT start_failure FROM tasks WHERE child_thread=?1", &child) != "folder-check" {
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
    working.pair.service.start_again_after(PAUSE * 4, &mut working.pair.log);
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
    working.pair.service.start_again_after(PAUSE * 4, &mut working.pair.log);
    working.settle(&child);
    assert_eq!(working.pair.harness.spawns(), spawned);
    assert_eq!(working.task(), "failed");
    let error = working.text("SELECT error FROM turns WHERE thread_id=?1", &child);
    assert!(error.contains("became independent"), "{error}");
}
