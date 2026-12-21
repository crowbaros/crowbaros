use super::*;

fn stop() -> serde_json::Value {
    json!({"op":"stop-group","thread":"parent","group":"group"})
}

fn sibling(svc: &mut Service, handle: &FakeHarnessHandle, log: &mut Log, db: &rusqlite::Connection) -> String {
    db.execute_batch(
        "INSERT INTO task_groups (id,parent_thread,parent_turn,caller_key,request_hash,delivery,created_at,folder_id)
         SELECT 'other',parent_thread,parent_turn,'another',request_hash,'collecting',created_at,folder_id
         FROM task_groups WHERE id='group'",
    )
    .unwrap();
    second_assignment(svc, handle, log, db, "other", 0)
}

#[test]
fn only_the_named_group_stops_and_the_other_report_still_returns_once() {
    for person in [false, true] {
        let dir = TempDir::new();
        let (mut svc, handle, mut log, db, child) = collecting(&dir);
        let other = sibling(&mut svc, &handle, &mut log, &db);
        working_parent(&mut svc, &handle, &mut log);
        let queued = svc
            .handle_request(
                1,
                true,
                false,
                &json!({"op":"send","thread":child,"text":"Follow up"}),
                &mut log,
            )
            .reply
            .unwrap();
        assert_eq!(queued["reply"], "queued");
        handle.take_calls();
        let result = svc.handle_request(2, person, false, &stop(), &mut log);
        assert_eq!(result.reply.unwrap()["reply"], "ok");
        assert_eq!(task_cancellations(&handle), ["s-review"]);
        assert_eq!(task_delivery(&db), "suppressed");
        assert!(
            result
                .broadcasts
                .iter()
                .any(|b| b.thread_id == child && b.message["state"] == "dropped")
        );
        finish_turn(&mut svc, &handle, &mut log, &child, 1);
        finish_turn(&mut svc, &handle, &mut log, &other, 1);
        assert!(returns(&mut svc, &mut log).is_empty());
        assert_eq!(
            svc.handle_request(2, person, false, &stop(), &mut log).reply.unwrap()["reply"],
            "ok"
        );
        assert!(task_cancellations(&handle).is_empty());
        finish_turn(&mut svc, &handle, &mut log, "parent", 2);
        let report = returns(&mut svc, &mut log);
        assert_eq!(report.len(), 1);
        let text = report[0]["text"].as_str().unwrap();
        assert!(text.contains(&other) && !text.contains(&child));
        assert!(returns(&mut svc, &mut log).is_empty());
        let tasks = json!({"op":"tasks","thread":"parent"});
        let history = svc.handle_request(3, true, false, &tasks, &mut log).reply.unwrap();
        assert_eq!(history["tasks"][0]["state"], "done");
        assert!(history["tasks"][0].get("group_stopped").is_none());
        assert_eq!(history["tasks"][1]["state"], "stopped");
        assert_eq!(history["tasks"][1]["group_stopped"], true);
        drop(svc);
        let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
        let resume = svc
            .handle_request(4, false, false, &json!({"op":"resume","thread":"parent"}), &mut log)
            .reply
            .unwrap();
        assert_eq!(
            resume["turns"][0]["tasks"],
            json!([history["tasks"][1], history["tasks"][0]])
        );
        assert_eq!(task_delivery(&db), "suppressed");
        assert_eq!(saved_returns(&db), 1);
        assert!(returns(&mut svc, &mut log).is_empty());
        assert_eq!(handle.spawns(), 0);
        svc.shutdown(&mut log).unwrap();
    }
}

#[test]
fn stopping_one_of_two_waiting_returns_releases_only_the_other_report() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, db, child) = collecting(&dir);
    let other = sibling(&mut svc, &handle, &mut log, &db);
    working_parent(&mut svc, &handle, &mut log);
    finish_turn(&mut svc, &handle, &mut log, &child, 1);
    finish_turn(&mut svc, &handle, &mut log, &other, 1);
    let pending = task_events(&mut svc, &mut log);
    for group in ["group", "other"] {
        assert!(
            pending
                .iter()
                .any(|task| task["group"] == group && task["return_pending"] == true)
        );
    }
    let stopped = svc.handle_request(1, true, false, &stop(), &mut log);
    assert_eq!(stopped.reply.unwrap()["reply"], "ok");
    assert_eq!(task_delivery(&db), "suppressed");
    finish_turn(&mut svc, &handle, &mut log, "parent", 2);
    let events = svc.on_wake(&mut log).broadcasts;
    let reports = events
        .iter()
        .filter(|b| b.message["origin"] == "task-result" && b.message["event"] == "message")
        .collect::<Vec<_>>();
    assert_eq!(reports.len(), 1);
    let text = reports[0].message["text"].as_str().unwrap();
    assert!(text.contains(&other) && !text.contains(&child));
    assert!(events.iter().any(|b| b.message["event"] == "task"
        && b.message["task"]["group"] == "other"
        && b.message["task"].get("return_pending").is_none()
        && b.message["task"].get("group_stopped").is_none()));
    assert!(returns(&mut svc, &mut log).is_empty());
    assert_eq!(saved_returns(&db), 1);
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn stopping_a_ready_group_keeps_the_answer_and_does_not_stop_a_later_turn() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, db, child) = collecting(&dir);
    working_parent(&mut svc, &handle, &mut log);
    finish_turn(&mut svc, &handle, &mut log, &child, 1);
    let events = task_events(&mut svc, &mut log);
    assert_eq!(events.last().unwrap()["return_pending"], true);
    assert_eq!(events.last().unwrap(), &task_in_parent(&mut svc, &mut log));
    assert!(task_events(&mut svc, &mut log).is_empty());
    assert_eq!(task_delivery(&db), "ready");
    let send = json!({"op":"send","thread":child,"text":"New question"});
    assert_eq!(
        svc.handle_request(1, true, false, &send, &mut log).reply.unwrap()["turn"],
        2
    );
    handle.take_calls();
    let reply = svc.handle_request(1, false, false, &stop(), &mut log).reply.unwrap();
    assert_eq!(reply["reply"], "ok", "{reply}");
    assert!(task_cancellations(&handle).is_empty());
    assert_eq!(task_delivery(&db), "suppressed");
    finish_turn(&mut svc, &handle, &mut log, &child, 2);
    finish_turn(&mut svc, &handle, &mut log, "parent", 2);
    assert!(returns(&mut svc, &mut log).is_empty());
    let saved = task_in_parent(&mut svc, &mut log);
    assert_eq!(saved["state"], "done");
    assert_eq!(saved["group_stopped"], true);
    assert!(saved.get("return_pending").is_none());
    assert_eq!(saved["excerpt"], "ok-1");
    assert_eq!(saved_returns(&db), 0);
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn a_pending_start_and_both_unsettled_turns_stay_stopped_across_a_restart() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, db, child) = collecting(&dir);
    let second = second_assignment(&mut svc, &handle, &mut log, &db, "group", 1);
    handle.take_calls();
    db.execute_batch(
        "INSERT INTO tasks (id,group_id,position,instance,model,cwd,access,state,created_at)
         VALUES ('pending','group',2,'fake','example','/tmp','read-only','starting',4)",
    )
    .unwrap();
    let reply = svc.handle_request(1, true, false, &stop(), &mut log);
    assert_eq!(reply.reply.unwrap()["reply"], "ok");
    assert_eq!(task_cancellations(&handle), ["s-review", "s-next"]);
    assert!(
        reply
            .broadcasts
            .iter()
            .any(|b| b.message["task"]["id"] == "pending" && b.message["task"]["state"] == "stopped")
    );
    drop(svc);
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    let tasks = json!({"op":"tasks","thread":"parent"});
    let saved = svc.handle_request(2, true, false, &tasks, &mut log).reply.unwrap();
    assert_eq!(saved["tasks"].as_array().unwrap().len(), 3);
    for task in saved["tasks"].as_array().unwrap() {
        assert_eq!(task["state"], "stopped");
        assert_eq!(task["group_stopped"], true);
        assert!(task["ended"].is_number());
    }
    assert_eq!(saved["tasks"][0]["child"]["thread"], child);
    assert_eq!(saved["tasks"][1]["child"]["thread"], second);
    assert_eq!(task_delivery(&db), "suppressed");
    assert!(returns(&mut svc, &mut log).is_empty());
    assert_eq!(saved_returns(&db), 0);
    assert_eq!(handle.spawns(), 0);
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn retrying_an_unsaved_group_stop_does_not_block_the_sibling_return() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, db, child) = collecting(&dir);
    let other = sibling(&mut svc, &handle, &mut log, &db);
    db.execute_batch(
        "CREATE TRIGGER refuse_group_stop BEFORE UPDATE OF stop_scope ON tasks
         WHEN NEW.group_id='group' BEGIN SELECT RAISE(ABORT,'full'); END;",
    )
    .unwrap();
    handle.take_calls();
    let reply = svc.handle_request(1, true, false, &stop(), &mut log).reply.unwrap();
    assert_eq!(reply["code"], "storage-error");
    assert_eq!(task_cancellations(&handle), ["s-review"]);
    finish_turn(&mut svc, &handle, &mut log, &child, 1);
    finish_turn(&mut svc, &handle, &mut log, &other, 1);
    let report = returns(&mut svc, &mut log);
    assert_eq!(report.len(), 1);
    assert!(report[0]["text"].as_str().unwrap().contains(&other));
    assert_eq!(task_delivery(&db), "collecting");
    db.execute_batch("DROP TRIGGER refuse_group_stop").unwrap();
    let updates = task_events(&mut svc, &mut log);
    assert!(
        updates
            .iter()
            .any(|t| t["id"] == "check" && t["group_stopped"] == true && t["state"] == "stopped")
    );
    assert_eq!(task_delivery(&db), "suppressed");
    assert!(returns(&mut svc, &mut log).is_empty());
    assert_eq!(saved_returns(&db), 1);
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn only_a_person_with_an_unambiguous_group_and_parent_can_use_the_client_operation() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, db, child) = collecting(&dir);
    for person in [true, false] {
        for frame in [
            json!({"op":"stop-group","thread":"parent"}),
            json!({"op":"stop-group","thread":"parent","group":" "}),
            json!({"op":"stop-group","thread":"parent","group":"check"}),
            json!({"op":"stop-group","thread":"parent","group":"group","turn":1}),
            json!({"op":"stop-group","thread":child,"group":"group"}),
            json!({"op":"stop","thread":"parent","group":"group"}),
            json!({"op":"stop-all","group":"group"}),
        ] {
            let reply = svc.handle_request(2, person, false, &frame, &mut log).reply.unwrap();
            assert_eq!(reply["reply"], "error", "{frame}: {reply}");
        }
        let denied = svc.handle_thread_request(2, person, "parent", &stop(), &mut log);
        assert_eq!(denied.reply.unwrap()["code"], "refused");
        let unknown = svc.handle_request_from(2, person, false, None, &stop(), &mut log);
        assert_eq!(unknown.reply.unwrap()["code"], "refused");
    }
    assert_eq!(task_delivery(&db), "collecting");
    assert!(task_cancellations(&handle).is_empty());
    finish_turn(&mut svc, &handle, &mut log, &child, 1);
    assert_eq!(returns(&mut svc, &mut log).len(), 1);
    let late = svc.handle_request(1, true, false, &stop(), &mut log).reply.unwrap();
    assert_eq!(late["code"], "refused");
    assert_eq!(task_delivery(&db), "delivered");
    svc.shutdown(&mut log).unwrap();
}
