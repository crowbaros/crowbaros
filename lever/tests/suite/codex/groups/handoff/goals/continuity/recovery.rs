use super::*;

#[test]
fn goal_handoff_recovery_a_selected_acp_session_without_modes_never_takes_goals_or_live_work() {
    for with_work in [false, true] {
        let dir = TempDir::new();
        let mut project = Project::new(&dir.0, named_destination(&dir.0, false, 0));
        let tasks = with_work.then(|| project.group(&dir.0, "wait").1);
        let sent = call(
            &mut project.peer,
            json!({"op":"send","thread":project.parent,"instance":"other","model":"other-model",
            "mode":"full-access","text":"Continue here"}),
        );
        assert_eq!(sent["reply"], "sent", "{sent}");
        let events = turn_events(&mut project.peer, &project.parent, sent["turn"].as_u64().unwrap());
        assert_eq!(events.last().unwrap()["event"], "failed", "{events:?}");
        let received = fs::read_to_string(dir.0.join("receiving.log")).unwrap();
        assert!(!received.contains("session/prompt") && !received.contains("Review the index"));
        let original = resume(&mut project.peer, &project.parent);
        assert_eq!(original["session_instance"], "fixture");
        assert!(original["pending_move"].is_object());
        if let Some(tasks) = tasks {
            let child = tasks[0]["child"].as_str().unwrap();
            assert!(!received.contains(child));
            assert_eq!(resume(&mut project.peer, child)["turns"][0]["state"], "working");
            expect_delivery(&store(&project.lever), "collecting");
            select(&mut project.peer, &project.parent, "fixture", "fixture");
            assert_eq!(
                call(&mut project.peer, json!({"op":"stop","thread":project.parent}))["reply"],
                "ok"
            );
        }
    }
}

fn change_after_slash(failed: bool, change_model: bool) {
    let dir = TempDir::new();
    let other = TempDir::new();
    fs::write(other.0.join("second-model"), "").unwrap();
    let mut project = Project::new(&dir.0, receiver(&other.0));
    fs::write(
        dir.0.join("tool-calls"),
        json!([
            {"name":"set_wait","arguments":{"on":"notification_arrived"}}
        ])
        .to_string(),
    )
    .unwrap();
    let source = project.linked("watch", "Use the review tools");
    let receipt = tool_results(&mut project.peer, &project.parent, source);
    let wait = receipt["replies"][0]["wait"].as_str().unwrap();
    if failed {
        let sent = call(
            &mut project.peer,
            json!({"op":"send","thread":project.parent,"instance":"other",
            "model":"fixture","mode":"unrestricted","text":"/failed-handoff"}),
        );
        assert_eq!(sent["turn"], source + 1, "{sent}");
        let events = turn_events(&mut project.peer, &project.parent, source + 1);
        assert_eq!(events.last().unwrap()["event"], "failed", "{events:?}");
    } else {
        assert_eq!(slash(&mut project), source + 1);
    }
    let current = resume(&mut project.peer, &project.parent);
    assert_eq!(current["session_instance"], "other");
    assert!(current["pending_move"].is_null());
    if change_model {
        select(&mut project.peer, &project.parent, "other", "basic");
    } else {
        let changed = call(
            &mut project.peer,
            json!({"op":"set-mode","thread":project.parent,"mode":"read-only"}),
        );
        assert_eq!(changed["reply"], "mode-set", "{changed}");
    }
    assert_eq!(ordinary(&mut project), source + 2);
    let current = resume(&mut project.peer, &project.parent);
    assert_eq!(current["model"], if change_model { "basic" } else { "fixture" });
    assert_eq!(current["mode"], if change_model { "unrestricted" } else { "read-only" });
    let db = store(&project.lever);
    let unmoved: bool = db
        .query_row(
            "SELECT instance='fixture' AND pending_move IS NULL AND recipient IS NULL FROM goal_wakes WHERE wait_id=?1",
            [wait],
            |row| row.get(0),
        )
        .unwrap();
    assert!(unmoved);
    let mut surface = handshake(&project.lever.surface);
    assert_eq!(
        call(&mut surface, json!({"op":"notified","app":"Editor"}))["reply"],
        "ok"
    );
    wait_until("the event to be held at the original access", || {
        let row = &project.page()["goals"][0]["continuations"][0];
        assert!(row["return_turn"].is_null(), "{row}");
        row["state"] == "held"
    });
    assert_eq!(ordinary(&mut project), source + 3);
    let received = prompts(&other.0);
    assert_eq!(received.len(), 3);
    assert_eq!(received[0], if failed { "/failed-handoff" } else { "/custom" });
    assert!(received[1].contains("Review the index") && received[1].contains("Get approval before printing"));
    assert!(!received[1].contains("<thread-history>"));
    assert_eq!(received[2], "Continue here");
}

#[test]
fn goal_handoff_recovery_a_failed_slash_move_allows_a_replacement_model_without_redirecting_waits() {
    change_after_slash(true, true);
}

#[test]
fn goal_handoff_recovery_a_failed_slash_move_allows_narrower_access_without_redirecting_waits() {
    change_after_slash(true, false);
}

#[test]
fn goal_handoff_recovery_a_successful_slash_move_allows_a_replacement_model_without_redirecting_waits() {
    change_after_slash(false, true);
}

#[test]
fn goal_handoff_recovery_a_successful_slash_move_allows_narrower_access_without_redirecting_waits() {
    change_after_slash(false, false);
}
