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

fn cancel_from_parent(svc: &mut Service, handle: &FakeHarnessHandle, log: &mut Log) {
    let (auth, _) = mcp_credentials(handle, "parent");
    let request = json!({"op":"mcp-call","meta_session":"s-parent","auth":auth,
                         "tool":"cancel_task","arguments":{"group":"group"}});
    let reply = svc.handle_request(2, false, true, &request, log).reply.unwrap();
    assert_eq!(reply["ok"], true, "{reply}");
}

fn stop_from_person(svc: &mut Service, _: &FakeHarnessHandle, log: &mut Log) {
    let reply = svc.handle_request(1, true, false, &stop(), log).reply.unwrap();
    assert_eq!(reply["reply"], "ok", "{reply}");
}

fn only_sibling_returns(
    svc: &mut Service,
    handle: &FakeHarnessHandle,
    log: &mut Log,
    db: &rusqlite::Connection,
    other: &str,
) {
    finish_turn(svc, handle, log, other, 1);
    assert!(returns(svc, log).is_empty());
    finish_turn(svc, handle, log, "parent", 2);
    let report = returns(svc, log);
    assert_eq!(report.len(), 1);
    assert!(report[0]["text"].as_str().unwrap().contains(other));
    assert!(returns(svc, log).is_empty());
    assert_eq!(saved_returns(db), 1);
    assert_eq!(task_delivery(db), "suppressed");
}

#[test]
fn the_parent_stops_a_continuation_when_the_first_helper_arrives_after_group_stop() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, db, child) = collecting_with(&dir, HarnessKind::OpenCode, false);
    working_parent(&mut svc, &handle, &mut log);
    handle.take_calls();
    cancel_from_parent(&mut svc, &handle, &mut log);
    assert_eq!(task_cancellations(&handle), ["s-review"]);
    handle.push_event(task_helper(&child, "working"));
    svc.on_harness_readable(&mut log);
    assert_eq!(task_cancellations(&handle), ["helper"]);
    handle.push_events([
        HarnessEvent::PromptFinished {
            thread_id: child.clone(),
            turn: 1,
            outcome: TurnOutcome::Done,
        },
        task_helper(&child, "done"),
        HarnessEvent::TextChunk {
            thread_id: child.clone(),
            text: "Late continuation".into(),
        },
    ]);
    svc.on_harness_readable(&mut log);
    assert_eq!(task_cancellations(&handle), ["s-review"]);
    handle.push_event(HarnessEvent::PromptFinished {
        thread_id: child,
        turn: 2,
        outcome: TurnOutcome::Stopped,
    });
    svc.on_harness_readable(&mut log);
    assert!(returns(&mut svc, &mut log).is_empty());
    assert_eq!(task_in_parent(&mut svc, &mut log)["state"], "stopped");
    assert_eq!(task_delivery(&db), "suppressed");
    svc.shutdown(&mut log).unwrap();
}

fn queue_follow_up(svc: &mut Service, log: &mut Log, child: &str) -> String {
    let follow = json!({"op":"send","thread":child,"text":"Follow up"});
    let reply = svc.handle_request(1, true, false, &follow, log).reply.unwrap();
    assert_eq!(reply["reply"], "queued", "{reply}");
    reply["queued"].as_str().unwrap().to_owned()
}

fn finish_stopped_continuation(
    svc: &mut Service,
    handle: &FakeHarnessHandle,
    log: &mut Log,
    db: &rusqlite::Connection,
    child: &str,
) {
    assert_eq!(task_cancellations(handle), ["s-review"]);
    assert_eq!(
        db.query_row(
            "SELECT state FROM queued WHERE thread_id=?1 AND text='Follow up'",
            [child],
            |row| row.get::<_, String>(0)
        )
        .unwrap(),
        "queued"
    );
    finish_turn(svc, handle, log, child, 2);
    check_personal_follow_up(svc, handle, log, child, 3);
    assert!(returns(svc, log).is_empty());
    assert_eq!(task_in_parent(svc, log)["state"], "stopped");
    assert_eq!(task_delivery(db), "suppressed");
}

#[test]
fn a_queued_follow_up_does_not_release_the_first_helper_reported_after_group_stop() {
    for stop_group in [cancel_from_parent, stop_from_person] {
        let dir = TempDir::new();
        let (mut svc, handle, mut log, db, child) = collecting_with(&dir, HarnessKind::OpenCode, false);
        working_parent(&mut svc, &handle, &mut log);
        handle.take_calls();
        stop_group(&mut svc, &handle, &mut log);
        assert_eq!(task_cancellations(&handle), ["s-review"]);
        finish_turn(&mut svc, &handle, &mut log, &child, 1);
        queue_follow_up(&mut svc, &mut log, &child);
        handle.push_event(task_helper(&child, "working"));
        svc.on_harness_readable(&mut log);
        assert_eq!(task_cancellations(&handle), ["helper"]);
        handle.push_events([
            task_helper(&child, "done"),
            HarnessEvent::TextChunk {
                thread_id: child.clone(),
                text: "Late continuation".into(),
            },
        ]);
        svc.on_harness_readable(&mut log);
        finish_stopped_continuation(&mut svc, &handle, &mut log, &db, &child);
        svc.shutdown(&mut log).unwrap();
    }
}

#[test]
fn the_parent_stops_a_buffered_continuation_before_it_can_resume_the_assignment() {
    for stop_group in [cancel_from_parent, stop_from_person] {
        let dir = TempDir::new();
        let (mut svc, handle, mut log, db, child) = collecting_with(&dir, HarnessKind::OpenCode, false);
        working_parent(&mut svc, &handle, &mut log);
        buffer_continuation(&mut svc, &handle, &mut log, &child);
        handle.take_calls();
        stop_group(&mut svc, &handle, &mut log);
        queue_follow_up(&mut svc, &mut log, &child);
        svc.on_wake(&mut log);
        finish_stopped_continuation(&mut svc, &handle, &mut log, &db, &child);
        svc.shutdown(&mut log).unwrap();
    }
}

fn queue_states(db: &rusqlite::Connection, child: &str) -> Vec<(String, String)> {
    db.prepare("SELECT id,state FROM queued WHERE thread_id=?1 ORDER BY seq")
        .unwrap()
        .query_map([child], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

fn check_restarted_queue(dir: &TempDir, db: &rusqlite::Connection, child: &str, expected: &[(String, String)]) {
    let (mut svc, handle, mut log, _) = build_service(dir, full_capabilities(), None);
    assert_eq!(queue_states(db, child), expected);
    let resume = json!({"op":"resume","thread":child});
    let reply = svc.handle_request(1, true, false, &resume, &mut log).reply.unwrap();
    let messages = reply["turns"][0]["queued"].as_array().unwrap();
    assert_eq!(messages.len(), expected.len());
    for (message, (id, state)) in messages.iter().zip(expected) {
        assert_eq!(message["queued"], *id);
        assert_eq!(message["state"], *state);
    }
    assert_eq!(task_in_parent(&mut svc, &mut log)["state"], "stopped");
    assert_eq!(task_delivery(db), "suppressed");
    assert!(returns(&mut svc, &mut log).is_empty());
    assert_eq!(handle.spawns(), 0);
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn a_message_queued_after_group_stop_survives_a_restart_before_the_assignment_settles() {
    for (by_person, previous) in [(false, Some("queued")), (true, Some("dropped")), (true, None)] {
        let dir = TempDir::new();
        let (mut svc, handle, mut log, db, child) = collecting_with(&dir, HarnessKind::OpenCode, false);
        working_parent(&mut svc, &handle, &mut log);
        buffer_continuation(&mut svc, &handle, &mut log, &child);
        let mut expected = Vec::new();
        if let Some(state) = previous {
            expected.push((queue_follow_up(&mut svc, &mut log, &child), state.to_owned()));
        }
        if by_person {
            stop_from_person(&mut svc, &handle, &mut log);
        } else {
            cancel_from_parent(&mut svc, &handle, &mut log);
        }
        expected.push((queue_follow_up(&mut svc, &mut log, &child), "queued".to_owned()));
        stop_from_person(&mut svc, &handle, &mut log);
        expected.push((queue_follow_up(&mut svc, &mut log, &child), "queued".to_owned()));
        assert_eq!(queue_states(&db, &child), expected);
        drop(svc);
        check_restarted_queue(&dir, &db, &child, &expected);
    }
}

#[test]
fn a_failed_queue_drop_after_group_stop_is_retried_or_recovered_on_restart() {
    for retry in [false, true] {
        let dir = TempDir::new();
        let (mut svc, handle, mut log, db, child) = collecting(&dir);
        let before = queue_follow_up(&mut svc, &mut log, &child);
        db.execute_batch(
            "CREATE TRIGGER refuse_drop BEFORE UPDATE OF state ON queued WHEN NEW.state='dropped'
             BEGIN SELECT RAISE(ABORT,'full'); END;",
        )
        .unwrap();
        let reply = svc.handle_request(1, true, false, &stop(), &mut log).reply.unwrap();
        assert_eq!(reply["code"], "storage-error");
        assert_eq!(task_delivery(&db), "suppressed");
        assert_eq!(task_cancellations(&handle), ["s-review"]);
        let send = json!({"op":"send","thread":child,"text":"New question"});
        let refused = svc.handle_request(1, true, false, &send, &mut log).reply.unwrap();
        assert_eq!(refused["code"], "storage-error");
        assert_eq!(queue_states(&db, &child), [(before.clone(), "queued".to_owned())]);
        db.execute_batch("DROP TRIGGER refuse_drop").unwrap();
        let mut expected = vec![(before.clone(), "dropped".to_owned())];
        if retry {
            let events = svc.on_wake(&mut log).broadcasts;
            assert!(
                events
                    .iter()
                    .any(|b| b.thread_id == child && b.message["queued"] == before && b.message["state"] == "dropped")
            );
            finish_turn(&mut svc, &handle, &mut log, &child, 1);
            let after = queue_follow_up(&mut svc, &mut log, &child);
            expected.push((after, "queued".to_owned()));
            assert_eq!(queue_states(&db, &child), expected);
        }
        drop(svc);
        check_restarted_queue(&dir, &db, &child, &expected);
    }
}

fn check_personal_follow_up(svc: &mut Service, handle: &FakeHarnessHandle, log: &mut Log, child: &str, turn: u64) {
    wait_for_project_prompt(svc, handle, log, child, turn);
    let calls = handle.take_calls();
    assert!(
        calls.iter().any(|call| matches!(call,
            RecordedCall::SendPrompt { thread_id, turn: sent, text, .. }
                if thread_id == child && *sent == turn && text == "Follow up"
        )),
        "{calls:?}"
    );
    let request = ask_from_task_helper(svc, handle, log, child);
    assert!(task_cancellations(handle).is_empty());
    let approve = json!({"op":"answer","thread":child,"request":request,"answer":"once"});
    let reply = svc.handle_request(1, true, false, &approve, log).reply.unwrap();
    assert_eq!(reply["reply"], "ok", "{reply}");
    assert!(handle.take_calls().iter().any(|call| matches!(call,
        RecordedCall::AnswerPermission { handle: 77, answer: Some(answer) } if answer == "once"
    )));
    handle.push_event(task_helper(child, "done"));
    svc.on_harness_readable(log);
    finish_turn(svc, handle, log, child, turn);
}

#[test]
fn a_queued_follow_up_can_start_its_own_helper_after_the_stopped_assignment_reports_done() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, db, child) = collecting_with(&dir, HarnessKind::OpenCode, false);
    working_parent(&mut svc, &handle, &mut log);
    queue_follow_up(&mut svc, &mut log, &child);
    handle.take_calls();
    cancel_from_parent(&mut svc, &handle, &mut log);
    assert_eq!(task_cancellations(&handle), ["s-review"]);
    finish_turn(&mut svc, &handle, &mut log, &child, 1);
    check_personal_follow_up(&mut svc, &handle, &mut log, &child, 2);
    assert_eq!(task_in_parent(&mut svc, &mut log)["state"], "stopped");
    assert_eq!(task_delivery(&db), "suppressed");
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn cancelling_one_task_stops_its_harness_continuation_once_and_keeps_the_follow_up() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, db, child) = collecting_with(&dir, HarnessKind::OpenCode, false);
    working_parent(&mut svc, &handle, &mut log);
    queued_behind_continuation(&mut svc, &handle, &mut log, &child);
    let before = queue_states(&db, &child);
    assert_eq!(before.len(), 1);
    let (auth, _) = mcp_credentials(&handle, "parent");
    let request = json!({"op":"mcp-call","meta_session":"s-parent","auth":auth,
                         "tool":"cancel_task","arguments":{"task":"check"}});
    handle.take_calls();
    let reply = svc.handle_request(2, false, true, &request, &mut log).reply.unwrap();
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(task_cancellations(&handle), ["s-review"]);
    assert_eq!(queue_states(&db, &child), before);
    finish_turn(&mut svc, &handle, &mut log, &child, 2);
    check_personal_follow_up(&mut svc, &handle, &mut log, &child, 3);
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn the_parent_stops_a_harness_continuation_and_keeps_the_persons_queued_follow_up() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, db, child) = collecting_with(&dir, HarnessKind::OpenCode, false);
    let other = sibling(&mut svc, &handle, &mut log, &db);
    working_parent(&mut svc, &handle, &mut log);
    queued_behind_continuation(&mut svc, &handle, &mut log, &child);
    handle.take_calls();
    cancel_from_parent(&mut svc, &handle, &mut log);
    assert_eq!(task_cancellations(&handle), ["s-review"]);
    handle.push_event(HarnessEvent::PromptFinished {
        thread_id: child.clone(),
        turn: 2,
        outcome: TurnOutcome::Stopped,
    });
    svc.on_harness_readable(&mut log);
    let tasks = task_events(&mut svc, &mut log);
    assert!(
        tasks.iter().any(|t| t["id"] == "check"
            && t["state"] == "stopped"
            && t["group_stopped"] == true
            && t["child"]["turn"] == 1),
        "{tasks:?}"
    );
    assert!(task_cancellations(&handle).is_empty());
    assert_eq!(
        db.query_row(
            "SELECT state FROM turns WHERE thread_id=?1 AND turn_number=2",
            [&child],
            |row| row.get::<_, String>(0)
        )
        .unwrap(),
        "stopped"
    );
    assert_eq!(
        db.query_row(
            "SELECT text FROM queued WHERE thread_id=?1 AND state='queued'",
            [&child],
            |row| row.get::<_, String>(0)
        )
        .unwrap(),
        "Follow up"
    );
    handle.push_event(HarnessEvent::TextChunk {
        thread_id: child.clone(),
        text: "Late continuation".into(),
    });
    svc.on_harness_readable(&mut log);
    assert_eq!(task_cancellations(&handle), ["s-review"]);
    handle.push_event(HarnessEvent::PromptFinished {
        thread_id: child.clone(),
        turn: 3,
        outcome: TurnOutcome::Stopped,
    });
    svc.on_harness_readable(&mut log);
    let next = json!({"op":"send","thread":child,"text":"Another message"});
    let reply = svc.handle_request(1, true, false, &next, &mut log).reply.unwrap();
    assert_eq!(reply["reply"], "queued", "{reply}");
    check_personal_follow_up(&mut svc, &handle, &mut log, &child, 4);
    only_sibling_returns(&mut svc, &handle, &mut log, &db, &other);
    svc.shutdown(&mut log).unwrap();
}

fn promote_check(db: &rusqlite::Connection) {
    db.execute_batch(
        "INSERT INTO promotions (child_thread,child_turn,folder_id,parent_thread,parent_turn,group_id,task_id,instance,model,effort,cwd,access,limited_to)
         SELECT t.child_thread,1,'folder',g.parent_thread,g.parent_turn,g.id,t.id,t.instance,t.model,'high',t.cwd,t.access
        ,t.limited_to FROM tasks t JOIN task_groups g ON g.id=t.group_id WHERE t.id='check'",
    ).unwrap();
}

#[derive(Clone, Copy)]
enum PromotedGroup {
    DonePeer,
    RefusedPeer,
    Alone,
    Ready,
}

fn stop_promoted_report(group: PromotedGroup) {
    for stop_group in [cancel_from_parent, stop_from_person] {
        let dir = TempDir::new();
        let (mut svc, handle, mut log, db, child) = collecting_with(&dir, HarnessKind::OpenCode, false);
        let other = sibling(&mut svc, &handle, &mut log, &db);
        working_parent(&mut svc, &handle, &mut log);
        promote_check(&db);
        match group {
            PromotedGroup::DonePeer => db.execute_batch(
                "INSERT INTO threads (id,harness_instance,harness_name,mode,title,cwd,created_at,updated_at) VALUES ('finished','fake','Fake','ask-first','Review','/tmp',1,2);
                 INSERT INTO turns (thread_id,turn_number,message,answer,state,created_at,ended_at)
                   VALUES ('finished',1,'Review','Keep this finding','done',1,2);
                 INSERT INTO tasks (id,effort,at,seq,person_chose,group_id,position,instance,model,cwd,access,limited_to,state,created_at,ended_at,child_thread,child_turn)
                   VALUES ('peer','high',0,1,0,'group',1,'fake','example','/tmp','read-only','commands','done',1,2,'finished',1)",
            ).unwrap(),
            PromotedGroup::RefusedPeer => db.execute_batch(
                "INSERT INTO tasks (id,effort,at,seq,person_chose,group_id,position,instance,model,cwd,access,limited_to,state,created_at,ended_at,error)
                   VALUES ('peer','high',0,1,0,'group',1,'fake','example','/tmp','read-only','commands','refused',1,2,'Model unavailable.')",
            ).unwrap(),
            PromotedGroup::Alone => {}
            PromotedGroup::Ready => {
                finish_turn(&mut svc, &handle, &mut log, &child, 1);
                assert!(returns(&mut svc, &mut log).is_empty());
            }
        }
        let ready = matches!(group, PromotedGroup::Ready);
        assert_eq!(task_delivery(&db), if ready { "ready" } else { "collecting" });
        handle.take_calls();
        stop_group(&mut svc, &handle, &mut log);
        assert_eq!(task_delivery(&db), "suppressed");
        assert!(task_cancellations(&handle).is_empty());
        if !ready {
            finish_turn(&mut svc, &handle, &mut log, &child, 1);
            assert!(returns(&mut svc, &mut log).is_empty());
        }
        let history = svc
            .handle_request(1, true, false, &json!({"op":"tasks","thread":"parent"}), &mut log)
            .reply
            .unwrap();
        let tasks = history["tasks"].as_array().unwrap();
        let promoted = tasks.iter().find(|t| t["id"] == "check").unwrap();
        assert_eq!(promoted["state"], "done");
        assert_eq!(promoted["independent"], true);
        assert_eq!(promoted["group_stopped"], true);
        assert_eq!(promoted["excerpt"], "ok-1");
        assert!(promoted.get("return_pending").is_none());
        match group {
            PromotedGroup::DonePeer => assert!(
                tasks
                    .iter()
                    .any(|t| t["id"] == "peer" && t["excerpt"] == "Keep this finding")
            ),
            PromotedGroup::RefusedPeer => assert!(tasks.iter().any(|t| t["id"] == "peer" && t["state"] == "refused")),
            _ => {}
        }
        cancel_from_parent(&mut svc, &handle, &mut log);
        only_sibling_returns(&mut svc, &handle, &mut log, &db, &other);
        svc.shutdown(&mut log).unwrap();
    }
}

#[test]
fn a_completed_peer_survives_stopping_the_promoted_delegates_report() {
    stop_promoted_report(PromotedGroup::DonePeer);
}

#[test]
fn a_refused_peer_survives_stopping_the_promoted_delegates_report() {
    stop_promoted_report(PromotedGroup::RefusedPeer);
}

#[test]
fn a_promoted_delegates_report_can_be_stopped_while_collecting() {
    stop_promoted_report(PromotedGroup::Alone);
}

#[test]
fn a_promoted_delegates_report_can_be_stopped_when_ready() {
    stop_promoted_report(PromotedGroup::Ready);
}

#[test]
fn a_parent_stop_withdraws_the_promoted_delegates_pending_report_from_live_clients() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, db, child) = collecting(&dir);
    promote_check(&db);
    let before = task_in_parent(&mut svc, &mut log);
    assert_eq!(before["independent"], true);
    assert_eq!(before["return_pending"], true);
    let result = svc.handle_request(1, true, false, &json!({"op":"stop","thread":"parent"}), &mut log);
    assert_eq!(result.reply.unwrap()["reply"], "ok");
    assert!(task_cancellations(&handle).is_empty());
    let saved = task_in_parent(&mut svc, &mut log);
    assert!(saved.get("return_pending").is_none());
    assert_eq!(saved["state"], "working");
    let events = task_events(&mut svc, &mut log);
    assert!(events.contains(&saved) || result.broadcasts.iter().any(|b| b.message["task"] == saved));
    assert_eq!(
        svc.handle_request(1, true, false, &stop(), &mut log).reply.unwrap()["code"],
        "refused"
    );
    finish_turn(&mut svc, &handle, &mut log, &child, 1);
    assert!(returns(&mut svc, &mut log).is_empty());
    assert_eq!(task_in_parent(&mut svc, &mut log)["state"], "done");
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn repeating_group_stop_after_the_last_member_was_promoted_is_safe() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, db, child) = collecting(&dir);
    assert_eq!(
        svc.handle_request(1, true, false, &stop(), &mut log).reply.unwrap()["reply"],
        "ok"
    );
    assert_eq!(task_cancellations(&handle), ["s-review"]);
    finish_turn(&mut svc, &handle, &mut log, &child, 1);
    assert!(returns(&mut svc, &mut log).is_empty());
    promote_check(&db);
    let saved = task_in_parent(&mut svc, &mut log);
    assert_eq!(saved["independent"], true);
    assert_eq!(saved["group_stopped"], true);
    assert_eq!(
        svc.handle_request(1, true, false, &stop(), &mut log).reply.unwrap()["reply"],
        "ok"
    );
    assert!(task_cancellations(&handle).is_empty());
    assert_eq!(task_in_parent(&mut svc, &mut log), saved);
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn a_promoted_child_can_finish_while_a_failed_stop_write_holds_only_its_report() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, db, child) = collecting(&dir);
    let other = sibling(&mut svc, &handle, &mut log, &db);
    promote_check(&db);
    db.execute_batch(
        "CREATE TRIGGER refuse_group_stop BEFORE UPDATE OF stopped ON task_groups
         WHEN NEW.id='group' BEGIN SELECT RAISE(ABORT,'full'); END;",
    )
    .unwrap();
    handle.take_calls();
    let reply = svc.handle_request(1, true, false, &stop(), &mut log).reply.unwrap();
    assert_eq!(reply["code"], "storage-error");
    assert!(task_cancellations(&handle).is_empty());
    finish_turn(&mut svc, &handle, &mut log, &child, 1);
    assert!(returns(&mut svc, &mut log).is_empty());
    assert_eq!(task_delivery(&db), "ready");
    finish_turn(&mut svc, &handle, &mut log, &other, 1);
    let reports = returns(&mut svc, &mut log);
    assert_eq!(reports.len(), 1);
    assert!(reports[0]["text"].as_str().unwrap().contains(&other));
    db.execute_batch("DROP TRIGGER refuse_group_stop").unwrap();
    let updates = task_events(&mut svc, &mut log);
    assert!(updates.iter().any(|task| task["id"] == "check"
        && task["state"] == "done"
        && task["independent"] == true
        && task["group_stopped"] == true));
    assert_eq!(task_delivery(&db), "suppressed");
    assert_eq!(saved_returns(&db), 1);
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn a_return_update_that_could_not_be_read_is_announced_once_after_the_read_recovers() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, db, child) = collecting(&dir);
    working_parent(&mut svc, &handle, &mut log);
    finish_turn(&mut svc, &handle, &mut log, &child, 1);
    assert_eq!(task_events(&mut svc, &mut log).last().unwrap()["return_pending"], true);
    let result = svc.handle_request(1, true, false, &json!({"op":"stop","thread":"parent"}), &mut log);
    assert_eq!(result.reply.unwrap()["reply"], "ok");
    assert_eq!(task_delivery(&db), "suppressed");
    db.execute_batch("ALTER TABLE tasks RENAME COLUMN purpose TO unavailable")
        .unwrap();
    assert!(task_events(&mut svc, &mut log).is_empty());
    assert!((1..=250).contains(&svc.poll_timeout_ms()));
    db.execute_batch("ALTER TABLE tasks RENAME COLUMN unavailable TO purpose")
        .unwrap();
    let saved = task_in_parent(&mut svc, &mut log);
    assert!(saved.get("return_pending").is_none());
    assert_eq!(task_events(&mut svc, &mut log), [saved]);
    assert!(task_events(&mut svc, &mut log).is_empty());
    svc.shutdown(&mut log).unwrap();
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
        let mut returned = history["tasks"][0].clone();
        returned["recovery"] = json!({"revision":1,"state":"return-interrupted","turn":3});
        assert_eq!(resume["turns"][0]["tasks"], json!([history["tasks"][1], returned]));
        assert_eq!(resume["turns"][2]["state"], "interrupted");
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
        "INSERT INTO tasks (id,effort,at,seq,person_chose,group_id,position,instance,model,cwd,access,limited_to,state,created_at)
         VALUES ('pending','high',0,1,0,'group',2,'fake','example','/tmp','read-only','commands','starting',4)",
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
