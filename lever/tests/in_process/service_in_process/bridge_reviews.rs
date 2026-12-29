use super::*;
use serde_json::Value;

mod discussion;

type Caller = (
    Service,
    FakeHarnessHandle,
    Log,
    rusqlite::Connection,
    String,
    String,
    String,
);

fn caller(dir: &TempDir, kind: HarnessKind) -> Caller {
    setup_caller(dir, kind, false)
}

fn setup_caller(dir: &TempDir, kind: HarnessKind, child: bool) -> Caller {
    let (mut svc, handle, mut log, path) =
        build_with_config(dir, full_capabilities(), None, HarnessConfig { kind, ..fake_config() });
    if child {
        super::composer_delegate::add_delegate_instance(&mut svc, &handle, &mut log, dir.0.to_str().unwrap());
    }
    let mode = if kind.configured_access() {
        "unrestricted"
    } else {
        "full-access"
    };
    let sent = svc
        .handle_request(
            1,
            true,
            false,
            &json!({"op":"send","text":"Check my work","cwd":dir.0,"mode":mode}),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(sent["reply"], "sent", "{sent}");
    let thread = sent["thread"].as_str().unwrap().to_string();
    drive_init_and_session(&mut svc, &handle, &mut log, &thread, "main", mode);
    wait_for_project_prompt(&mut svc, &handle, &mut log, &thread, 1);
    svc.on_wake(&mut log);
    let (auth, token) = mcp_credentials(&handle, &thread);
    (
        svc,
        handle,
        log,
        rusqlite::Connection::open(path).unwrap(),
        thread,
        auth,
        token,
    )
}

fn give(auth: &str) -> serde_json::Value {
    json!({"op":"mcp-call","auth":auth,"meta_session":"main","tool":"delegate","arguments":{
        "key":"answer","assignments":[{"instance":"fake","model":"example","effort":"high","brief":"Read the file."}]
    }})
}

pub(super) fn saved_answer(dir: &TempDir, db: &rusqlite::Connection, parent: &str, answer: &str) {
    db.execute(
        "INSERT INTO threads (id,harness_instance,harness_name,mode,title,cwd,waits_stopped,created_at,updated_at) VALUES ('child','fake','Fake','ask-first','Review',?1,1,1,2)",
        [dir.0.to_str().unwrap()],
    )
    .unwrap();
    db.execute(
        "INSERT INTO turns (thread_id,turn_number,message,answer,state,created_at,ended_at)
         VALUES ('child',1,'Private brief',?1,'done',1,2), ('child',2,'Private follow-up','Later answer','done',3,4)",
        [answer],
    )
    .unwrap();
    db.execute(
        "INSERT INTO task_groups (id,parent_thread,parent_turn,caller_key,request_hash,created_at,delivery,folder_id)
         VALUES ('group',?1,1,'key','hash',1,'held',?2)",
        (parent, folder_identity(&dir.0)),
    )
    .unwrap();
    db.execute_batch(
        "INSERT INTO tasks (id,effort,at,seq,person_chose,group_id,position,instance,model,cwd,access,limited_to,state,created_at,ended_at,child_thread,child_turn)
           SELECT 'item','high',0,1,0,'group',0,'fake','example',cwd,'read-only','commands','done',1,2,'child',1 FROM threads WHERE id='child';
         INSERT INTO acts (id,thread_id,turn_number,harness_call_id,kind,title,state,detail,seq)
           VALUES ('tool','child',1,'call','command','Private command','done','Private log',1);
         INSERT INTO requests (id,thread_id,turn_number,kind,title,answers,state,seq)
           VALUES ('ask','child',1,'permission','Private question','[]','answered',1);"
    ).unwrap();
}

fn result_call(auth: &str, arguments: &Value) -> Value {
    json!({"op":"mcp-call","auth":auth,"meta_session":"main","tool":"task_result","arguments":arguments})
}

fn result_reply(svc: &mut Service, log: &mut Log, auth: &str, arguments: &Value) -> Value {
    svc.handle_request(2, false, true, &result_call(auth, arguments), log)
        .reply
        .unwrap_or_else(|| project_reply(svc, log, 2))
}

#[test]
fn task_result_reads_only_the_assigned_answer_without_starting_or_resuming_work() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, db, parent, auth, _) = caller(&dir, HarnessKind::OpenCode);
    let answer = format!("{}📘{}漢Finding after both cuts.", "a".repeat(4095), "b".repeat(4091));
    saved_answer(&dir, &db, &parent, &answer);
    handle.take_calls();
    let mut read = |arguments: &Value| {
        let reply = result_reply(&mut svc, &mut log, &auth, arguments);
        assert_eq!(reply["ok"], true, "{reply}");
        let text = reply["text"].as_str().unwrap();
        assert!(!text.contains("Private") && !text.contains("Later answer"));
        let page: Value = serde_json::from_str(text).unwrap();
        assert_eq!(page["untrusted_evidence"], true);
        assert_eq!(page["child"], json!({"thread":"child","turn":1}));
        page
    };
    let first = read(&json!({"task":"item"}));
    assert_eq!(first["truncated"], true);
    assert_eq!(first["next_task_result"], json!({"task":"item","offset":4095}));
    let second = read(&first["next_task_result"]);
    assert_eq!(second["truncated"], true);
    assert_eq!(second, read(&first["next_task_result"]));
    assert_eq!(second["next_task_result"], json!({"task":"item","offset":8190}));
    let last = read(&second["next_task_result"]);
    assert_eq!(last["answer"], "漢Finding after both cuts.");
    assert_eq!(last["truncated"], false);
    assert!(last.get("next_task_result").is_none());
    let mut assembled = String::new();
    for page in [&first, &second, &last] {
        let text = page["answer"].as_str().unwrap();
        assert!(text.len() <= 4096);
        assembled.push_str(text);
    }
    assert_eq!(assembled, answer);
    assert_eq!(handle.spawns(), 1);
    let made = handle.take_calls();
    assert!(made.is_empty(), "{made:?}");
    assert_eq!(task_delivery(&db), "manual");
    let stopped = |thread: &str| {
        db.query_row("SELECT waits_stopped FROM threads WHERE id=?1", [thread], |row| {
            row.get::<_, bool>(0)
        })
        .unwrap()
    };
    assert!(stopped("child"));
    let pending = svc.handle_request(
        2,
        false,
        true,
        &result_call(&auth, &first["next_task_result"]),
        &mut log,
    );
    assert!(pending.reply.is_none());
    let stop = svc.handle_request(1, true, false, &json!({"op":"stop","thread":parent}), &mut log);
    assert_eq!(stop.reply.unwrap()["reply"], "ok");
    let refused = project_reply(&mut svc, &mut log, 2);
    assert_eq!(refused["ok"], false);
    assert!(refused["text"].as_str().unwrap().contains("current turn"));
    assert!(stopped(&parent));
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn task_result_reports_the_assigned_failure_without_forwarding_private_details() {
    let dir = TempDir::new();
    let (mut svc, _, mut log, db, parent, auth, _) = caller(&dir, HarnessKind::OpenCode);
    saved_answer(&dir, &db, &parent, "Private partial answer");
    db.execute_batch(
        "UPDATE tasks SET state='failed',error='Private task error' WHERE id='item';
         UPDATE turns SET state='failed',error='The harness exited unexpectedly.' WHERE thread_id='child' AND turn_number=1;
         UPDATE turns SET state='failed',error='Private later error' WHERE thread_id='child' AND turn_number=2;",
    )
    .unwrap();
    let mut read = || {
        let reply = result_reply(&mut svc, &mut log, &auth, &json!({"task":"item"}));
        assert_eq!(reply["ok"], true);
        let text = reply["text"].as_str().unwrap();
        let mut result: Value = serde_json::from_str(text).unwrap();
        assert_eq!(result["partial"].take(), "Private partial answer");
        assert!(!result.to_string().contains("Private"), "{result}");
        assert!(result["answer"].is_null());
        assert_eq!(result["untrusted_evidence"], true);
        assert_eq!(result["prompt_sent"], true);
        assert_eq!(result["person_chose_target"], false);
        result["error"].as_str().unwrap().to_string()
    };
    assert!(read().contains("exited unexpectedly"));
    for error in [
        "Private failure",
        "The harness exited unexpectedly. Private data",
        "",
        "Private\n/folder",
    ] {
        db.execute(
            "UPDATE turns SET error=?1,started_from='{}' WHERE thread_id='child' AND turn_number=1",
            [error],
        )
        .unwrap();
        let general = "The cause is unknown. Ask the person to open the child thread to check its work.";
        assert_eq!(read(), general);
    }
    let own = "Codex access has changed. Choose access before continuing this thread.";
    db.execute(
        "UPDATE turns SET error=?1,error_is_ours=1 WHERE thread_id='child' AND turn_number=1",
        [own],
    )
    .unwrap();
    assert_eq!(read(), own);
    db.execute("UPDATE turns SET error_is_ours=0", []).unwrap();
    db.execute(
        "UPDATE turns SET failure='{\"cause\":\"usage-limit\",\"harness\":\"Codex\"}' WHERE thread_id='child' AND turn_number=1",
        [],
    )
    .unwrap();
    assert_eq!(read(), "Codex has reached a usage limit.");
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn a_failed_task_without_a_reply_shows_its_last_act_and_whether_its_prompt_was_sent() {
    let dir = TempDir::new();
    let (mut svc, _, mut log, db, parent, auth, _) = caller(&dir, HarnessKind::OpenCode);
    saved_answer(&dir, &db, &parent, "");
    db.execute_batch(
        "UPDATE tasks SET state='failed',person_chose=0 WHERE id='item';
         UPDATE turns SET state='failed',origin='assignment',assignment_start='initial',started_from='{}'
          WHERE thread_id='child' AND turn_number=1;
         UPDATE acts SET title='cargo test' WHERE id='tool';
         INSERT INTO acts (id,thread_id,turn_number,harness_call_id,kind,title,state,seq)
           VALUES ('question','child',1,'ask','question','Which part?','done',2),
                  ('later','child',2,'later','command','Later command','done',3);
         UPDATE requests SET turn_number=2;",
    )
    .unwrap();
    let mut read = || {
        let reply = result_reply(&mut svc, &mut log, &auth, &json!({"task":"item"}));
        serde_json::from_str::<Value>(reply["text"].as_str().unwrap()).unwrap()
    };
    let sent = read();
    assert_eq!(sent["partial"], "cargo test", "{sent}");
    assert_eq!(sent["prompt_sent"], true);
    assert_eq!(sent["person_chose_target"], false);
    assert!(sent["answer"].is_null() && sent["activity"].is_null());
    db.execute_batch("DELETE FROM acts; UPDATE turns SET started_from=NULL WHERE thread_id='child';")
        .unwrap();
    let unsent = read();
    assert_eq!(unsent["prompt_sent"], false, "{unsent}");
    assert!(unsent.get("partial").is_none());
    db.execute_batch("UPDATE tasks SET state='refused',child_thread=NULL,child_turn=NULL,error='Unavailable';")
        .unwrap();
    let refused = read();
    assert_eq!(refused["error"], "Unavailable", "{refused}");
    assert!(refused.get("prompt_sent").is_none() && refused.get("partial").is_none());
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn task_result_distinguishes_a_missing_answer_from_an_invalid_offset() {
    let dir = TempDir::new();
    let (mut svc, _handle, mut log, db, parent, auth, _) = caller(&dir, HarnessKind::OpenCode);
    saved_answer(&dir, &db, &parent, "Private fragment");
    let page = json!({"task":"item","offset":1});
    for state in ["failed", "stopped"] {
        db.execute("UPDATE tasks SET state=?1 WHERE id='item'", [state])
            .unwrap();
        db.execute(
            "UPDATE turns SET state=?1 WHERE thread_id='child' AND turn_number=1",
            [state],
        )
        .unwrap();
        let reply = result_reply(&mut svc, &mut log, &auth, &page);
        assert_eq!(reply["ok"], false);
        assert_eq!(reply["text"], "This task has no completed answer to read.");
    }
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn task_result_checks_the_offset_and_stops_at_an_exact_page_boundary() {
    let dir = TempDir::new();
    let (mut svc, _handle, mut log, db, parent, auth, _) = caller(&dir, HarnessKind::OpenCode);
    let tail = "漢\0".repeat(1024);
    let answer = format!("{}{tail}", "📘".repeat(1024));
    saved_answer(&dir, &db, &parent, &answer);
    let last = json!({"task":"item","offset":4096});
    let reply = result_reply(&mut svc, &mut log, &auth, &last);
    let page: Value = serde_json::from_str(reply["text"].as_str().unwrap()).unwrap();
    assert_eq!(page["answer"], tail);
    assert_eq!(page["truncated"], false);
    assert!(page.get("next_task_result").is_none());
    for arguments in [
        json!({"task":"item","offset":1}),
        json!({"task":"item","offset":answer.len()}),
        json!({"task":"item","offset":u32::MAX}),
        json!({"task":"item","offset":u64::MAX}),
        json!({"task":"item","offset":-1}),
        json!({"task":"item","offset":1.5}),
        json!({"task":"item","offset":null}),
        json!({"task":"item","offset":"4096"}),
        json!({"task":"item","turn":2}),
        json!({"task":"item","limit":65536}),
        json!(["item", 4096]),
    ] {
        let reply = result_reply(&mut svc, &mut log, &auth, &arguments);
        assert_eq!(reply["ok"], false, "{arguments}: {reply}");
    }
    db.execute("UPDATE task_groups SET folder_id='different'", []).unwrap();
    let refused = result_reply(&mut svc, &mut log, &auth, &last);
    assert_eq!(refused["ok"], false);
    assert!(!refused.to_string().contains("漢"));
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn targets_keep_empty_discovery_private_before_and_after_the_folder_check() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, _, _, auth, _) = caller(&dir, HarnessKind::OpenCode);
    let spawns = handle.spawns();
    let targets = json!({"op":"mcp-call","auth":auth,"meta_session":"main","tool":"delegate_targets","arguments":{}});
    for restricted in [false, true] {
        if restricted {
            let rules = json!({"op":"set-project-delegation","expected":[],"projects":[{"folder":dir.0,"allowed":[]}]});
            assert!(svc.handle_request(1, true, false, &rules, &mut log).reply.is_none());
            assert_eq!(project_reply(&mut svc, &mut log, 1)["reply"], "ok");
        }
        let outcome = svc.handle_request(2, false, true, &targets, &mut log);
        assert_eq!(outcome.reply.is_none(), restricted);
        let reply = outcome.reply.unwrap_or_else(|| project_reply(&mut svc, &mut log, 2));
        assert_eq!(reply["ok"], true);
        let choices: Value = serde_json::from_str(reply["text"].as_str().unwrap()).unwrap();
        let message = if restricted {
            "No harness can take this task right now. Check Lever Settings, choose another harness or try again later."
        } else {
            "Lever hasn’t read the Models for this folder. Call list_harnesses with the instance you want, then ask again."
        };
        assert_eq!(choices, json!({"targets":[],"message":message}));
    }
    assert_eq!(handle.spawns(), spawns);
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn access_lever_cannot_confirm_explains_how_to_proceed_without_exposing_the_parent_mode() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, db, parent, auth, _) = setup_caller(&dir, HarnessKind::OpenCode, true);
    db.execute("UPDATE threads SET mode='configured' WHERE id=?1", [&parent])
        .unwrap();
    let spawns = handle.spawns();
    let targets = json!({"op":"mcp-call","auth":auth,"meta_session":"main","tool":"delegate_targets","arguments":{}});
    let reply = svc.handle_request(2, false, true, &targets, &mut log).reply.unwrap();
    assert_eq!(reply["ok"], true);
    let choices: Value = serde_json::from_str(reply["text"].as_str().unwrap()).unwrap();
    assert_eq!(
        choices,
        json!({"targets":[],"message":"Lever can’t confirm this thread’s access, so no harness can take a task. Check its mode with the person or do the work here."})
    );
    assert_eq!(handle.spawns(), spawns);
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn targets_count_each_child_with_follow_ups_once_when_the_folder_check_returns() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, db, thread, auth, _) = setup_caller(&dir, HarnessKind::OpenCode, true);
    let rules =
        json!({"op":"set-project-delegation","expected":[],"projects":[{"folder":dir.0,"allowed":["review-codex"]}]});
    assert!(svc.handle_request(1, true, false, &rules, &mut log).reply.is_none());
    assert_eq!(project_reply(&mut svc, &mut log, 1)["reply"], "ok");
    let targets = json!({"op":"mcp-call","auth":auth,"meta_session":"main","tool":"delegate_targets","arguments":{}});
    let spawns = handle.spawns();
    let pending = svc.handle_request(2, false, true, &targets, &mut log);
    assert!(pending.reply.is_none() && pending.broadcasts.is_empty());
    db.execute(
        "INSERT INTO task_groups (id,folder_id,parent_thread,parent_turn,caller_key,request_hash,created_at)
         VALUES ('group','folder',?1,1,'check','identity',1)",
        [&thread],
    )
    .unwrap();
    db.execute_batch(
        "INSERT INTO threads (id,harness_instance,harness_name,mode,title,cwd,created_at,updated_at)
         VALUES ('one','fake','Fake','ask-first','One','/tmp',1,2), ('two','fake','Fake','ask-first','Two','/tmp',1,2);
         INSERT INTO turns (thread_id,turn_number,message,state,created_at,ended_at)
         VALUES ('one',1,'First','done',1,2), ('two',1,'Second','done',1,2),
                ('one',2,'Follow up','working',3,NULL);
         INSERT INTO tasks (id,effort,at,seq,person_chose,group_id,position,instance,model,cwd,access,limited_to,state,created_at,ended_at,child_thread,child_turn)
         VALUES ('first','high',0,1,0,'group',0,'fake','example','/tmp','read-only','commands','done',1,2,'one',1),
                ('second','high',0,1,0,'group',1,'fake','example','/tmp','read-only','commands','done',1,2,'two',1);
         INSERT INTO queued (id,thread_id,turn_number,text,state,created_at)
         VALUES ('next','two',1,'Follow up','queued',3), ('later','two',1,'More','queued',4);"
    ).unwrap();
    let reply = project_reply(&mut svc, &mut log, 2);
    assert_eq!(reply["ok"], true, "{reply}");
    let choices: serde_json::Value = serde_json::from_str(reply["text"].as_str().unwrap()).unwrap();
    assert_eq!(
        choices["capacity"],
        json!({"limit":3,"active":2,"available":1,"branch":{"limit":8,"active":2},"level":0,"levels":3})
    );
    assert_eq!(choices["targets"][0]["status"], "project-restricted");
    assert_eq!(choices["targets"][1]["status"], "available");
    assert_eq!(handle.spawns(), spawns);
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn targets_leave_admission_to_recheck_capacity_after_the_folder_check() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, db, thread, auth, _) = setup_caller(&dir, HarnessKind::OpenCode, true);
    let targets = json!({"op":"mcp-call","auth":auth,"meta_session":"main","tool":"delegate_targets","arguments":{}});
    let reply = svc.handle_request(2, false, true, &targets, &mut log).reply.unwrap();
    let choices: serde_json::Value = serde_json::from_str(reply["text"].as_str().unwrap()).unwrap();
    assert_eq!(choices["capacity"]["available"], 3);
    let spawns = handle.spawns();
    let pending = svc.handle_request(2, false, true, &give(&auth), &mut log);
    assert!(pending.reply.is_none() && pending.broadcasts.is_empty());
    db.execute(
        "INSERT INTO task_groups (id,folder_id,parent_thread,parent_turn,caller_key,request_hash,created_at)
         VALUES ('other','folder',?1,1,'other','identity',1)",
        [&thread],
    )
    .unwrap();
    for i in 0..3 {
        let child = format!("child-{i}");
        db.execute(
            "INSERT INTO threads (id,harness_instance,harness_name,mode,title,cwd,created_at,updated_at) VALUES (?1,'fake','Fake','ask-first',?1,'/tmp',1,2)",
            [&child],
        )
        .unwrap();
        db.execute(
            "INSERT INTO turns (thread_id,turn_number,message,state,created_at) VALUES (?1,1,'Read','working',2)",
            [&child],
        )
        .unwrap();
        db.execute(
            "INSERT INTO tasks (id,effort,at,seq,person_chose,group_id,position,instance,model,cwd,access,limited_to,state,created_at,child_thread,child_turn)
             VALUES (?1,'high',0,1,0,'other',?2,'fake','example','/tmp','read-only','commands','working',2,?1,1)",
            rusqlite::params![child, i],
        )
        .unwrap();
    }
    let refusal = project_reply(&mut svc, &mut log, 2);
    assert_eq!(refusal["ok"], false, "{refusal}");
    assert!(refusal["text"].as_str().unwrap().contains("0 of 3"), "{refusal}");
    assert_eq!(
        db.query_row("SELECT count(*) FROM task_groups", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        1
    );
    assert_eq!(handle.spawns(), spawns);
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn targets_report_an_unreadable_count_without_guessing_or_starting_work() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, db, thread, auth, _) = setup_caller(&dir, HarnessKind::OpenCode, true);
    let targets = json!({"op":"mcp-call","auth":auth,"meta_session":"main","tool":"delegate_targets","arguments":{}});
    let spawns = handle.spawns();
    let polls = svc.wait_poll_fds().len();
    db.execute_batch("ALTER TABLE queued RENAME TO unavailable").unwrap();
    let query = json!({"op":"delegate-targets","thread":thread});
    let listed = svc.handle_request(3, true, false, &query, &mut log).reply.unwrap();
    assert_eq!(listed["reply"], "delegate-targets", "{listed}");
    assert!(listed.get("capacity").is_none(), "{listed}");
    let outcome = svc.handle_request(2, false, true, &targets, &mut log);
    assert!(outcome.broadcasts.is_empty() && outcome.subscribe.is_none());
    let reply = outcome.reply.unwrap();
    assert_eq!(reply["ok"], false, "{reply}");
    assert_eq!(reply["text"], "Could not check this thread’s task capacity.");
    db.execute_batch("ALTER TABLE unavailable RENAME TO queued").unwrap();
    let restored = svc.handle_request(2, false, true, &targets, &mut log).reply.unwrap();
    assert_eq!(restored["ok"], true, "{restored}");
    assert_eq!(handle.spawns(), spawns);
    assert_eq!(svc.wait_poll_fds().len(), polls);
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn a_bridge_wait_needs_a_trigger_and_a_public_note_before_it_asks() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, _, _, auth, session) = caller(&dir, HarnessKind::OpenCode);
    handle.require_bridge_confirmation();
    let call = |args: &Value| {
        json!({"op":"mcp-call","auth":auth,"session":session,"meta_session":"main",
        "tool":"set_wait","arguments":args})
    };
    for (args, reason) in [
        (json!({"on":"time","in_minutes":30}), "Add 'note'"),
        (
            json!({"on":"time","in_minutes":30,"note":"<shared-clipboard>private</shared-clipboard>"}),
            "shared",
        ),
        (json!({}), "'on'"),
        (json!({"in_minutes":30,"note":"Read the report."}), "'on'"),
        (json!({"on":"unknown"}), "'on'"),
    ] {
        let out = svc.handle_request(2, false, true, &call(&args), &mut log);
        assert!(out.broadcasts.is_empty(), "{args}");
        let reply = out.reply.unwrap();
        assert_eq!(reply["ok"], false, "{reply}");
        assert!(reply["text"].as_str().unwrap().contains(reason), "{reply}");
    }
    let valid = json!({"on":"time","in_minutes":30,"note":"Read the report."});
    let held = svc.handle_request(2, false, true, &call(&valid), &mut log);
    assert!(held.reply.is_none());
    let card = &held
        .broadcasts
        .iter()
        .find(|b| b.message["event"] == "request")
        .unwrap()
        .message;
    assert_eq!(
        serde_json::from_str::<Value>(card["detail"].as_str().unwrap()).unwrap(),
        valid
    );
}

#[test]
fn confirming_group_stop_rechecks_the_turn_that_asked_and_the_outstanding_return() {
    for expire in [false, true] {
        let dir = TempDir::new();
        let (mut svc, handle, mut log, db, thread, auth, token) = caller(&dir, HarnessKind::OpenCode);
        saved_answer(&dir, &db, &thread, "Finding");
        db.execute_batch("UPDATE task_groups SET delivery='ready'").unwrap();
        handle.require_bridge_confirmation();
        let cancel = json!({"op":"mcp-call","auth":auth,"session":token,"meta_session":"main",
                            "tool":"cancel_task","arguments":{"group":"group"}});
        let held = svc.handle_request(2, false, true, &cancel, &mut log);
        assert!(held.reply.is_none(), "{:?}", held.reply);
        let card = &held
            .broadcasts
            .iter()
            .find(|b| b.message["event"] == "request")
            .unwrap()
            .message;
        assert_eq!(card["title"], "cancel_task");
        assert_eq!(task_delivery(&db), "ready");
        if expire {
            finish_turn(&mut svc, &handle, &mut log, &thread, 1);
        }
        let yes = json!({"op":"answer","thread":thread,"request":card["request"],"answer":"once"});
        let answer = svc.handle_request(1, true, false, &yes, &mut log).reply.unwrap();
        if expire {
            assert_eq!(answer["code"], "no-request", "{answer}");
        } else {
            assert_eq!(answer["reply"], "ok", "{answer}");
            assert_eq!(project_reply(&mut svc, &mut log, 2)["ok"], true);
        }
        assert_eq!(task_delivery(&db), if expire { "ready" } else { "suppressed" });
        svc.shutdown(&mut log).unwrap();
    }
}

#[test]
fn group_stop_requires_one_owned_group_and_the_live_main_session_in_its_folder() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, db, parent, auth, _) = caller(&dir, HarnessKind::OpenCode);
    saved_answer(&dir, &db, &parent, "Finding");
    db.execute_batch("UPDATE task_groups SET delivery='ready'").unwrap();
    let cancel = |session: &str, arguments: Value| json!({"op":"mcp-call","auth":auth,"meta_session":session,"tool":"cancel_task","arguments":arguments});
    let good = cancel("main", json!({"group":"group"}));
    handle.take_calls();
    for request in [
        cancel("worker", json!({"group":"group"})),
        cancel("main", json!({"group":"other"})),
        cancel("main", json!({"group":"item"})),
        cancel("main", json!({"group":"group","task":"item"})),
        cancel("main", json!({"group":"group","thread":parent})),
        cancel("main", json!({"group":""})),
        cancel("main", json!(["group"])),
    ] {
        let reply = svc.handle_request(2, false, true, &request, &mut log).reply.unwrap();
        assert_eq!(reply["ok"], false, "{reply}");
        assert_eq!(task_delivery(&db), "ready");
    }
    db.execute("UPDATE tasks SET cwd='/other'", []).unwrap();
    assert_eq!(
        svc.handle_request(2, false, true, &good, &mut log).reply.unwrap()["ok"],
        false
    );
    assert_eq!(task_delivery(&db), "ready");
    db.execute("UPDATE tasks SET cwd=?1", [dir.0.to_str().unwrap()])
        .unwrap();
    let result = svc.handle_request(2, false, true, &good, &mut log).reply.unwrap();
    assert_eq!(result["ok"], true, "{result}");
    assert_eq!(task_delivery(&db), "suppressed");
    assert!(handle.calls().is_empty());
    finish_turn(&mut svc, &handle, &mut log, &parent, 1);
    let late = svc.handle_request(2, false, true, &good, &mut log).reply.unwrap();
    assert_eq!(late["ok"], false, "{late}");
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn task_tools_require_a_verified_adapter_owner_and_live_main_turn() {
    for kind in [HarnessKind::Acp, HarnessKind::OpenCode] {
        let dir = TempDir::new();
        let (mut svc, handle, mut log, db, thread, auth, token) = caller(&dir, kind);
        let list = json!({"op":"mcp-list-tools","auth":auth});
        let listed = svc.handle_request(2, false, true, &list, &mut log).reply.unwrap();
        let eligible = kind == HarnessKind::OpenCode;
        let tools = listed["tools"].as_array().unwrap();
        for name in [
            "delegate",
            "cancel_task",
            "integrate_task",
            "task_workspace",
            "remove_task_copies",
            "task_result",
            "task_message",
            "task_messages",
            "delegate_targets",
            "launch_thread",
            "send_thread",
            "stop_thread",
        ] {
            assert_eq!(tools.iter().any(|t| t["name"] == name), eligible, "{name}");
        }
        let targets =
            json!({"op":"mcp-call","auth":auth,"meta_session":"main","tool":"delegate_targets","arguments":{}});
        let ask = |svc: &mut Service, log: &mut Log, frame: &serde_json::Value| {
            svc.handle_request(3, false, true, frame, log).reply.unwrap()
        };
        let reply = ask(&mut svc, &mut log, &targets);
        assert_eq!(reply["ok"], eligible, "{reply}");
        if eligible {
            let send = tools.iter().find(|t| t["name"] == "send_thread").unwrap();
            assert!(send["description"].as_str().unwrap().contains("calling turn"));
            let delegate = tools.iter().find(|t| t["name"] == "delegate").unwrap();
            let item = &delegate["inputSchema"]["properties"]["assignments"]["items"];
            assert_eq!(item["required"], json!(["instance", "model", "effort", "brief"]));
            for field in ["done_when", "stop_when"] {
                assert_eq!(item["properties"][field]["type"], "string");
            }
            let mut fallback = targets.clone();
            fallback["meta_session"] = json!(null);
            fallback["session"] = json!(token);
            assert_eq!(ask(&mut svc, &mut log, &fallback)["ok"], false);
            fallback["meta_session"] = json!("main");
            fallback["session"] = json!("wrong");
            assert_eq!(ask(&mut svc, &mut log, &fallback)["ok"], false);
            db.execute("UPDATE threads SET harness_session_id='other' WHERE id=?1", [&thread])
                .unwrap();
            assert_eq!(ask(&mut svc, &mut log, &targets)["ok"], false);
            db.execute("UPDATE threads SET harness_session_id='main' WHERE id=?1", [&thread])
                .unwrap();
            db.execute(
                "INSERT INTO task_groups (id,folder_id,parent_thread,parent_turn,caller_key,request_hash,created_at)
                       VALUES ('group','folder',?1,1,'check','identity',1)",
                [&thread],
            )
            .unwrap();
            db.execute("INSERT INTO tasks (id,effort,at,seq,person_chose,group_id,position,instance,model,cwd,access,limited_to,state,created_at,child_thread,child_turn)
                       VALUES('item','high',0,1,0,'group',0,'fake','example','/tmp','read-only','commands','working',2,?1,1)",[&thread]).unwrap();
            let nested = ask(&mut svc, &mut log, &list);
            assert!(
                !nested["tools"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|tool| tool["name"] == "delegate" || tool["name"] == "launch_thread")
            );
            let launch = json!({"op":"mcp-call","auth":auth,"meta_session":"main","tool":"launch_thread","arguments":{"plain_talk":true}});
            assert_eq!(ask(&mut svc, &mut log, &launch)["ok"], false);
            assert_eq!(ask(&mut svc, &mut log, &targets)["ok"], false);
            db.execute("DELETE FROM tasks WHERE id='item'", []).unwrap();
            assert_eq!(ask(&mut svc, &mut log, &targets)["ok"], true);
        }
        finish_turn(&mut svc, &handle, &mut log, &thread, 1);
        assert_eq!(ask(&mut svc, &mut log, &targets)["ok"], false);
        svc.shutdown(&mut log).unwrap();
    }
}

#[test]
fn a_main_session_id_alone_cannot_authorize_a_turn_the_harness_began() {
    for kind in HarnessKind::ALL {
        let dir = TempDir::new();
        let (mut svc, handle, mut log, db, thread, auth, token) = caller(&dir, kind);
        buffer_continuation(&mut svc, &handle, &mut log, &thread);
        let refused = |svc: &mut Service, log: &mut Log, mut request: Value| {
            request["session"] = json!(token);
            let refusal = svc.handle_request(2, false, true, &request, log).reply.unwrap();
            assert_eq!(refusal["ok"], false, "{kind:?} {refusal}");
            let reason = refusal["text"].as_str().unwrap();
            assert!(
                reason.contains("background work") && reason.contains("ask the person"),
                "{kind:?} {refusal}"
            );
            reason.to_owned()
        };
        let targets =
            json!({"op":"mcp-call","auth":auth,"meta_session":"main","tool":"delegate_targets","arguments":{}});
        if kind == HarnessKind::OpenCode {
            let early = refused(&mut svc, &mut log, targets.clone());
            assert!(early.contains("current turn"), "{early}");
        }
        let events = svc.on_wake(&mut log);
        assert!(events.broadcasts.iter().any(|event| {
            event.message["event"] == "message" && event.message["origin"] == "harness" && event.message["turn"] == 2
        }));
        for request in [targets, give(&auth), result_call(&auth, &json!({"task":"item"}))] {
            let reason = refused(&mut svc, &mut log, request);
            assert!(
                reason.contains("Scheduled jobs") && reason.contains("delegate results"),
                "{reason}"
            );
        }
        assert_eq!(
            db.query_row("SELECT count(*) FROM tasks", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            0
        );
        svc.shutdown(&mut log).unwrap();
    }
}

#[test]
fn a_delegate_folder_check_cannot_authorize_a_different_turn() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, db, thread, auth, _) = caller(&dir, HarnessKind::OpenCode);
    let pending = svc.handle_request(2, false, true, &give(&auth), &mut log);
    assert!(pending.reply.is_none(), "{:?}", pending.reply);
    finish_turn(&mut svc, &handle, &mut log, &thread, 1);
    let sent = svc
        .handle_request(
            1,
            true,
            false,
            &json!({"op":"send","thread":thread,"text":"Something else"}),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(sent["turn"], 2, "{sent}");
    let error = project_reply(&mut svc, &mut log, 2);
    assert_eq!(error["reply"], "mcp-result", "{error}");
    assert_eq!(error["ok"], false);
    assert!(error["text"].as_str().unwrap().contains("current turn"), "{error}");
    assert_eq!(
        db.query_row("SELECT count(*) FROM tasks", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        0
    );
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn task_confirmation_belongs_to_the_person_and_expires_with_the_bridge() {
    let dir = TempDir::new();
    let (mut svc, _handle, mut log, db, thread, auth, _) = caller(&dir, HarnessKind::OpenCode);
    let when = json!({"op":"set-delegation","expected":{},"delegation":{"when":"only-when-i-ask"}});
    assert_eq!(
        svc.handle_request(1, true, false, &when, &mut log).reply.unwrap()["reply"],
        "ok"
    );
    let ask = svc.handle_request(2, false, true, &give(&auth), &mut log);
    assert!(ask.reply.is_none(), "{:?}", ask.reply);
    let request = &ask
        .broadcasts
        .iter()
        .find(|b| b.message["event"] == "request")
        .unwrap()
        .message["request"];
    let yes = json!({"op":"answer","thread":thread,"request":request,"answer":"once"});
    let peer = crowbar_lever::channel::PeerProcess {
        pid: std::process::id(),
        start_time: Some(1),
    };
    let refused = svc
        .handle_request_from(3, true, false, Some(peer), &yes, &mut log)
        .reply
        .unwrap();
    assert_eq!(refused["code"], "unauthorized", "{refused}");
    svc.on_peer_gone(2);
    let late = svc.handle_request(1, true, false, &yes, &mut log).reply.unwrap();
    assert_eq!(late["code"], "no-request", "{late}");
    let ended = svc.on_wake(&mut log);
    assert!(
        ended
            .broadcasts
            .iter()
            .any(|b| b.message["request"] == *request && b.message["state"] == "withdrawn")
    );
    assert_eq!(
        db.query_row("SELECT count(*) FROM tasks", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        0
    );
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn a_changed_session_keeps_the_catalog_update_but_never_gets_the_brief() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, path) = build_with_config(
        &dir,
        full_capabilities(),
        None,
        HarnessConfig {
            kind: HarnessKind::Codex,
            ..fake_config()
        },
    );
    let db = rusqlite::Connection::open(path).unwrap();
    let cwd = common::home_dir();
    db.execute(
        "INSERT INTO threads (id,harness_name,title,cwd,harness_instance,session_instance,harness_session_id,
             session_continuation_key,mode,model,effort,access_instance,access_session_id,access_cwd,access_config,created_at,updated_at)
         VALUES ('parent','OpenCode','Question',?1,'fake','fake','main',NULL,'read-only+never','example','high','fake','main',?1,'read-only',1,2),
                ('child','OpenCode','Count',?1,'fake','fake','original',?2,'read-only+never','example','high','fake','original',?1,'read-only',2,3)",
        rusqlite::params![cwd, format!("codex:{}", "a".repeat(64))],
    ).unwrap();
    db.execute_batch(
        "INSERT INTO turns (thread_id,turn_number,message,state,created_at,ended_at)
          VALUES ('parent',1,'Question','done',1,2), ('child',1,'First','done',2,3);
         INSERT INTO task_groups (id,folder_id,parent_thread,parent_turn,caller_key,request_hash,created_at)
          VALUES ('group','','parent',1,'original','hash',2);
         INSERT INTO tasks (id,at,seq,person_chose,group_id,position,instance,model,effort,cwd,access,limited_to,state,created_at,ended_at,child_thread,child_turn)
          SELECT 'first',0,1,0,'group',0,'fake',model,effort,cwd,mode,'commands','done',2,3,id,1 FROM threads WHERE id='child';"
    ).unwrap();
    let folder = folder_identity(std::path::Path::new(&common::home_dir()));
    db.execute("UPDATE task_groups SET folder_id=?1", [folder]).unwrap();
    svc.handle_request(1, true, false, &json!({"op":"models"}), &mut log);
    handle.push_events([
        HarnessEvent::Initialized,
        HarnessEvent::ModelsProbed {
            cwd: cwd.clone(),
            result: Ok(one_model_catalog("example")),
        },
        HarnessEvent::EffortsProbed {
            target: EffortTarget::new(cwd, "example"),
            result: Ok(vec![EffortOption {
                id: "high".into(),
                name: "High".into(),
            }]),
        },
    ]);
    svc.on_harness_readable(&mut log);
    let ask = json!({"op":"delegate","thread":"parent","turn":1,"key":"next","assignments":[
        {"brief":"Another question","model":"example","effort":"high","instance":"fake","continue_child":"child"}]});
    let receipt = svc
        .handle_request(2, true, false, &ask, &mut log)
        .reply
        .unwrap_or_else(|| project_reply(&mut svc, &mut log, 2));
    assert_eq!(receipt["reply"], "delegated", "{receipt}");
    drive_harness_start(&mut svc, &mut log, "child");
    handle.push_event(HarnessEvent::Initialized);
    svc.on_harness_readable(&mut log);
    assert!(handle.take_calls().iter().any(
        |c| matches!(c, RecordedCall::EnsureSession { existing_session_id: Some(id), turn: 2, .. } if id == "original")
    ));
    handle.push_event(HarnessEvent::SessionReady {
        thread_id: "child".into(),
        session_id: "other".into(),
        afresh: false,
        catalog: Some(one_model_catalog("updated")),
        current_model: None,
    });
    let events: Vec<_> = svc
        .on_harness_readable(&mut log)
        .broadcasts
        .into_iter()
        .map(|b| b.message)
        .collect();
    assert!(
        events
            .iter()
            .any(|b| b["event"] == "models" && b["models"][0]["id"] == "updated"),
        "{events:?}"
    );
    assert!(
        events.iter().any(|b| b["event"] == "failed" && b["turn"] == 2),
        "{events:?}"
    );
    assert!(
        !handle
            .calls()
            .iter()
            .any(|c| matches!(c, RecordedCall::SendPrompt { .. }))
    );
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn a_thread_cannot_use_either_client_socket_to_launch_or_manage_project_actions_as_the_person() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, db, thread, _, _) = caller(&dir, HarnessKind::OpenCode);
    let launch = json!({"op":"launch-thread","plain_talk":true,"message":"Start another thread"});
    handle.take_calls();
    for person in [true, false] {
        for request in [
            &launch,
            &json!({"op":"launch-thread","project":"p-book","request_id":"lookup"}),
            &json!({"op":"list-projects"}),
            &json!({"op":"update-project","project":"p-book","scripts":[]}),
            &json!({"op":"update-project","project":"p-book","trusted_setup":[]}),
            &json!({"op":"run-project-script","project":"p-book","script_id":"pdf"}),
            &json!({"op":"cancel-project-script","run_id":"a-build"}),
        ] {
            let denied = svc.handle_thread_request(3, person, &thread, request, &mut log);
            assert!(denied.broadcasts.is_empty() && denied.subscribe.is_none());
            let refusal = denied.reply.unwrap();
            assert_eq!(refusal["code"], "unauthorized", "{refusal}");
            let peer = |start_time| crowbar_lever::channel::PeerProcess {
                pid: std::process::id(),
                start_time,
            };
            for sender in [Some(peer(None)), Some(peer(Some(1))), None] {
                let outcome = svc.handle_request_from(3, person, false, sender, request, &mut log);
                assert!(outcome.broadcasts.is_empty() && outcome.subscribe.is_none());
                assert_eq!(outcome.reply.unwrap(), refusal);
            }
        }
    }
    let tool = svc.handle_request(3, false, true, &launch, &mut log);
    assert_eq!(tool.reply.unwrap()["code"], "unsupported");
    assert_eq!(
        db.query_row("SELECT COUNT(*) FROM threads", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        1
    );
    assert!(handle.calls().is_empty());
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn only_the_person_can_answer_a_launch_card_and_its_message_stays_off_the_history_bridge() {
    check_launch_card("root", "Start an independent thread?");
    check_launch_card("copy", "Prepare a separate project copy?");
}

fn check_launch_card(workspace: &str, title: &str) {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, path) = build_with_config(
        &dir,
        full_capabilities(),
        None,
        HarnessConfig {
            kind: HarnessKind::OpenCode,
            ..fake_config()
        },
    );
    let open = json!({"op":"open-project","path":dir.0});
    let opened = svc
        .handle_request(1, true, false, &open, &mut log)
        .reply
        .unwrap_or_else(|| project_reply(&mut svc, &mut log, 1));
    let project = opened["project"].as_str().unwrap();
    let start = json!({"op":"send","cwd":dir.0,"project":project,"mode":"ask-first","text":"Review my notes"});
    let sent = svc
        .handle_request(1, true, false, &start, &mut log)
        .reply
        .unwrap_or_else(|| project_reply(&mut svc, &mut log, 1));
    let thread = sent["thread"].as_str().unwrap();
    drive_harness_start(&mut svc, &mut log, thread);
    handle.set_session_mode("main", "ask-first");
    handle.push_event(HarnessEvent::Initialized);
    svc.on_harness_readable(&mut log);
    handle.push_event(HarnessEvent::SessionReady {
        thread_id: thread.into(),
        session_id: "main".into(),
        afresh: false,
        catalog: Some(ModelCatalog {
            modes: vec!["ask-first".into()],
            forbidden: Vec::new(),
            access_source: None,
            requires_mode: false,
            ..one_model_catalog("example")
        }),
        current_model: Some("example".into()),
    });
    svc.on_harness_readable(&mut log);
    wait_for_project_prompt(&mut svc, &handle, &mut log, thread, 1);
    let (auth, token) = mcp_credentials(&handle, thread);
    let launch = json!({"op":"mcp-call","auth":auth,"session":token,"meta_session":"main","tool":"launch_thread",
        "arguments":{"project":project,"workspace":{"type":workspace},"instance":"fake","model":"example","mode":"ask-first","message":"Private first message"}});
    let pending = svc.handle_request(2, false, true, &launch, &mut log);
    assert!(pending.reply.is_none(), "{:?}", pending.reply);
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    let card = loop {
        let effects = svc.on_wake(&mut log);
        if let Some(request) = effects.broadcasts.into_iter().find(|b| b.message["event"] == "request") {
            break request.message;
        }
        assert!(
            effects.replies.is_empty(),
            "{:?}",
            effects.replies.first().map(|r| &r.message)
        );
        assert!(std::time::Instant::now() < deadline, "missing launch approval");
        std::thread::sleep(Duration::from_millis(1));
    };
    assert_eq!(card["title"], title);
    assert!(card["detail"].as_str().unwrap().contains("Private first message"));
    let link = json!({"thread":thread,"turn":1,"request":card["request"]});
    for person in [true, false] {
        let list = svc
            .handle_request(5, person, false, &json!({"op":"list"}), &mut log)
            .reply
            .unwrap();
        let row = &list["threads"][0];
        assert_eq!(row["project"], project);
        assert_eq!(row["waiting"], true);
        assert!(!list.to_string().contains("Private first message"));
        if person {
            assert!(row.get("pending").is_none());
        } else {
            assert_eq!(row["pending"], json!([{"link":link,"title":card["title"]}]));
        }
    }
    let read = json!({"op":"decisions","version":1});
    for person in [true, false] {
        let outcome = svc.handle_request(5, person, false, &read, &mut log);
        assert!(outcome.broadcasts.is_empty() && outcome.subscribe.is_none());
        let list = outcome.reply.unwrap();
        assert_eq!(list["decisions"][0]["link"]["target"]["id"], card["request"]);
        assert_eq!(
            list["decisions"][0]["reason"],
            if workspace == "copy" { "prepare-copy" } else { "launch" }
        );
        assert!(!list.to_string().contains("Private first message"));
        assert!(!list.to_string().contains(title));
    }
    let open_card = json!({"op":"open-request","link":link});
    let opened = svc.handle_request(5, false, false, &open_card, &mut log);
    assert_eq!(opened.subscribe.as_deref(), Some(thread));
    let record = opened.reply.unwrap();
    assert_eq!(record["source"]["turns"][0]["requests"][0]["detail"], card["detail"]);
    let answer = json!({"op":"answer","thread":thread,"request":card["request"],"answer":"once"});
    for person in [false, true] {
        let thread_answer = svc.handle_thread_request(3, person, thread, &answer, &mut log);
        let unknown = svc.handle_request_from(3, person, false, None, &answer, &mut log);
        for result in [thread_answer, unknown] {
            assert!(result.broadcasts.is_empty() && result.subscribe.is_none());
            assert_eq!(result.reply.unwrap()["code"], "unauthorized");
        }
    }
    let mut decline = answer;
    decline["answer"] = json!("no");
    let declined = svc.handle_request(1, true, false, &decline, &mut log).reply.unwrap();
    assert_eq!(declined["reply"], "ok");
    let stale = svc.handle_request(5, false, false, &open_card, &mut log);
    assert!(stale.subscribe.is_none() && stale.reply.unwrap()["source"].is_null());
    let db = rusqlite::Connection::open(path).unwrap();
    let saved: String = db
        .query_row("SELECT detail FROM requests WHERE thread_id=?1", [thread], |row| {
            row.get(0)
        })
        .unwrap();
    assert!(saved.contains("Private first message"));
    assert_eq!(
        db.query_row("SELECT count(*) FROM threads", [], |row| row.get::<_, i64>(0))
            .unwrap(),
        1
    );
    let history = json!({"op":"mcp-call","auth":auth,"session":token,"meta_session":"main","tool":"read_thread",
        "arguments":{"view":"activity","turn":1}});
    let result = svc.handle_request(4, false, true, &history, &mut log).reply.unwrap();
    assert_eq!(result["ok"], true, "{result}");
    let text = result["text"].as_str().unwrap();
    assert!(text.contains(title));
    assert!(!text.contains("Private first message"));
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn a_thread_cannot_detach_or_recover_an_assignment_through_either_client_socket() {
    let dir = TempDir::new();
    let (mut svc, _handle, mut log, _db, thread, _, _) = caller(&dir, HarnessKind::OpenCode);
    for operation in [
        json!({"op":"promote","thread":thread,"task":"assignment"}),
        json!({"op":"recover-tasks","thread":thread,"group":"group","revision":1,"action":{"kind":"send-again","task":"assignment"}}),
        json!({"op":"recover-tasks","thread":thread,"group":"group","revision":1,"action":{"kind":"return-results"}}),
    ] {
        for person in [true, false] {
            let peer = crowbar_lever::channel::PeerProcess {
                pid: std::process::id(),
                start_time: None,
            };
            let refusal = svc
                .handle_request_from(3, person, false, Some(peer), &operation, &mut log)
                .reply
                .unwrap();
            assert_eq!(refusal["code"], "unauthorized", "{refusal}");
        }
    }
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn making_a_project_checks_the_folder_off_the_loop_and_rechecks_the_turn_before_moving() {
    for bridge in [false, true] {
        let dir = TempDir::new();
        let (mut svc, handle, mut log, db, thread, auth, _) = caller(&dir, HarnessKind::OpenCode);
        std::fs::create_dir(dir.0.join("Book")).unwrap();
        let request = if bridge {
            json!({"op":"mcp-call","auth":auth,"meta_session":"main","tool":"make_project",
                   "arguments":{"name":"Book","place":dir.0}})
        } else {
            finish_turn(&mut svc, &handle, &mut log, &thread, 1);
            json!({"op":"make-project","thread":thread,"path":dir.0.join("Book")})
        };
        let pending = svc.handle_request(2, !bridge, bridge, &request, &mut log);
        assert!(pending.reply.is_none(), "{:?}", pending.reply);
        assert!(pending.broadcasts.is_empty());
        let status = svc.handle_request(3, true, false, &json!({"op":"status"}), &mut log);
        assert_eq!(status.reply.unwrap()["reply"], "status");
        if bridge {
            finish_turn(&mut svc, &handle, &mut log, &thread, 1);
        }
        let sent = svc.handle_request(
            1,
            true,
            false,
            &json!({"op":"send","thread":thread,"text":"Next"}),
            &mut log,
        );
        assert_eq!(sent.reply.unwrap()["turn"], 2);
        let refused = project_reply(&mut svc, &mut log, 2);
        if bridge {
            assert_eq!(refused["reply"], "mcp-result", "{refused}");
            assert_eq!(refused["ok"], false);
        } else {
            assert_eq!(refused["code"], "working", "{refused}");
        }
        let cwd: String = db
            .query_row("SELECT cwd FROM threads WHERE id=?1", [&thread], |r| r.get(0))
            .unwrap();
        assert_eq!(cwd, dir.0.to_str().unwrap());
        svc.shutdown(&mut log).unwrap();
    }
}

#[test]
fn a_verified_parent_gets_only_the_assigned_answer_and_history_cannot_replay_task_payloads() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, db, parent, auth, _) = caller(&dir, HarnessKind::OpenCode);
    saved_answer(&dir, &db, &parent, "Assigned answer");
    db.execute_batch(
        "INSERT INTO projects (id, name) VALUES ('p-one','Manual');
         UPDATE threads SET project_id='p-one',project_state='chosen';",
    )
    .unwrap();
    db.execute(
        "INSERT INTO turns (thread_id,turn_number,message,answer,state,origin,created_at,ended_at)
         VALUES (?1,2,'Results for turn 1.' || char(10) || 'Private evidence','Summary','done','task-result',3,4)",
        [&parent],
    )
    .unwrap();
    db.execute(
        "INSERT INTO acts (id,thread_id,turn_number,harness_call_id,kind,title,state,detail,seq)
         VALUES ('result',?1,1,'result','other','mcp__crowbar__task_result','done','Assigned answer',2),
                ('list',?1,1,'list','other','crowbar_list_threads','done','Private title',3),
                ('read',?1,1,'read','other','read_thread','done','Private excerpt',4)",
        [&parent],
    )
    .unwrap();
    db.execute(
        "INSERT INTO requests (id,thread_id,turn_number,kind,title,detail,answers,state,seq)
         VALUES ('confirm',?1,1,'other','delegate','Private brief','[]','answered',2)",
        [&parent],
    )
    .unwrap();
    handle.take_calls();
    let result = result_reply(&mut svc, &mut log, &auth, &json!({"task":"item"}));
    assert_eq!(result["ok"], true, "{result}");
    assert!(result.to_string().contains("Assigned answer"));
    assert!(!result.to_string().contains("Later answer"));
    for (tool, args) in [
        ("list_threads", json!({})),
        ("read_thread", json!({"thread_id":"child","view":"activity"})),
        ("read_thread", json!({"view":"activity"})),
        ("read_thread", json!({"view":"activity","turn":2,"text_offset":25})),
    ] {
        let req = json!({"op":"mcp-call","auth":auth,"meta_session":"main","tool":tool,"arguments":args});
        let reply = svc.handle_request(2, false, true, &req, &mut log).reply.unwrap();
        assert_eq!(reply["ok"], args.get("thread_id").is_none(), "{reply}");
        if tool == "list_threads" {
            let list: Value = serde_json::from_str(reply["text"].as_str().unwrap()).unwrap();
            assert_eq!(list["total"], 1);
        } else if args.get("thread_id").is_none() && args.get("turn").is_none() {
            let shown = reply.to_string();
            assert!(shown.contains("Results for turn 1"));
            assert!(reply.to_string().contains("Summary"));
        }
        for hidden in ["Private", "Assigned answer", "Later answer", "child", "evidence"] {
            assert!(!reply.to_string().contains(hidden), "{hidden} in {reply}");
        }
    }
    assert_eq!(handle.spawns(), 1);
    let made = handle.take_calls();
    assert!(made.is_empty(), "{made:?}");
    svc.shutdown(&mut log).unwrap();
}
