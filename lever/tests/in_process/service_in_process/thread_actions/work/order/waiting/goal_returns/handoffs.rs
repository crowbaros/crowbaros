use super::*;

fn reminder_handoff(goal: bool, file: bool) -> (Working, String, String) {
    let work = parent_on(HarnessKind::ClaudeCode, FULL);
    let (mut work, parent) = if goal {
        start_linked(work, "fake")
    } else {
        let parent = work.parent.clone();
        (work, parent)
    };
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
    if file {
        let reply = work.calls_tool(
            &middle,
            "set_wait",
            json!({"on":"file_changed","path":"proof.txt","note":"Check the second chapter."}),
        );
        assert_eq!(reply["ok"], true, "{reply}");
    } else {
        wait(&mut work, "Check the second chapter.");
    }
    retire_for_handoff(&mut work, &middle);
    (work, parent, middle)
}

fn promote_recipient(work: &mut Working, middle: &str) {
    let given = work.task_id(middle);
    let reply = person(&mut work.pair, &json!({"op":"promote","thread":middle,"task":given}));
    assert_eq!(reply["reply"], "ok", "{reply}");
}

fn delete_former_parent(work: &mut Working, parent: &str, middle: &str, turn: u64) {
    work.finishes(parent, turn);
    assert!(work.prompt_in(parent, turn + 1).is_some());
    work.finishes(parent, turn + 1);
    let pair = &mut work.pair;
    let deleting = pair.service.handle_request(
        PERSON,
        true,
        false,
        &json!({"op":"delete","thread":parent}),
        &mut pair.log,
    );
    assert!(deleting.reply.is_none(), "{:?}", deleting.reply);
    pair.harness.push_event(HarnessEvent::SessionDeleted {
        thread_id: parent.to_owned(),
        result: Ok(()),
    });
    work.rows_until(|w| w.text("SELECT count(*)||'' FROM threads WHERE id=?1", parent) == "0");
    assert_eq!(
        work.text("SELECT count(*)||'' FROM tasks WHERE child_thread=?1", middle),
        "0"
    );
    assert_eq!(
        work.text("SELECT count(*)||'' FROM promotions WHERE child_thread=?1", middle),
        "1"
    );
}

#[test]
fn a_promoted_goal_reminder_rechecks_the_folder_and_file_before_sending_its_handoff() {
    for (file, replaced) in [(false, false), (false, true), (true, false), (true, true)] {
        let (mut work, _, middle) = reminder_handoff(true, file);
        if file {
            std::fs::write(work.pair.project.join("proof.txt"), "Ready.").unwrap();
        } else {
            wake_nested_reminder(&work, &middle);
        }
        work.rows_until(|w| w.pair.count("turns WHERE turn_number=3") == 1);
        assert_eq!(
            work.pair
                .count("goal_turns WHERE turn=3 AND assignment IS NOT NULL AND wake_wait IS NOT NULL"),
            1
        );
        promote_recipient(&mut work, &middle);
        assert_eq!(
            work.pair
                .count("goal_turns WHERE turn=3 AND assignment IS NOT NULL AND wake_wait IS NOT NULL"),
            0
        );
        let _outside = (file && replaced).then(|| replace_proof(&work));
        if !file && replaced {
            replace_project(&work);
        }
        open_on(&mut work, &middle, "fresh", FULL, MODEL);
        let prompt = work.prompt_in(&middle, 3);
        if replaced {
            assert!(prompt.is_none(), "file={file} replaced={replaced}");
            assert_eq!(work.turn_state(&middle, 3), "failed");
        } else {
            let prompt = prompt.unwrap_or_else(|| {
                panic!(
                    "{}",
                    work.text("SELECT error FROM turns WHERE thread_id=?1 AND turn_number=3", &middle)
                )
            });
            assert!(
                prompt.contains("Check the first chapter.") && prompt.contains("Check the second chapter."),
                "{prompt}"
            );
            done_once(&mut work, &middle);
        }
    }
}

#[test]
fn a_promoted_reminder_reports_a_failed_read_of_its_goal() {
    let error = failed_handoff(|work, _| {
        work.pair
            .db
            .execute_batch("ALTER TABLE goal_revisions RENAME COLUMN action TO unavailable")
            .unwrap();
    });
    assert!(error.contains("Could not check which goal owns this work"), "{error}");
}

#[test]
fn a_promoted_reminder_reports_a_failed_read_of_its_parent() {
    let error = failed_handoff(|work, middle| {
        assert_eq!(
            work.pair
                .db
                .execute(
                    "UPDATE promotions SET group_id=CAST(group_id AS BLOB) WHERE child_thread=?1",
                    [middle]
                )
                .unwrap(),
            1
        );
    });
    assert!(error.contains("could not read the task's parent"), "{error}");
}

fn failed_handoff(change: impl FnOnce(&Working, &str)) -> String {
    let (mut work, _, middle) = reminder_handoff(true, false);
    wake_nested_reminder(&work, &middle);
    work.rows_until(|w| w.pair.count("turns WHERE turn_number=3") == 1);
    open_on(&mut work, &middle, "fresh", FULL, MODEL);
    wait_for_reminder_check(&mut work, &middle);
    promote_recipient(&mut work, &middle);
    change(&work, &middle);
    assert!(work.prompt_in(&middle, 3).is_none());
    assert_eq!(work.turn_state(&middle, 3), "failed");
    assert!(
        !work
            .pair
            .harness
            .calls()
            .iter()
            .any(|call| matches!(call, RecordedCall::SendPrompt { thread_id, turn: 3, .. } if thread_id == &middle))
    );
    work.text("SELECT error FROM turns WHERE thread_id=?1 AND turn_number=3", &middle)
}

#[test]
fn a_reminder_keeps_its_handoff_across_promotion_and_restart_during_an_access_choice() {
    check_access_choice(false);
}

#[test]
fn a_goal_reminder_keeps_its_handoff_across_promotion_and_restart_during_an_access_choice() {
    check_access_choice(true);
}

fn check_access_choice(goal: bool) {
    #[derive(Debug)]
    enum Parent {
        Unchanged,
        Revoked,
        Deleted,
    }
    for (promote, restart, state) in [
        (true, false, Parent::Unchanged),
        (false, true, Parent::Unchanged),
        (true, true, Parent::Unchanged),
        (false, true, Parent::Revoked),
        (true, true, Parent::Revoked),
        (true, true, Parent::Deleted),
    ] {
        let (mut work, parent, middle) = reminder_handoff(goal, false);
        work.pair
            .db
            .execute("UPDATE threads SET mode='auto' WHERE id=?1", [&middle])
            .unwrap();
        if goal {
            assert_eq!(
                work.pair
                    .db
                    .execute("UPDATE goal_wakes SET mode='auto' WHERE wait_id IS NOT NULL", [])
                    .unwrap(),
                1
            );
        }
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
            promote_recipient(&mut work, &middle);
        }
        if matches!(state, Parent::Deleted) {
            delete_former_parent(&mut work, &parent, &middle, if goal { 2 } else { 1 });
        }
        if restart {
            work = work.restart_with_every_harness(HarnessKind::ClaudeCode);
        }
        let reply = person(
            &mut work.pair,
            &json!({"op":"answer","thread":middle,"request":request,"answer":"ask-first"}),
        );
        assert_eq!(reply["reply"], "ok", "{reply}");
        if matches!(state, Parent::Revoked) {
            assert_eq!(
                work.pair
                    .db
                    .execute("UPDATE threads SET project_state='unavailable' WHERE id=?1", [&parent])
                    .unwrap(),
                1
            );
        }
        open_on(&mut work, &middle, "fresh", "ask-first", MODEL);
        if matches!(state, Parent::Revoked) && !promote {
            assert!(work.prompt_in(&middle, 3).is_none());
            assert_eq!(work.turn_state(&middle, 3), "failed");
            continue;
        }
        let prompt = work.prompt_in(&middle, 3).unwrap_or_else(|| {
            panic!(
                "promote={promote} restart={restart} parent={state:?} {}",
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
