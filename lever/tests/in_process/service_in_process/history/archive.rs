use super::*;

impl History {
    fn listed(&mut self, thread: &str) -> Value {
        let list = self.person(json!({"op":"list","archived":true}));
        list["threads"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["thread"] == thread)
            .unwrap()
            .clone()
    }

    fn finish_target(&mut self) {
        finish_turn(&mut self.svc, &self.handle, &mut self.log, &self.target, 1);
    }

    fn preview(&mut self, project: &Value) -> Value {
        let preview = self.person(json!({"op":"preview-project-archive","project":project}));
        assert_eq!(preview["reply"], "project-archive-preview", "{preview}");
        assert_eq!(preview["project"], *project);
        assert!(preview["revision"].as_str().is_some_and(|r| !r.is_empty()));
        preview
    }

    fn confirm_archive(&mut self, preview: &Value) -> Value {
        self.person(json!({"op":"archive-project","project":preview["project"],"revision":preview["revision"]}))
    }

    fn ask_on_target(&mut self) {
        self.handle.push_event(HarnessEvent::PermissionRequested {
            thread_id: self.target.clone(),
            harness_subagent_id: None,
            subagent_title: None,
            handle: 55,
            harness_call_id: "review".into(),
            kind: Some("command".into()),
            title: "Review the changes".into(),
            detail: None,
            path: None,
            answers: vec![("once".into(), "Allow once".into())],
            questions: Vec::new(),
        });
        self.svc.on_harness_readable(&mut self.log);
    }
}

#[test]
fn finishing_an_idle_thread_explains_how_to_end_its_native_jobs() {
    let mut h = History::start();
    h.finish_target();
    let id = h.target.clone();
    let finish = json!({"op":"finish-thread","thread":id,"turns":1,"finished":true});
    let wait = json!({
        "wait":"w-book","thread":h.target,"on":"session","what":"Claude Code job",
        "jobs":[{"label":"Review the book."}]
    });
    h.handle.set_session_wait(Some(serde_json::from_value(wait).unwrap()));
    let refused = h.person(finish.clone());
    assert_eq!(refused["code"], "working", "{refused}");
    let reason = refused["message"].as_str().unwrap();
    assert!(reason.contains("Claude Code") && reason.contains("Stop"), "{reason}");
    assert_eq!(h.listed(&id).get("finished"), None);
    h.handle.set_session_wait(None);
    assert_eq!(h.person(finish)["reply"], "thread-finished");
    h.svc.shutdown(&mut h.log).unwrap();
}

#[test]
fn finish_thread_is_deliberate_persistent_and_clears_only_on_an_accepted_message() {
    let mut h = History::start();
    let id = h.target.clone();
    let finish = json!({"op":"finish-thread","thread":id,"turns":1,"finished":true});
    assert_eq!(h.person(finish.clone())["code"], "working");
    h.finish_target();
    h.db.execute("UPDATE threads SET updated_at=1 WHERE id=?1", [&id])
        .unwrap();
    assert_eq!(h.listed(&id).get("finished"), None);
    assert_eq!(h.person(finish.clone())["reply"], "thread-finished");
    assert_eq!(h.listed(&id)["finished"], true);
    assert_eq!(h.listed(&id)["state"], "done");
    let found = moves::surface(
        &mut h.svc,
        &mut h.log,
        json!({"op":"search-history","request":1,"text":"Private draft"}),
    );
    assert_eq!(found["page"]["matches"][0]["link"]["thread"], id, "{found}");
    assert_eq!(
        h.person(json!({"op":"send","thread":id,"text":""}))["code"],
        "invalid-request"
    );
    assert_eq!(h.listed(&id)["finished"], true);
    let reopen = json!({"op":"finish-thread","thread":id,"turns":1,"finished":false});
    assert_eq!(h.person(reopen.clone())["reply"], "thread-finished");
    assert_eq!(h.listed(&id).get("finished"), None);
    assert_eq!(h.person(finish.clone())["reply"], "thread-finished");
    h.svc.shutdown(&mut h.log).unwrap();
    (h.svc, h.handle, h.log, _) = build_service(&h.dir, full_capabilities(), None);
    assert_eq!(h.listed(&id)["finished"], true);
    assert_eq!(h.handle.spawns(), 0);
    let sent = h.person(json!({"op":"send","thread":id,"text":"One more question"}));
    assert_eq!(sent["turn"], 2, "{sent}");
    assert_eq!(h.listed(&id).get("finished"), None);
    drive_init_and_session(&mut h.svc, &h.handle, &mut h.log, &id, "Private draft", "ask-first");
    finish_turn(&mut h.svc, &h.handle, &mut h.log, &id, 2);
    assert_eq!(h.person(finish)["code"], "refused");
    assert_eq!(h.listed(&id).get("finished"), None);
    h.svc.shutdown(&mut h.log).unwrap();
}

#[test]
fn finish_thread_and_project_archive_controls_require_the_person_on_both_sockets() {
    let mut h = History::start();
    h.finish_target();
    for request in [
        json!({"op":"finish-thread","thread":h.target,"turns":1,"finished":true}),
        json!({"op":"preview-project-archive","project":"p-one"}),
        json!({"op":"archive-project","project":"p-one","revision":"old"}),
        json!({"op":"restore-project","project":"p-one","archive":"old"}),
    ] {
        for person in [false, true] {
            for reply in [
                h.svc.handle_thread_request(2, person, &h.caller, &request, &mut h.log),
                h.svc.handle_request_from(3, person, false, None, &request, &mut h.log),
            ] {
                assert_eq!(reply.reply.unwrap()["code"], "unauthorized", "{request}");
                assert!(reply.broadcasts.is_empty());
                assert!(reply.subscribe.is_none());
            }
        }
    }
    h.svc.shutdown(&mut h.log).unwrap();
}

#[test]
fn project_archive_rechecks_session_jobs_even_during_the_same_turn() {
    let mut h = History::in_folders("Elsewhere", "Manual/Pictures");
    let project = h.project(json!({"op":"open-project","path":h.dir.0.join("Manual")}));
    h.matched("project_choices IS NULL");
    let thread = h.target.clone();
    let group = |id: &str| {
        serde_json::from_value(json!({
            "wait":id,"thread":thread,"on":"session","what":"Claude Code job",
            "jobs":[{"label":"Read the draft.","next":1234}],"next":1234
        }))
        .unwrap()
    };
    h.handle.set_session_wait(Some(group("w-first")));
    let before = h.preview(&project);
    assert_eq!(before["working"], 1);
    h.handle.set_session_wait(Some(group("w-second")));
    let stale = h.confirm_archive(&before);
    assert_eq!(stale["code"], "project-error", "{stale}");
    assert_eq!(h.listed(&thread)["working"], true);
    let after = h.preview(&project);
    assert_ne!(before["revision"], after["revision"]);
    assert_eq!(after["session_jobs"], 1);
    assert_eq!(after["schedules"], 0);
    assert_eq!(after["waits"], 0);
    h.finish_target();
    let idle = h.preview(&project);
    assert_eq!(idle["session_jobs"], 1);
    assert_eq!(idle["working"], 0);
    assert_ne!(idle["revision"], after["revision"]);
    assert_eq!(h.confirm_archive(&idle)["reply"], "project-archived");
    assert_eq!(h.person(json!({"op":"waits","thread":thread}))["waits"], json!([]));
    h.svc.shutdown(&mut h.log).unwrap();
}

#[test]
fn project_archive_reviews_current_work_and_holds_schedules_across_restore_and_restart() {
    let mut h = History::in_folders("Elsewhere", "Manual/Pictures");
    let folder = h.dir.0.join("Manual");
    let id = h.project(json!({"op":"open-project","path":folder}));
    h.matched("project_choices IS NULL");
    let file = folder.join("draft.txt");
    std::fs::write(&file, "Only draft").unwrap();
    let thread = h.target.clone();
    let other = h.caller.clone();
    assert_eq!(h.listed(&thread)["project"], id);
    h.db.execute(
        "INSERT INTO waits(id,thread_id,kind,spec,what,repeat,next_at,created_at)
         VALUES ('w-clock',?1,'time','{\"every\":3600,\"note\":\"Check the report.\\nFlag errors.\"}','Hourly',1,?2,1),
                ('w-news',?1,'notification_arrived','{\"note\":\"Summarize the news.\"}','News',1,NULL,2)",
        rusqlite::params![thread, unix_now() + 3600],
    )
    .unwrap();
    h.handle.set_decline_steer(true);
    let queued = h.person(json!({"op":"send","thread":thread,"text":"Later"}));
    assert_eq!(queued["reply"], "queued", "{queued}");
    h.handle.take_calls();
    let preview = h.preview(&id);
    assert_eq!(preview["working"], 1);
    assert_eq!(preview["threads"], 1);
    assert_eq!(preview["requests"], 0);
    assert_eq!(preview["waits"], 1);
    assert_eq!(preview["schedules"], 1);
    assert_eq!(preview["queued"], 1);
    assert_eq!(h.preview(&id), preview);
    assert!(h.handle.take_calls().is_empty());
    assert_eq!(preview["wait_names"], json!(["Summarize the news. · News"]));
    assert_eq!(
        preview["schedule_names"],
        json!(["Check the report. Flag errors. · Hourly"])
    );
    h.person(json!({"op":"rename","thread":thread,"title":"Review route"}));
    assert_eq!(h.confirm_archive(&preview)["code"], "project-error");
    let preview = h.preview(&id);
    assert_eq!(preview["working_titles"], json!(["Review route"]));
    h.ask_on_target();
    let stale = h.confirm_archive(&preview);
    assert_eq!(stale["code"], "project-error", "{stale}");
    assert_eq!(h.listed(&thread)["working"], true);
    assert_eq!(h.listed(&thread)["waiting"], true);
    let preview = h.preview(&id);
    assert_eq!(preview["requests"], 1);
    assert_eq!(preview["request_titles"], json!(["Review the changes"]));
    assert_eq!(h.listed(&thread)["queued"], true);
    assert!(h.person(json!({"op":"waits","thread":thread}))["waits"][0]["held"].is_null());
    let archived = h.confirm_archive(&preview);
    assert_eq!(archived["reply"], "project-archived", "{archived}");
    let restore = json!({"op":"restore-project","project":id,"archive":archived["archive"]});
    assert!(archived["archive"].is_string());
    let projects = h.person(json!({"op":"projects"}));
    assert_eq!(projects["projects"], json!([]));
    assert_eq!(projects["hidden"][0]["archive"], archived["archive"]);
    let saved = h.listed(&thread);
    assert_eq!(saved["archived"], true);
    assert_eq!(saved["working"], false);
    assert_eq!(saved["waiting"], false);
    assert_ne!(saved["queued"], true);
    assert_eq!(h.listed(&other)["working"], true);
    assert_eq!(h.person(json!({"op":"list"}))["threads"].as_array().unwrap().len(), 1);
    for op in [
        json!({"op":"send","thread":thread,"text":"Must wait"}),
        json!({"op":"archive","thread":thread,"archived":false}),
        json!({"op":"finish-thread","thread":thread,"turns":1,"finished":true}),
        json!({"op":"open-project","path":folder}),
        json!({"op":"remove-project","project":id}),
        json!({"op":"restore-project","project":id,"archive":"old"}),
    ] {
        let reply = h.person(op.clone());
        assert!(reply.get("code").is_some(), "{op} {reply}");
    }
    let history = h.person(json!({"op":"resume","thread":thread}));
    assert_eq!(history["turns"][0]["message"], "Private draft");
    let waits = json!({"op":"waits","thread":thread});
    let held = h.person(waits.clone());
    assert_eq!(held["waits"].as_array().unwrap().len(), 2);
    assert_eq!(held["waits"][0]["note"], "Check the report.\nFlag errors.");
    assert_eq!(held["waits"][1]["note"], "Summarize the news.");
    assert!(held["waits"].as_array().unwrap().iter().all(|w| w["held"] == "stop"));
    h.svc.shutdown(&mut h.log).unwrap();
    (h.svc, h.handle, h.log, _) = build_service(&h.dir, full_capabilities(), None);
    h.svc.on_wake(&mut h.log);
    assert_eq!(h.listed(&thread)["archived"], true);
    let transcript = h.person(json!({"op":"transcript","thread":thread}));
    assert_eq!(transcript["reply"], "transcript", "{transcript}");
    assert!(transcript["markdown"].as_str().unwrap().contains("Private draft"));
    assert_eq!(h.listed(&thread)["archived"], true);
    assert_eq!(h.person(restore.clone())["reply"], "project-archived");
    h.svc.on_wake(&mut h.log);
    assert_eq!(h.person(waits), held);
    assert_eq!(h.listed(&thread)["archived"], false);
    assert_eq!(h.listed(&thread)["turns"], 1);
    assert_eq!(h.person(json!({"op":"projects"}))["projects"][0]["id"], id);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "Only draft");
    assert_eq!(h.handle.spawns(), 0);
    assert!(h.handle.take_calls().is_empty());
    let fresh = h.preview(&id);
    assert_eq!(h.confirm_archive(&preview)["code"], "project-error");
    let second = h.confirm_archive(&fresh);
    assert_ne!(second["archive"], archived["archive"]);
    assert_eq!(h.person(restore)["code"], "project-error");
    assert_eq!(h.listed(&thread)["archived"], true);
    h.svc.shutdown(&mut h.log).unwrap();
}

#[test]
fn archiving_one_thread_keeps_its_schedule_on_hold_until_the_person_writes_again() {
    let mut h = History::start();
    h.finish_target();
    let thread = h.target.clone();
    h.db.execute(
        "INSERT INTO waits(id,thread_id,kind,spec,what,repeat,next_at,created_at)
         VALUES ('w-clock',?1,'time','{\"every\":3600,\"note\":\"Check the build log.\"}','Hourly',1,?2,1)",
        rusqlite::params![thread, unix_now() + 3600],
    )
    .unwrap();
    let archive = |archived: bool| json!({"op":"archive","thread":thread,"archived":archived});
    let waits = json!({"op":"waits","thread":thread});
    assert_eq!(h.person(archive(true))["reply"], "archived");
    let held = h.person(waits.clone());
    assert_eq!(held["waits"][0]["held"], "stop", "{held}");
    h.svc.shutdown(&mut h.log).unwrap();
    (h.svc, h.handle, h.log, _) = build_service(&h.dir, full_capabilities(), None);
    h.svc.on_wake(&mut h.log);
    assert_eq!(h.person(archive(false))["reply"], "archived");
    h.svc.on_wake(&mut h.log);
    assert_eq!(h.person(waits.clone()), held);
    assert_eq!(h.handle.spawns(), 0);
    let sent = h.person(json!({"op":"send","thread":thread,"text":"Go on"}));
    assert_eq!(sent["turn"], 2, "{sent}");
    let lifted = h.person(waits);
    assert_eq!(lifted["waits"][0]["what"], "Hourly", "{lifted}");
    assert!(lifted["waits"][0]["held"].is_null(), "{lifted}");
    h.svc.shutdown(&mut h.log).unwrap();
}

#[test]
fn project_archive_rechecks_attached_work_and_leaves_an_independent_side_running() {
    for independent in [false, true] {
        let mut h = History::in_folders("Manual/Pictures", "Manual/Pictures");
        let id = h.project(json!({"op":"open-project","path":h.dir.0.join("Manual")}));
        h.matched("project_choices IS NULL");
        let child = h.caller.clone();
        let parent = h.target.clone();
        h.attach_side(&child, &parent);
        h.db.execute(
            "UPDATE threads SET project_id=NULL,project_state='chosen' WHERE id=?1",
            [&child],
        )
        .unwrap();
        h.finish_target();
        let preview = h.preview(&id);
        assert_eq!(preview["threads"], 1);
        assert_eq!(preview["attached"], 1);
        assert_eq!(preview["working"], 1);
        assert_eq!(
            h.person(json!({"op":"finish-thread","thread":parent,"turns":1,"finished":true}))["code"],
            "working"
        );
        if independent {
            h.db.execute("UPDATE thread_sides SET independent=1 WHERE child=?1", [&child])
                .unwrap();
            assert_eq!(h.confirm_archive(&preview)["code"], "project-error");
        }
        let preview = h.preview(&id);
        assert_eq!(preview["working"], usize::from(!independent));
        assert_eq!(preview["attached"], usize::from(!independent));
        h.handle.take_calls();
        let archived = h.confirm_archive(&preview);
        assert_eq!(archived["reply"], "project-archived", "{archived}");
        assert_eq!(h.listed(&parent)["archived"], true);
        assert_eq!(h.listed(&child)["archived"], false);
        let stopped: bool =
            h.db.query_row("SELECT waits_stopped FROM threads WHERE id=?1", [&child], |r| r.get(0))
                .unwrap();
        assert_eq!(stopped, !independent);
        if independent {
            assert_eq!(h.listed(&child)["working"], true);
        }
        h.svc.shutdown(&mut h.log).unwrap();
    }
}

#[test]
fn an_empty_project_keeps_unique_copy_work_and_cannot_replay_an_old_review() {
    let dir = TempDir::new();
    let root = TempDir::new();
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    let mut send = |input| moves::surface(&mut svc, &mut log, input);
    let project = send(json!({"op":"open-project","path":root.0}))["project"].clone();
    let copy = send(json!({"op":"create-project-copy","project":project,"key":"chapter"}))["copy"].clone();
    let path = PathBuf::from(copy["working"]["path"].as_str().unwrap()).join("only-copy.txt");
    std::fs::write(&path, "Unpublished edits").unwrap();
    let preview = send(json!({"op":"preview-project-archive","project":project,"request":"preview"}));
    assert_eq!(preview["request"], "preview");
    assert_eq!(preview["threads"], 0);
    let archive = json!({"op":"archive-project","project":project,"revision":preview["revision"],"request":"archive"});
    let result = send(archive.clone());
    assert_eq!(result["request"], "archive");
    assert!(result["archive"].is_string(), "{result}");
    assert!(
        send(json!({"op":"create-project-copy","project":project,"key":"blocked"}))
            .get("code")
            .is_some()
    );
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "Unpublished edits");
    let restore = send(json!({"op":"restore-project","project":project,"archive":result["archive"],"request":"undo"}));
    assert_eq!(restore["request"], "undo");
    assert!(restore["archive"].is_null());
    let replay = send(archive);
    assert_eq!(replay["code"], "project-error");
    assert_eq!(replay["request"], "archive");
    let list = send(json!({"op":"project-copies","project":project}));
    assert_eq!(list["copies"][0]["copy"], copy);
    assert_eq!(std::fs::read_to_string(path).unwrap(), "Unpublished edits");
    assert_eq!(handle.spawns(), 0);
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn project_archive_cancels_permissions_and_holds_real_waits_until_a_person_sends_again() {
    let dir = TempDir::new();
    let fulcrum = FakeShareFulcrum::start(&dir.0);
    let (mut svc, handle, mut log, _) = build_service_with_fulcrum(&dir, full_capabilities(), fulcrum.sock.clone());
    let folder = dir.0.join("Drafts");
    std::fs::create_dir(&folder).unwrap();
    let thread = set_wait_between_turns(
        &mut svc,
        &handle,
        &mut log,
        &folder,
        json!({"on":"file_changed","path":"result","repeat":true}),
    );
    let project = moves::surface(&mut svc, &mut log, json!({"op":"open-project","path":folder}))["project"].clone();
    let deadline = std::time::Instant::now() + LIMIT;
    while moves::surface(&mut svc, &mut log, json!({"op":"list"}))["threads"][0]["project"] != project {
        assert!(std::time::Instant::now() < deadline);
        svc.on_wake(&mut log);
        std::thread::sleep(Duration::from_millis(1));
    }
    fulcrum.grant(&thread, "allowance");
    fulcrum.grant("t-elsewhere", "allowance");
    handle.take_calls();
    let preview = moves::surface(
        &mut svc,
        &mut log,
        json!({"op":"preview-project-archive","project":project}),
    );
    assert_eq!(preview["waits"], 1, "{preview}");
    assert!(fulcrum.revoked_threads().is_empty());
    let archived = moves::surface(
        &mut svc,
        &mut log,
        json!({"op":"archive-project","project":project,"revision":preview["revision"]}),
    );
    assert_eq!(fulcrum.revoked_threads(), std::slice::from_ref(&thread));
    assert!(
        !handle
            .take_calls()
            .iter()
            .any(|call| matches!(call, RecordedCall::SendPrompt { .. }))
    );
    let restore = moves::surface(
        &mut svc,
        &mut log,
        json!({"op":"restore-project","project":project,"archive":archived["archive"]}),
    );
    assert_eq!(restore["reply"], "project-archived");
    std::fs::write(folder.join("result"), "Ready").unwrap();
    svc.frames_on_wait_fds_ready();
    svc.on_wake(&mut log);
    let waits = json!({"op":"waits","thread":thread});
    let held = moves::surface(&mut svc, &mut log, waits.clone());
    assert_eq!(held["waits"][0]["held"], "stop");
    assert_eq!(held["waits"][0]["turns"], 0);
    let restored_calls = handle.take_calls();
    assert!(restored_calls.is_empty(), "{restored_calls:?}");
    assert!(!fulcrum.state.lock().unwrap().grants.contains_key(&thread));
    assert!(fulcrum.state.lock().unwrap().grants.contains_key("t-elsewhere"));
    let next = moves::surface(
        &mut svc,
        &mut log,
        json!({"op":"send","thread":thread,"text":"Continue"}),
    );
    assert_eq!(next["turn"], 2, "{next}");
    assert!(moves::surface(&mut svc, &mut log, waits)["waits"][0]["held"].is_null());
    assert_eq!(fulcrum.revoked_threads(), std::slice::from_ref(&thread));
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn long_notes_with_the_same_opening_leave_each_schedule_in_the_archive_review() {
    let mut h = History::start();
    let id = h.project(json!({"op":"open-project","path":h.dir.0.join("Manual")}));
    h.matched("project_id IS NOT NULL");
    let note = "Check the last run in backup.log and report any failed uploads in this thread.";
    for (wait, every, what, tail) in [
        ("w-a", 86400, "Every 24 hours", ""),
        ("w-b", 1800, "Every 30 minutes", " Then compare sizes."),
        ("w-c", 1800, "Every 30 minutes", " Then compare dates."),
        ("w-d", 1800, "Every 30 minutes", " Then compare dates."),
    ] {
        h.db.execute(
            "INSERT INTO waits(id,thread_id,kind,spec,what,repeat,next_at,created_at)
             VALUES (?1,?2,'time',?3,?4,1,?5,1)",
            rusqlite::params![
                wait,
                h.target,
                json!({"every":every,"note":format!("{note}{tail}")}).to_string(),
                what,
                unix_now() + every
            ],
        )
        .unwrap();
    }
    let preview = h.preview(&id);
    assert_eq!(preview["schedules"], 4);
    let names = preview["schedule_names"].as_array().unwrap();
    assert_eq!(names.len(), 3, "{names:?}");
    for (name, what) in names
        .iter()
        .zip(["Every 24 hours", "Every 30 minutes", "Every 30 minutes"])
    {
        let name = name.as_str().unwrap();
        assert!(name.contains("Check the last run") && name.contains(what), "{name}");
        assert!(name.chars().count() <= 61);
    }
    assert_ne!(names[1], names[2]);
    h.svc.shutdown(&mut h.log).unwrap();
}

#[test]
fn archive_reviews_count_all_waits_and_recheck_even_the_names_outside_the_summary() {
    let mut h = History::start();
    let id = h.project(json!({"op":"open-project","path":h.dir.0.join("Manual")}));
    h.matched("project_id IS NOT NULL");
    let long = "編".repeat(61);
    for (index, name) in ["News", "News", "", &long, "Files\nDetails", "More"].iter().enumerate() {
        h.db.execute(
            "INSERT INTO waits(id,thread_id,kind,spec,what,repeat,created_at)
             VALUES (?1,?2,'notification_arrived','{}',?3,1,1)",
            rusqlite::params![format!("w-{index}"), h.target, name],
        )
        .unwrap();
    }
    let preview = h.preview(&id);
    assert_eq!(preview["waits"], 6);
    assert_eq!(
        preview["wait_names"],
        json!(["News", format!("{}…", "編".repeat(60)), "Files"])
    );
    h.db.execute("UPDATE waits SET what='Other' WHERE id='w-5'", [])
        .unwrap();
    let next = h.preview(&id);
    assert_eq!(preview["wait_names"], next["wait_names"]);
    assert_eq!(h.confirm_archive(&preview)["code"], "project-error");
    assert_eq!(h.confirm_archive(&next)["reply"], "project-archived");
    h.svc.shutdown(&mut h.log).unwrap();
}

#[test]
fn a_wait_replaced_by_another_wait_with_the_same_count_needs_a_new_preview() {
    let mut h = History::start();
    let id = h.project(json!({"op":"open-project","path":h.dir.0.join("Manual")}));
    h.matched("project_id IS NOT NULL");
    h.db.execute(
        "INSERT INTO waits(id,thread_id,kind,spec,what,repeat,next_at,created_at)
         VALUES ('w-first',?1,'time','{\"every\":null,\"note\":\"Read the report.\"}','First',0,?2,1)",
        rusqlite::params![h.target, unix_now() + 3600],
    )
    .unwrap();
    let preview = h.preview(&id);
    h.db.execute("UPDATE waits SET id='w-second',what='Second' WHERE id='w-first'", [])
        .unwrap();
    let fresh = h.preview(&id);
    assert_eq!(fresh["schedules"], preview["schedules"]);
    assert_ne!(fresh["revision"], preview["revision"]);
    assert_eq!(h.confirm_archive(&preview)["code"], "project-error");
    let target = h.target.clone();
    assert_eq!(h.listed(&target)["working"], true);
    assert_eq!(h.confirm_archive(&fresh)["reply"], "project-archived");
    h.svc.shutdown(&mut h.log).unwrap();
}

#[test]
fn project_archive_without_a_wait_preserves_individual_archives_and_rolls_back_failed_stops() {
    let mut h = History::start();
    let id = h.project(json!({"op":"open-project","path":h.dir.0.join("Manual")}));
    h.matched("project_id IS NOT NULL");
    let caller = h.caller.clone();
    let target = h.target.clone();
    h.finish_target();
    assert_eq!(h.person(json!({"op":"archive","thread":target}))["reply"], "archived");
    let preview = h.preview(&id);
    assert_eq!(preview["threads"], 1);
    assert_eq!(preview["schedules"], 0);
    h.db.execute_batch(
        "CREATE TRIGGER fail_archive BEFORE UPDATE OF archived ON threads
         BEGIN SELECT RAISE(ABORT,'full'); END;",
    )
    .unwrap();
    let failed = h.confirm_archive(&preview);
    assert_eq!(failed["code"], "storage-error", "{failed}");
    assert_eq!(h.listed(&caller)["working"], true);
    assert_eq!(h.listed(&caller)["archived"], false);
    assert_eq!(h.person(json!({"op":"projects"}))["projects"][0]["id"], id);
    h.db.execute_batch("DROP TRIGGER fail_archive").unwrap();
    let archived = h.confirm_archive(&preview);
    assert_eq!(archived["reply"], "project-archived", "{archived}");
    assert_eq!(h.person(json!({"op":"list"}))["threads"], json!([]));
    let restored = h.person(json!({"op":"restore-project","project":id,"archive":archived["archive"]}));
    assert_eq!(restored["reply"], "project-archived", "{restored}");
    assert_eq!(h.listed(&target)["archived"], true);
    assert_eq!(h.listed(&caller)["archived"], false);
    assert_eq!(h.listed(&caller)["working"], false);
    h.svc.shutdown(&mut h.log).unwrap();
}
