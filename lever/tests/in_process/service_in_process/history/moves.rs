mod recovery;

use super::*;
use std::fs;

impl History {
    fn initialize_after_move(&mut self, sent: &Value) {
        assert_eq!(sent["turn"], 2, "{sent}");
        drive_harness_start(&mut self.svc, &mut self.log, sent["thread"].as_str().unwrap());
        self.handle.push_event(HarnessEvent::Initialized);
        self.svc.on_harness_readable(&mut self.log);
    }

    pub(super) fn place(&mut self, project: &Value, cwd: &str) -> Value {
        let saved = self.person(json!({"op":"projects"}));
        let owner = saved["projects"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["id"] == *project)
            .unwrap();
        let path = self.dir.0.join(cwd);
        let owner: crowbar_protocol::lever::ProjectSummary = serde_json::from_value(owner.clone()).unwrap();
        let identity = owner.folder_identity(path.to_str().unwrap()).unwrap();
        json!({"project":project, "cwd":path, "folder_identity":identity})
    }
}

#[test]
fn moving_an_idle_thread_changes_discovery_and_hands_off_the_next_turn_without_moving_files() {
    let mut h = History::start();
    let source = h.project(json!({"op":"open-project","path":h.dir.0.join("Manual")}));
    let dest = h.project(json!({"op":"open-project","path":h.dir.0.join("Book"),"create":true}));
    h.matched("project_id IS NOT NULL");
    let cursor = h.check_visible();
    let note = h.dir.0.join("Manual/Pictures/note");
    fs::write(&note, "Leave this here").unwrap();
    let from = h.place(&source, "Manual/Pictures");
    let to = h.place(&dest, "Book");
    let request = json!({"op":"move-to-project","thread":h.target,"turns":1,"from":from,"to":to});
    finish_turn(&mut h.svc, &h.handle, &mut h.log, &h.target, 1);
    h.handle.take_calls();
    assert_eq!(h.project(request.clone()), dest);
    assert_eq!(fs::read_to_string(note).unwrap(), "Leave this here");
    assert_eq!(fs::read_dir(h.dir.0.join("Book")).unwrap().count(), 0);
    h.check_hidden();
    let stale = h.list(json!({"cursor":cursor}));
    assert_eq!(stale["threads"], json!([]));
    assert_eq!(stale["total"], 1);
    let all = h.person(json!({"op":"list"}));
    let rows = all["threads"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    let moved = rows.iter().find(|row| row["thread"] == h.target).unwrap();
    assert_eq!(moved["project"], dest);
    assert_eq!(moved["cwd"], to["cwd"]);
    assert_eq!(moved["turns"], 1);
    assert_eq!(h.person(request)["code"], "project-error");
    let calls = h.handle.take_calls();
    assert!(calls.iter().any(|call| matches!(call,
        RecordedCall::DetachSession { thread_id, .. } if thread_id == &h.target
    )));
    assert!(!calls.iter().any(|call| matches!(call, RecordedCall::SendPrompt { .. })));
    let sent = h.person(json!({"op":"send","thread":h.target,"text":"Continue in Book"}));
    h.initialize_after_move(&sent);
    assert!(h.handle.take_calls().iter().any(|call| matches!(call,
        RecordedCall::EnsureSession { cwd, existing_session_id: None, .. } if cwd == &to["cwd"]
    )));
    h.handle.set_session_mode("book-session", "ask-first");
    h.handle.push_event(HarnessEvent::SessionReady {
        thread_id: h.target.clone(),
        session_id: "book-session".into(),
        afresh: false,
        catalog: None,
        current_model: None,
    });
    h.svc.on_harness_readable(&mut h.log);
    let target = h.target.clone();
    wait_for_project_prompt(&mut h.svc, &h.handle, &mut h.log, &target, 2);
    assert!(h.handle.take_calls().iter().any(|call| matches!(call,
        RecordedCall::SendPrompt { turn: 2, context: Some(text), .. }
            if text.contains("<thread-history>") && text.contains("Private draft") && !text.contains("Caller")
    )));
    h.svc.shutdown(&mut h.log).unwrap();
}

pub(super) fn surface(svc: &mut Service, log: &mut Log, request: Value) -> Value {
    svc.handle_request(1, false, false, &request, log)
        .reply
        .unwrap_or_else(|| project_reply(svc, log, 1))
}

#[test]
fn moving_holds_persistent_waits_and_revokes_only_the_moving_threads_allowances() {
    let dir = TempDir::new();
    let fulcrum = FakeShareFulcrum::start(&dir.0);
    let (mut svc, handle, mut log, _) = build_service_with_fulcrum(&dir, full_capabilities(), fulcrum.sock.clone());
    let old = dir.0.join("old");
    let new = dir.0.join("new");
    fs::create_dir(&old).unwrap();
    fs::create_dir(&new).unwrap();
    let thread = set_wait_between_turns(
        &mut svc,
        &handle,
        &mut log,
        &old,
        json!({"on":"file_changed", "path":"result", "repeat":true}),
    );
    fulcrum.grant(&thread, "allowance");
    fulcrum.grant("t-other", "allowance");
    let saved = surface(&mut svc, &mut log, json!({"op":"open-project","path":new}));
    let identity = crowbar_protocol::lever::DirectoryIdentity::at(&new).unwrap();
    let request = json!({"op":"move-to-project","thread":thread,"turns":1,
        "from":{"project":null,"cwd":old},
        "to":{"project":saved["project"],"cwd":new,"folder_identity":identity}});
    let answer = surface(&mut svc, &mut log, request);
    assert_eq!(answer["reply"], "project-saved", "{answer}");
    assert_eq!(fulcrum.revoked_threads(), std::slice::from_ref(&thread));
    let waits = json!({"op":"waits","thread":thread});
    let held = surface(&mut svc, &mut log, waits.clone());
    assert_eq!(held["waits"][0]["held"], "moved", "{held}");
    for folder in [&old, &new] {
        fs::write(folder.join("result"), "ready").unwrap();
        svc.frames_on_wait_fds_ready();
        svc.on_wake(&mut log);
    }
    assert_eq!(surface(&mut svc, &mut log, waits.clone())["waits"][0]["turns"], 0);
    let sent = surface(
        &mut svc,
        &mut log,
        json!({"op":"send","thread":thread,"text":"Continue"}),
    );
    assert_eq!(sent["turn"], 2, "{sent}");
    assert!(surface(&mut svc, &mut log, waits.clone())["waits"][0]["held"].is_null());
    drive_init_and_session(&mut svc, &handle, &mut log, &thread, "continued", "full-access");
    finish_turn(&mut svc, &handle, &mut log, &thread, 2);
    svc.on_wake(&mut log);
    let idle = svc.wait_poll_fds().len();
    handle.take_calls();
    fs::write(old.join("result"), "original").unwrap();
    svc.frames_on_wait_fds_ready();
    svc.on_wake(&mut log);
    assert_eq!(svc.wait_poll_fds().len(), idle);
    assert_eq!(surface(&mut svc, &mut log, waits.clone())["waits"][0]["turns"], 0);
    fs::write(new.join("result"), "destination").unwrap();
    svc.frames_on_wait_fds_ready();
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    loop {
        svc.on_wake(&mut log);
        if handle.calls().iter().any(|call| {
            matches!(call,
                RecordedCall::SendPrompt { turn: 3, text, .. } if text.contains("result")
            )
        }) {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the new folder did not wake the thread"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(surface(&mut svc, &mut log, waits)["waits"][0]["turns"], 1);
    svc.shutdown(&mut log).unwrap();
}

impl History {
    fn move_request(&mut self) -> Value {
        let source = self.project(json!({"op":"open-project","path":self.dir.0.join("Manual")}));
        let book = self.dir.0.join("Book");
        let dest = self.project(json!({"op":"open-project","path":book,"create":!book.exists()}));
        self.matched("project_id IS NOT NULL");
        let from = self.place(&source, "Manual/Pictures");
        let to = self.place(&dest, "Book");
        json!({"op":"move-to-project","thread":self.target,"turns":1,"from":from,"to":to})
    }

    fn settle(&mut self) {
        finish_turn(&mut self.svc, &self.handle, &mut self.log, &self.target, 1);
        self.handle.take_calls();
    }

    fn assert_at(&mut self, location: &Value) {
        let all = self.person(json!({"op":"list"}));
        let rows = all["threads"].as_array().unwrap();
        assert_eq!(rows.len(), 2);
        let saved = rows.iter().find(|row| row["thread"] == self.target).unwrap();
        assert_eq!(saved["project"], location["project"]);
        assert_eq!(saved["cwd"], location["cwd"]);
        assert_eq!(saved["turns"], 1);
        assert!(
            !self
                .handle
                .take_calls()
                .iter()
                .any(|call| matches!(call, RecordedCall::SendPrompt { .. }))
        );
    }
}

fn reversed(request: &Value) -> Value {
    let mut undo = request.clone();
    undo["from"] = request["to"].clone();
    undo["to"] = request["from"].clone();
    undo
}

#[test]
fn the_destination_can_discover_a_move_until_undo_or_a_move_to_no_project() {
    let mut h = History::with_caller_in("Book");
    let request = h.move_request();
    h.settle();
    h.check_hidden();
    h.project(request.clone());
    h.check_visible();
    h.project(reversed(&request));
    h.assert_at(&request["from"]);
    h.check_hidden();
    h.project(request.clone());
    let home = h.person(json!({"op":"projects"}))["home"].clone();
    let mut leave = reversed(&request);
    leave["to"] = json!({"project":null,"cwd":home});
    assert!(h.project(leave.clone()).is_null());
    h.assert_at(&leave["to"]);
    h.check_hidden();
    h.project(reversed(&leave));
    h.check_visible();
    h.svc.shutdown(&mut h.log).unwrap();
}

#[test]
fn a_project_change_waits_for_a_schedule_call_to_report_its_result() {
    for preparing in [false, true] {
        let mut h = History::start();
        if preparing {
            assert!(h.start_make_project("New").is_none());
        }
        h.handle.set_pending_schedule(Some(h.caller.clone()));
        let reply = if preparing {
            project_reply(&mut h.svc, &mut h.log, 2)
        } else {
            h.make_project("New")
        };
        assert_eq!(reply["ok"], false, "{reply}");
        assert!(reply["text"].as_str().unwrap().contains("Claude Code"), "{reply}");
        assert_eq!(h.dir.0.join("New").is_dir(), preparing);
        assert_eq!(h.person(json!({"op":"projects"}))["projects"], json!([]));
        h.handle.set_pending_schedule(None);
        let retry = h.make_project("Ready");
        assert_eq!(retry["ok"], true, "{retry}");
        assert!(h.dir.0.join("Ready").is_dir());
        h.svc.shutdown(&mut h.log).unwrap();
    }
}

#[test]
fn making_a_project_keeps_the_scheduled_job_and_the_folder_in_place() {
    for agent in [true, false] {
        let mut h = History::start();
        let thread = if agent {
            h.caller.clone()
        } else {
            h.settle();
            h.target.clone()
        };
        h.handle.set_session_wait(Some(
            serde_json::from_value(json!({
                "wait":"w-scheduled","thread":thread,"on":"session","what":"Claude Code job",
                "jobs":[{"label":"Read the draft.","next":1234}],"next":1234
            }))
            .unwrap(),
        ));
        let reply = if agent {
            h.make_project("New")
        } else {
            h.person(json!({"op":"make-project","thread":thread,"name":"New","place":h.dir.0}))
        };
        assert!(
            reply.to_string().contains("Claude Code") && reply.to_string().contains("Stop"),
            "{reply}"
        );
        assert!(!h.dir.0.join("New").exists());
        assert_eq!(
            h.person(json!({"op":"waits","thread":thread}))["waits"][0]["wait"],
            "w-scheduled"
        );
        h.svc.shutdown(&mut h.log).unwrap();
    }
}

#[test]
fn moving_an_idle_thread_names_the_scheduled_jobs_that_prevent_the_move() {
    let mut h = History::start();
    let request = h.move_request();
    h.settle();
    let job = json!({
        "wait":"w-scheduled","thread":h.target,"on":"session","what":"Claude Code job",
        "jobs":[{"label":"Read the draft.","next":1234}],"next":1234
    });
    h.handle.set_session_wait(Some(serde_json::from_value(job).unwrap()));
    let refused = h.person(request.clone());
    assert_eq!(refused["code"], "project-error", "{refused}");
    let reason = refused["message"].as_str().unwrap();
    assert!(reason.contains("Claude Code") && reason.contains("Stop"), "{reason}");
    h.assert_at(&request["from"]);
    let pending = h.person(json!({"op":"waits","thread":h.target}));
    assert_eq!(pending["waits"][0]["wait"], "w-scheduled");
    h.handle.set_session_wait(None);
    h.project(request.clone());
    h.assert_at(&request["to"]);
    h.svc.shutdown(&mut h.log).unwrap();
}

#[test]
fn a_move_requires_the_person_an_idle_thread_and_the_reviewed_destination() {
    let mut h = History::start();
    let request = h.move_request();
    assert_eq!(h.person(request.clone())["code"], "project-error");
    h.settle();
    for person in [false, true] {
        let outcome = h.svc.handle_thread_request(2, person, &h.caller, &request, &mut h.log);
        assert_eq!(outcome.reply.unwrap()["code"], "unauthorized");
    }
    let mut invalid = request.clone();
    invalid["to"].as_object_mut().unwrap().remove("project");
    assert_eq!(h.person(invalid)["code"], "invalid-request");
    for (key, bad) in [("turns", json!(0)), ("from", request["to"].clone())] {
        let mut invalid = request.clone();
        invalid[key] = bad;
        assert_eq!(h.person(invalid)["code"], "project-error");
    }
    for (key, bad) in [
        ("folder_identity", json!("stale")),
        ("cwd", request["from"]["cwd"].clone()),
    ] {
        let mut invalid = request.clone();
        invalid["to"][key] = bad;
        assert_eq!(h.person(invalid)["code"], "project-error");
    }
    h.db.execute(
        "INSERT INTO root_asks VALUES ('pending',?1,1,'{}','Waiting',1)",
        [&h.target],
    )
    .unwrap();
    assert_eq!(h.person(request.clone())["code"], "project-error");
    h.db.execute_batch("DELETE FROM root_asks;").unwrap();
    let book = h.dir.0.join("Book");
    fs::rename(&book, h.dir.0.join("Away")).unwrap();
    assert_eq!(h.person(request.clone())["code"], "project-error");
    assert!(!book.exists());
    fs::create_dir(&book).unwrap();
    assert_eq!(h.person(request)["code"], "project-error");
    h.check_visible();
    h.svc.shutdown(&mut h.log).unwrap();
}

#[test]
fn the_next_delegate_honors_limits_on_the_destination_and_its_enclosing_folder() {
    let mut h = History::start();
    let mut request = h.move_request();
    h.settle();
    let restricted = h.dir.0.join("Book");
    let nested = restricted.join("Appendix");
    fs::create_dir(&nested).unwrap();
    let rules = json!({"op":"set-project-delegation","expected":[],"projects":[
        {"folder":restricted,"allowed":[]},{"folder":nested,"allowed":["fake"]}
    ]});
    assert_eq!(h.person(rules)["reply"], "ok");
    let targets = json!({"op":"delegate-targets","thread":h.target,"instance":"fake"});
    let original = h.person(targets.clone())["targets"][0].clone();
    assert!(original["status"].is_string() && original["status"] != "project-restricted");
    request["to"] = h.place(&request["to"]["project"], "Book/Appendix");
    h.project(request.clone());
    let destination = h.person(targets.clone());
    assert_eq!(
        destination["targets"][0]["status"], "project-restricted",
        "{destination}"
    );
    assert_eq!(destination["targets"][0]["models"], json!([]));
    h.project(reversed(&request));
    assert_eq!(h.person(targets)["targets"][0], original);
    h.assert_at(&request["from"]);
    h.svc.shutdown(&mut h.log).unwrap();
}

#[test]
fn a_move_in_progress_blocks_archiving_either_project_and_invalidates_both_reviews() {
    let mut h = History::start();
    let request = h.move_request();
    h.settle();
    let confirmations = ["from", "to"].map(|side| {
        let project = &request[side]["project"];
        let preview = h.person(json!({"op":"preview-project-archive","project":project}));
        assert_eq!(preview["reply"], "project-archive-preview", "{preview}");
        json!({"op":"archive-project","project":project,"revision":preview["revision"]})
    });
    let pending = h.svc.handle_request(4, true, false, &request, &mut h.log);
    assert!(pending.reply.is_none());
    for confirm in &confirmations {
        let refusal = h.person(confirm.clone());
        assert_eq!(refusal["code"], "project-error", "{refusal}");
        assert!(refusal["message"].as_str().unwrap().contains("in progress"));
    }
    assert_eq!(project_reply(&mut h.svc, &mut h.log, 4)["reply"], "project-saved");
    for confirm in confirmations {
        let refusal = h.person(confirm);
        assert_eq!(refusal["code"], "project-error", "{refusal}");
        assert!(refusal["message"].as_str().unwrap().contains("changed"));
    }
    h.assert_at(&request["to"]);
    let list = h.person(json!({"op":"list"}));
    assert!(
        list["threads"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["thread"] == h.caller && row["working"] == true)
    );
    h.svc.shutdown(&mut h.log).unwrap();
}

#[test]
fn messages_queued_while_checking_the_folder_block_the_move_without_losing_work() {
    let mut h = History::start();
    let request = h.move_request();
    h.settle();
    let pending = h.svc.handle_request(4, true, false, &request, &mut h.log);
    assert!(pending.reply.is_none());
    h.db.execute(
        "INSERT INTO queued (id,thread_id,turn_number,text,state,created_at)
         VALUES ('later',?1,1,'Keep here','queued',3)",
        [&h.target],
    )
    .unwrap();
    let refused = project_reply(&mut h.svc, &mut h.log, 4);
    assert_eq!(refused["code"], "project-error", "{refused}");
    h.assert_at(&request["from"]);
    let count: i64 =
        h.db.query_row(
            "SELECT count(*) FROM queued WHERE thread_id=?1 AND state='queued' AND text='Keep here'",
            [&h.target],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(count, 1);
    h.svc.shutdown(&mut h.log).unwrap();
}

#[test]
fn disconnects_and_failed_writes_leave_one_destination_and_one_history_after_restart() {
    let mut h = History::start();
    let request = h.move_request();
    h.settle();
    let outcome = h.svc.handle_request(4, true, false, &request, &mut h.log);
    assert!(outcome.reply.is_none());
    h.svc.on_peer_gone(4);
    h.svc.shutdown(&mut h.log).unwrap();
    (h.svc, h.handle, h.log, _) = build_service(&h.dir, full_capabilities(), None);
    h.assert_at(&request["from"]);
    h.db.execute_batch(
        "CREATE TRIGGER interrupt BEFORE UPDATE OF project_id ON threads
         BEGIN SELECT RAISE(ABORT,'interrupted'); END;",
    )
    .unwrap();
    assert!(h.person(request.clone())["code"].is_string());
    h.db.execute_batch("DROP TRIGGER interrupt;").unwrap();
    h.assert_at(&request["from"]);
    let saved = |db: &Connection, thread: &str| {
        db.query_row(
            "SELECT harness_session_id IS NULL,needs_handoff,
             (SELECT count(*) FROM ignored_sessions WHERE thread_id=?1) FROM threads WHERE id=?1",
            [thread],
            |row| Ok((row.get::<_, bool>(0)?, row.get::<_, bool>(1)?, row.get::<_, i64>(2)?)),
        )
        .unwrap()
    };
    assert_eq!(saved(&h.db, &h.target), (false, false, 0));
    h.project(request.clone());
    h.svc.shutdown(&mut h.log).unwrap();
    (h.svc, h.handle, h.log, _) = build_service(&h.dir, full_capabilities(), None);
    assert_eq!(h.person(request.clone())["code"], "project-error");
    h.assert_at(&request["to"]);
    assert_eq!(saved(&h.db, &h.target), (true, true, 1));
    h.svc.shutdown(&mut h.log).unwrap();
}

#[test]
fn a_delegated_or_promoted_child_thread_keeps_the_folder_it_was_given() {
    let mut h = History::start();
    let request = h.move_request();
    h.settle();
    let cwd = request["from"]["cwd"].as_str().unwrap();
    h.db.execute(
        "INSERT INTO task_groups (id,folder_id,parent_thread,parent_turn,caller_key,request_hash,created_at)
         VALUES ('given','folder',?1,1,'key','hash',10)",
        [&h.caller],
    )
    .unwrap();
    h.db.execute(
        "INSERT INTO tasks (id,effort,at,seq,person_chose,group_id,position,instance,model,cwd,access,limited_to,state,created_at,ended_at,child_thread,child_turn)
         VALUES ('assigned','high',0,1,0,'given',0,'fake','m',?1,'read-only','commands','done',10,11,?2,1)",
        [cwd, &h.target],
    )
    .unwrap();
    let refused = h.person(request.clone());
    assert_eq!(refused["code"], "project-error", "{refused}");
    assert!(
        refused["message"].as_str().unwrap().contains("child thread"),
        "{refused}"
    );
    h.assert_at(&request["from"]);
    h.db.execute(
        "INSERT INTO promotions (child_thread,folder_id,parent_thread,parent_turn,group_id,task_id,instance,model,effort,cwd,access,limited_to,child_turn)
         VALUES (?2,'folder',?3,1,'given','assigned','fake','m','high',?1,'read-only','commands',1)",
        [cwd, &h.target, &h.caller],
    )
    .unwrap();
    h.db.execute_batch("DELETE FROM tasks; DELETE FROM task_groups;")
        .unwrap();
    let refused = h.person(request.clone());
    assert!(
        refused["message"].as_str().unwrap().contains("child thread"),
        "{refused}"
    );
    h.assert_at(&request["from"]);
    h.db.execute_batch("DELETE FROM promotions;").unwrap();
    h.project(request.clone());
    h.assert_at(&request["to"]);
    h.svc.shutdown(&mut h.log).unwrap();
}

impl History {
    pub(super) fn attach_side(&self, child: &str, parent: &str) {
        self.db
            .execute(
                "INSERT INTO thread_sides (child,parent,parent_turn,instance,cwd)
                 SELECT id,?2,1,harness_instance,cwd FROM threads WHERE id=?1",
                [child, parent],
            )
            .unwrap();
    }

    fn cwd_of(&self, thread: &str) -> String {
        self.db
            .query_row("SELECT cwd FROM threads WHERE id=?1", [thread], |row| row.get(0))
            .unwrap()
    }
}

#[test]
fn a_side_keeps_its_folder_and_its_parent_moves_once_the_side_is_independent() {
    let mut h = History::start();
    let request = h.move_request();
    h.settle();
    let (caller, target) = (h.caller.clone(), h.target.clone());
    h.attach_side(&target, &caller);
    let refused = h.person(request.clone());
    assert_eq!(refused["code"], "project-error", "{refused}");
    assert!(
        refused["message"].as_str().unwrap().contains("child thread"),
        "{refused}"
    );
    h.assert_at(&request["from"]);
    h.db.execute_batch("DELETE FROM thread_sides;").unwrap();
    h.attach_side(&caller, &target);
    let refused = h.person(request.clone());
    assert_eq!(refused["code"], "project-error", "{refused}");
    assert!(
        refused["message"].as_str().unwrap().contains("make it independent"),
        "{refused}"
    );
    h.assert_at(&request["from"]);
    h.db.execute("UPDATE thread_sides SET independent=1 WHERE child=?1", [&caller])
        .unwrap();
    h.project(request.clone());
    h.assert_at(&request["to"]);
    h.svc.shutdown(&mut h.log).unwrap();
}

#[test]
fn an_archived_side_does_not_hold_its_parent_in_place() {
    let mut h = History::start();
    let request = h.move_request();
    h.settle();
    let (caller, target) = (h.caller.clone(), h.target.clone());
    h.attach_side(&caller, &target);
    h.db.execute("UPDATE threads SET archived=1 WHERE id=?1", [&caller])
        .unwrap();
    h.project(request.clone());
    assert_eq!(h.cwd_of(&target), request["to"]["cwd"].as_str().unwrap());
    h.svc.shutdown(&mut h.log).unwrap();
}

#[test]
fn a_running_or_unconfirmed_project_action_blocks_a_move() {
    let mut h = History::start();
    let request = h.move_request();
    h.settle();
    let groups = h.dir.0.join("groups");
    let owner = groups.join("threads").join(&h.target);
    let action = owner.join("project-action");
    fs::create_dir_all(&action).unwrap();
    fs::write(groups.join("cgroup.procs"), "").unwrap();
    for group in [&owner, &action] {
        fs::write(group.join("cgroup.procs"), "").unwrap();
        fs::write(group.join("cgroup.events"), "populated 0\n").unwrap();
        fs::write(group.join("cgroup.kill"), "").unwrap();
    }
    h.svc.set_cgroup_root_for_test(groups, &mut h.log);
    let events = action.join("cgroup.events");
    for status in [Some("populated 1\n"), None] {
        match status {
            Some(status) => fs::write(&events, status).unwrap(),
            None => fs::remove_file(&events).unwrap(),
        }
        let refused = h.person(request.clone());
        assert_eq!(refused["code"], "project-error", "{status:?} {refused}");
        assert!(
            refused["message"].as_str().unwrap().contains("project action"),
            "{refused}"
        );
        h.assert_at(&request["from"]);
    }
    fs::write(&events, "populated 0\n").unwrap();
    h.project(request.clone());
    h.assert_at(&request["to"]);
    h.svc.shutdown(&mut h.log).unwrap();
}

#[test]
fn undo_into_no_project_refuses_a_replaced_folder() {
    undo_into_no_project_after(|original| fs::create_dir(original).unwrap());
}

#[test]
fn undo_into_no_project_refuses_a_link_to_another_folder() {
    undo_into_no_project_after(|original| {
        let elsewhere = original.with_file_name("Elsewhere");
        fs::create_dir(&elsewhere).unwrap();
        std::os::unix::fs::symlink(elsewhere, original).unwrap();
    });
}

#[test]
fn undo_into_no_project_returns_to_a_folder_that_was_missing_at_the_move() {
    let mut h = History::start();
    h.settle();
    let book = h.dir.0.join("Book");
    let dest = h.project(json!({"op":"open-project","path":book,"create":true}));
    h.matched("project_id IS NULL");
    let original = h.dir.0.join("Manual/Pictures");
    let unplugged = h.dir.0.join("Unplugged");
    fs::rename(&original, &unplugged).unwrap();
    let from = json!({"project":null,"cwd":original});
    let request = json!({"op":"move-to-project","thread":h.target,"turns":1,"from":from,"to":h.place(&dest, "Book")});
    h.project(request.clone());
    h.assert_at(&request["to"]);
    fs::rename(&unplugged, &original).unwrap();
    assert!(h.project(reversed(&request)).is_null());
    h.assert_at(&request["from"]);
    h.svc.shutdown(&mut h.log).unwrap();
}

fn undo_into_no_project_after(replace: impl Fn(&std::path::Path)) {
    let mut h = History::start();
    h.settle();
    let book = h.dir.0.join("Book");
    let dest = h.project(json!({"op":"open-project","path":book,"create":true}));
    h.matched("project_id IS NULL");
    let original = h.dir.0.join("Manual/Pictures");
    let from = json!({"project":null,"cwd":original});
    let request = json!({"op":"move-to-project","thread":h.target,"turns":1,"from":from,"to":h.place(&dest, "Book")});
    h.project(request.clone());
    let kept = h.dir.0.join("Manual/Kept");
    fs::rename(&original, &kept).unwrap();
    replace(&original);
    let refused = h.person(reversed(&request));
    assert_eq!(refused["code"], "project-error", "{refused}");
    assert!(
        refused["message"]
            .as_str()
            .unwrap()
            .ends_with("Restore the original folder, or move the thread to another folder or project."),
        "{refused}"
    );
    h.assert_at(&request["to"]);
    match fs::symlink_metadata(&original) {
        Ok(found) if found.is_symlink() => fs::remove_file(&original).unwrap(),
        _ => fs::remove_dir(&original).unwrap(),
    }
    fs::rename(&kept, &original).unwrap();
    assert!(h.project(reversed(&request)).is_null());
    h.assert_at(&request["from"]);
    h.svc.shutdown(&mut h.log).unwrap();
}

#[test]
fn moving_out_of_a_removed_project_does_not_make_it_a_destination() {
    let mut h = History::start();
    let request = h.move_request();
    h.settle();
    assert_eq!(
        h.person(json!({"op":"remove-project","project":request["from"]["project"]}))["reply"],
        "ok"
    );
    assert_eq!(h.project(request.clone()), request["to"]["project"]);
    assert_eq!(h.person(reversed(&request))["code"], "project-error");
    h.assert_at(&request["to"]);
}
