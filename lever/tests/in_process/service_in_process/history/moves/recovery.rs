use super::*;

impl History {
    fn repair(&mut self, project: &Value, name: &str) -> Value {
        let projects = self.person(json!({"op":"projects"}));
        let saved = projects["projects"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["id"] == *project)
            .unwrap();
        let path = self.dir.0.join(name);
        json!({"op":"recover-project-folder","project":project,"path":path,
            "identity":saved["folder_identities"][path.to_str().unwrap()],
            "action":{"kind":"try-again"}})
    }

    fn change_to(&mut self, name: &str) -> Value {
        let path = self.dir.0.join(name);
        let listing = self.person(json!({"op":"list-dirs","path":path,"exact":true}));
        assert!(listing["identity"].is_string());
        json!({"kind":"change","path":path,"identity":listing["identity"]})
    }
}

#[test]
fn retry_checks_the_original_and_locate_follows_a_rename_without_losing_the_subfolder() {
    let mut h = History::with_caller_in("Book");
    let request = h.move_request();
    h.settle();
    let project = &request["from"]["project"];
    let mut repair = h.repair(project, "Manual");
    let original = h.dir.0.join("Manual");
    let renamed = h.dir.0.join("Renamed");
    let change = h.change_to("Manual");
    fs::rename(&original, &renamed).unwrap();
    for person in [false, true] {
        let outcome = h.svc.handle_thread_request(2, person, &h.caller, &repair, &mut h.log);
        assert_eq!(outcome.reply.unwrap()["code"], "unauthorized");
    }
    let missing = h.person(repair.clone());
    assert_eq!(missing["code"], "project-error");
    assert_eq!(
        missing["message"],
        "The original folder is missing. If it moved, choose Locate folder."
    );
    for action in [json!({"kind":"locate","path":original}), change] {
        let mut disappeared = repair.clone();
        disappeared["action"] = action;
        let chosen = h.person(disappeared);
        assert_eq!(chosen["code"], "project-error");
        assert_eq!(
            chosen["message"],
            "The selected folder is missing. Go back and choose its current location."
        );
    }
    assert!(!original.exists());
    h.assert_at(&request["from"]);
    let history = h.person(json!({"op":"resume","thread":h.target}));
    assert!(history.to_string().contains("Private draft"), "{history}");
    fs::rename(&renamed, &original).unwrap();
    assert_eq!(&h.project(repair.clone()), project);
    assert!(
        !h.handle
            .take_calls()
            .iter()
            .any(|call| matches!(call, RecordedCall::DetachSession { .. }))
    );
    fs::rename(&original, &renamed).unwrap();
    fs::create_dir(&original).unwrap();
    let replaced = h.person(repair.clone());
    assert_eq!(replaced["code"], "project-error");
    assert!(replaced["message"].as_str().unwrap().contains("replaced or redirected"));
    repair["action"] = json!({"kind":"locate","path":original});
    assert_eq!(h.person(repair.clone())["code"], "project-error");
    repair["action"] = json!({"kind":"locate","path":renamed});
    assert_eq!(&h.project(repair.clone()), project);
    assert_eq!(h.person(repair)["code"], "project-error");
    let restored = h.place(project, "Renamed/Pictures");
    h.assert_at(&restored);
    h.check_hidden();
    let sent = h.person(json!({"op":"send","thread":h.target,"text":"Continue here"}));
    h.initialize_after_move(&sent);
    assert!(h.handle.take_calls().iter().any(|call| matches!(call,
        RecordedCall::EnsureSession { cwd, existing_session_id: None, .. } if cwd == &restored["cwd"]
    )));
    h.svc.shutdown(&mut h.log).unwrap();
}

#[test]
fn changing_a_replacement_rechecks_the_reviewed_identity_and_every_affected_thread() {
    let mut h = History::start();
    let request = h.move_request();
    h.settle();
    let project = &request["from"]["project"];
    let mut repair = h.repair(project, "Manual");
    let original = h.dir.0.join("Manual");
    fs::rename(&original, h.dir.0.join("Unplugged")).unwrap();
    fs::create_dir_all(original.join("Pictures")).unwrap();
    repair["action"] = h.change_to("Manual");
    assert_eq!(h.person(repair.clone())["code"], "project-error");
    h.assert_at(&request["from"]);
    finish_turn(&mut h.svc, &h.handle, &mut h.log, &h.caller, 1);
    fs::rename(&original, h.dir.0.join("Replaced")).unwrap();
    fs::create_dir_all(original.join("Pictures")).unwrap();
    assert_eq!(h.person(repair.clone())["code"], "project-error");
    let send = json!({"op":"send","thread":h.target,"text":"Next"});
    assert_eq!(h.person(send.clone())["code"], "project-error");
    repair["action"] = h.change_to("Manual");
    assert_eq!(&h.project(repair.clone()), project);
    assert_eq!(h.person(repair)["code"], "project-error");
    let count: i64 =
        h.db.query_row(
            "SELECT count(*) FROM threads WHERE needs_handoff AND harness_session_id IS NULL AND project_id=?1",
            [project.as_str().unwrap()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(count, 2);
    h.assert_at(&request["from"]);
    let sent = h.person(send);
    h.initialize_after_move(&sent);
    assert!(h.handle.take_calls().iter().any(|call| matches!(call,
        RecordedCall::EnsureSession { cwd, existing_session_id: None, .. } if cwd == &request["from"]["cwd"]
    )));
    h.svc.shutdown(&mut h.log).unwrap();
}

#[test]
fn recovery_moves_a_parent_and_leaves_its_attached_side_in_the_folder_it_was_given() {
    let mut h = History::start();
    let request = h.move_request();
    h.settle();
    finish_turn(&mut h.svc, &h.handle, &mut h.log, &h.caller, 1);
    let (side, parent) = (h.caller.clone(), h.target.clone());
    h.attach_side(&side, &parent);
    let given = h.cwd_of(&side);
    let project = request["from"]["project"].clone();
    let mut repair = h.repair(&project, "Manual");
    let renamed = h.dir.0.join("Renamed");
    fs::rename(h.dir.0.join("Manual"), &renamed).unwrap();
    repair["action"] = json!({"kind":"locate","path":renamed});
    assert_eq!(h.project(repair), project);
    let restored = h.place(&project, "Renamed/Pictures");
    h.assert_at(&restored);
    assert_eq!(h.cwd_of(&side), given);
    h.svc.shutdown(&mut h.log).unwrap();
}

#[test]
fn undo_cannot_return_to_a_replacement_in_an_additional_folder() {
    undo_after_replacement("Manual/Pictures");
}

#[test]
fn undo_through_a_link_rechecks_the_additional_folder_before_returning() {
    undo_after_replacement("Current");
}

#[test]
fn undo_through_a_link_inside_a_project_rechecks_the_resolved_registration() {
    undo_after_replacement("Manual/Link");
}

fn undo_after_replacement(cwd: &str) {
    let mut h = History::in_folders("Book", cwd);
    let mut request = h.move_request();
    h.settle();
    let project = request["from"]["project"].clone();
    let original = h.dir.0.join("Manual/Pictures");
    h.project(json!({"op":"add-project-folder","project":project,"path":original}));
    h.matched("project_id IS NOT NULL");
    request["from"] = h.place(&project, cwd);
    h.project(request.clone());
    h.project(reversed(&request));
    h.assert_at(&request["from"]);
    h.project(request.clone());
    let mut repair = h.repair(&project, "Manual/Pictures");
    fs::rename(&original, h.dir.0.join("Original pictures")).unwrap();
    fs::create_dir(&original).unwrap();
    repair["action"] = h.change_to("Manual/Pictures");
    h.project(repair);
    let refused = h.person(reversed(&request));
    assert_eq!(refused["code"], "project-error", "{refused}");
    h.assert_at(&request["to"]);
    h.svc.shutdown(&mut h.log).unwrap();
}

#[test]
fn a_shared_rename_requires_every_owner_and_preserves_their_distinct_histories() {
    let mut h = History::in_folders("Manual", "Manual/Pictures");
    let request = h.move_request();
    let first = &request["from"]["project"];
    let second = &request["to"]["project"];
    let old = h.dir.0.join("Manual");
    assert_eq!(
        &h.project(json!({"op":"add-project-folder","project":second,"path":old})),
        second
    );
    h.matched("project_choices IS NOT NULL");
    h.project(json!({"op":"choose-project","thread":h.caller,"project":second}));
    h.project(json!({"op":"choose-project","thread":h.target,"project":first}));
    h.check_hidden();
    h.settle();
    finish_turn(&mut h.svc, &h.handle, &mut h.log, &h.caller, 1);
    let mut repair = h.repair(first, "Manual");
    let new = h.dir.0.join("Renamed");
    fs::rename(&old, &new).unwrap();
    repair["action"] = json!({"kind":"locate","path":new});
    assert_eq!(h.person(repair.clone())["code"], "project-error");
    repair["shared"] = json!([second]);
    h.db.execute_batch(
        "CREATE TRIGGER interrupt BEFORE UPDATE OF cwd ON threads
         BEGIN SELECT RAISE(ABORT,'interrupted'); END;",
    )
    .unwrap();
    assert_eq!(h.person(repair.clone())["code"], "project-error");
    h.db.execute_batch("DROP TRIGGER interrupt;").unwrap();
    assert_eq!(h.repair(first, "Manual")["identity"], repair["identity"]);
    assert_eq!(h.repair(second, "Manual")["identity"], repair["identity"]);
    assert_eq!(&h.project(repair), first);
    let list = h.person(json!({"op":"list"}));
    for (thread, project, cwd) in [
        (&h.caller, second, new.clone()),
        (&h.target, first, new.join("Pictures")),
    ] {
        let row = list["threads"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["thread"] == *thread)
            .unwrap();
        assert_eq!(&row["project"], project);
        assert_eq!(row["cwd"], json!(cwd));
        assert!(row["project_choices"].is_null());
    }
    assert_eq!(
        h.repair(first, "Renamed")["identity"],
        h.repair(second, "Renamed")["identity"]
    );
    assert_eq!(h.place(second, "Book"), request["to"]);
    h.svc.shutdown(&mut h.log).unwrap();
}

#[test]
fn a_renamed_folder_recovers_a_thread_opened_through_a_broken_alias() {
    let mut h = History::start();
    let request = h.move_request();
    let first = &request["from"]["project"];
    let mut repair = h.repair(first, "Manual");
    h.settle();
    let renamed = h.dir.0.join("Renamed");
    fs::rename(h.dir.0.join("Manual"), &renamed).unwrap();
    repair["action"] = json!({"kind":"locate","path":renamed});
    let busy = h.person(repair.clone());
    assert_eq!(busy["code"], "project-error", "{busy}");
    finish_turn(&mut h.svc, &h.handle, &mut h.log, &h.caller, 1);
    h.project(repair);
    let list = h.person(json!({"op":"list"}));
    for row in list["threads"].as_array().unwrap() {
        assert_eq!(row["cwd"], json!(renamed.join("Pictures")), "{row}");
        assert_eq!(&row["project"], first);
    }
    assert_eq!(
        fs::read_link(h.dir.0.join("Current")).unwrap(),
        h.dir.0.join("Manual/Pictures")
    );
    let sent = h.person(json!({"op":"send","thread":h.caller,"text":"Continue"}));
    h.initialize_after_move(&sent);
    assert!(h.handle.take_calls().iter().any(|call| matches!(call,
        RecordedCall::EnsureSession { cwd, existing_session_id: None, .. } if std::path::Path::new(cwd) == renamed.join("Pictures")
    )));
    h.svc.shutdown(&mut h.log).unwrap();
}

#[test]
fn recovery_rechecks_working_paths_that_changed_while_locating_a_folder() {
    let mut h = History::with_caller_in("Book");
    let request = h.move_request();
    let first = &request["from"]["project"];
    let mut repair = h.repair(first, "Manual");
    h.settle();
    let renamed = h.dir.0.join("Renamed");
    fs::rename(h.dir.0.join("Manual"), &renamed).unwrap();
    repair["action"] = json!({"kind":"locate","path":renamed});
    let pending = h.svc.handle_request(4, true, false, &repair, &mut h.log);
    assert!(pending.reply.is_none());
    let current = h.dir.0.join("Current");
    h.db.execute(
        "UPDATE threads SET cwd=?1 WHERE id=?2",
        [current.to_str().unwrap(), &h.target],
    )
    .unwrap();
    let refused = project_reply(&mut h.svc, &mut h.log, 4);
    assert_eq!(refused["code"], "project-error", "{refused}");
    assert_eq!(h.repair(first, "Manual")["identity"], repair["identity"]);
    h.assert_at(&json!({"project":first,"cwd":current}));
    h.project(repair);
    h.assert_at(&json!({"project":first,"cwd":renamed.join("Pictures")}));
    h.svc.shutdown(&mut h.log).unwrap();
}

#[test]
fn a_change_keeps_a_separately_registered_subfolder_and_refuses_a_replaced_enclosing_folder() {
    let mut h = History::in_folders("Manual", "Manual/Pictures");
    let request = h.move_request();
    let first = &request["from"]["project"];
    let old = h.dir.0.join("Manual");
    h.project(json!({"op":"add-project-folder","project":first,"path":old.join("Pictures")}));
    h.matched("project_id IS NOT NULL");
    finish_turn(&mut h.svc, &h.handle, &mut h.log, &h.caller, 1);
    let mut repair = h.repair(first, "Manual");
    let parent = h.dir.0.join("Book");
    fs::rename(&parent, h.dir.0.join("Original")).unwrap();
    fs::create_dir_all(parent.join("inside")).unwrap();
    repair["action"] = h.change_to("Book/inside");
    assert_eq!(h.person(repair.clone())["code"], "project-error");
    fs::create_dir(h.dir.0.join("Elsewhere")).unwrap();
    repair["action"] = h.change_to("Elsewhere");
    assert_eq!(&h.project(repair), first);
    h.assert_at(&request["from"]);
    let session: Option<String> =
        h.db.query_row("SELECT harness_session_id FROM threads WHERE id=?1", [&h.target], |r| {
            r.get(0)
        })
        .unwrap();
    assert!(session.is_some());
    h.svc.shutdown(&mut h.log).unwrap();
}

#[test]
fn locating_a_folder_preserves_an_unopened_archived_session_only_until_history_import() {
    let mut h = History::with_caller_in("Book");
    let request = h.move_request();
    h.settle();
    let project = &request["from"]["project"];
    let mut repair = h.repair(project, "Manual");
    let original = h.dir.0.join("Manual");
    let renamed = h.dir.0.join("Renamed");
    Store::open(&h.dir.0.join("lever.db"), unix_now())
        .unwrap()
        .create_discovered_thread(
            "external",
            "Terminal",
            original.to_str().unwrap(),
            "fake",
            "Fake",
            "external-session",
            "ask-first",
            1,
            1,
        )
        .unwrap();
    h.db.execute(
        "UPDATE threads SET project_id=?1,project_state='matched',archived=1 WHERE id='external'",
        [project.as_str().unwrap()],
    )
    .unwrap();
    fs::rename(&original, &renamed).unwrap();
    repair["action"] = json!({"kind":"locate","path":renamed});
    assert_eq!(&h.project(repair), project);
    h.assert_at(&json!({"project":project,"cwd":renamed.join("Pictures")}));
    h.svc.shutdown(&mut h.log).unwrap();
    let (mut svc, handle, mut log, _) = build_service(&h.dir, full_capabilities(), None);
    let pending = svc.handle_request(4, true, false, &json!({"op":"resume","thread":"external"}), &mut log);
    assert!(pending.reply.is_none(), "{:?}", pending.reply);
    drive_harness_start(&mut svc, &mut log, "external");
    handle.push_event(HarnessEvent::Initialized);
    svc.on_harness_readable(&mut log);
    assert!(handle.take_calls().contains(&RecordedCall::LoadSessionHistory {
        thread_id: "external".into(),
        session_id: "external-session".into(),
        cwd: renamed.to_str().unwrap().into(),
    }));
    handle.push_event(HarnessEvent::HistoryLoaded {
        thread_id: "external".into(),
        history: SessionHistory {
            turns: vec![ImportedTurn {
                reference: None,
                in_progress: false,
                message: "An earlier conversation".into(),
                answer: "Original notes".into(),
                acts: Vec::new(),
                notes: Vec::new(),
                subagents: Vec::new(),
                origin: None,
            }],
            ..Default::default()
        },
        catalog: None,
    });
    let effects = svc.on_harness_readable(&mut log);
    let resumed = &effects.replies.iter().find(|reply| reply.peer_id == 4).unwrap().message;
    assert_eq!(resumed["turns"][0]["answer"], "Original notes");
    let retired: bool = h.db.query_row(
        "SELECT archived AND NOT needs_history AND needs_handoff AND handoff_kind='project'
            AND harness_session_id IS NULL AND access_session_id IS NULL
            AND EXISTS (SELECT 1 FROM ignored_sessions WHERE thread_id='external' AND harness_session_id='external-session')
         FROM threads WHERE id='external'",[],|row|row.get(0)).unwrap();
    assert!(retired);
    assert!(
        handle
            .take_calls()
            .iter()
            .any(|c| matches!(c, RecordedCall::DetachSession { thread_id, .. } if thread_id=="external"))
    );
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn changing_a_folder_keeps_a_pending_harness_choice_and_retires_the_old_session() {
    let mut h = History::with_caller_in("Book");
    let request = h.move_request();
    h.settle();
    let project = &request["from"]["project"];
    let mut repair = h.repair(project, "Manual");
    h.db.execute(
        "UPDATE threads SET harness_instance='other',harness_name='Other',
        pre_move_harness_name='Fake',pre_move_mode='ask-first' WHERE id=?1",
        [&h.target],
    )
    .unwrap();
    assert_eq!(h.person(request.clone())["code"], "project-error");
    fs::rename(h.dir.0.join("Manual"), h.dir.0.join("Unplugged")).unwrap();
    fs::create_dir_all(h.dir.0.join("Replacement/Pictures")).unwrap();
    repair["action"] = h.change_to("Replacement");
    assert_eq!(&h.project(repair), project);
    let ready: bool =
        h.db.query_row(
            "SELECT harness_instance='other' AND session_instance='fake' AND pre_move_harness_name='Fake'
            AND needs_handoff AND handoff_kind='project' AND harness_session_id IS NULL AND access_session_id IS NULL
        FROM threads WHERE id=?1",
            [&h.target],
            |row| row.get(0),
        )
        .unwrap();
    assert!(ready);
    h.assert_at(&json!({"project":project,"cwd":h.dir.0.join("Replacement/Pictures")}));
    h.svc.shutdown(&mut h.log).unwrap();
}

impl History {
    fn locate_renamed_manual(&mut self) -> (Value, PathBuf) {
        let request = self.move_request();
        self.settle();
        finish_turn(&mut self.svc, &self.handle, &mut self.log, &self.caller, 1);
        let project = request["from"]["project"].clone();
        let mut repair = self.repair(&project, "Manual");
        let renamed = self.dir.0.join("Renamed");
        fs::rename(self.dir.0.join("Manual"), &renamed).unwrap();
        repair["action"] = json!({"kind":"locate","path":renamed});
        (repair, renamed.join("Pictures"))
    }

    fn saved_cwd(&self, thread: &str) -> String {
        self.db
            .query_row("SELECT cwd FROM threads WHERE id=?1", [thread], |row| row.get(0))
            .unwrap()
    }
}

#[test]
fn recovery_keeps_a_pending_harness_change_on_an_archived_thread() {
    let mut h = History::start();
    let (repair, recovered) = h.locate_renamed_manual();
    h.db.execute(
        "UPDATE threads SET archived=1,harness_instance='other',harness_name='Other',
         pre_move_harness_name='Fake',pre_move_mode='ask-first',pending_task_move=1 WHERE id=?1",
        [&h.target],
    )
    .unwrap();
    let saved = h.person(repair);
    assert_eq!(saved["reply"], "project-saved", "{saved}");
    assert_eq!(h.saved_cwd(&h.target), recovered.to_str().unwrap());
    let pending: bool =
        h.db.query_row(
            "SELECT archived AND pending_task_move AND harness_instance='other' AND session_instance='fake'
             AND pre_move_harness_name='Fake' FROM threads WHERE id=?1",
            [&h.target],
            |row| row.get(0),
        )
        .unwrap();
    assert!(pending);
    h.svc.shutdown(&mut h.log).unwrap();
}

#[test]
fn recovery_holds_finished_task_results_instead_of_returning_them_to_the_new_folder() {
    let mut h = History::start();
    let (repair, recovered) = h.locate_renamed_manual();
    let original = h.saved_cwd(&h.target);
    h.db.execute(
        "INSERT INTO task_groups (id,folder_id,parent_thread,parent_turn,caller_key,request_hash,delivery,created_at)
         VALUES ('finished','folder',?1,1,'key','hash','collecting',10)",
        [&h.target],
    )
    .unwrap();
    h.db.execute(
        "INSERT INTO tasks (id,effort,at,seq,person_chose,group_id,position,instance,model,cwd,access,limited_to,state,created_at,ended_at)
         VALUES ('answer','high',0,1,0,'finished',0,'fake','m',?1,'read-only','commands','done',10,11)",
        [&original],
    )
    .unwrap();
    let collecting = h.person(repair.clone());
    assert_eq!(collecting["code"], "project-error", "{collecting}");
    assert_eq!(h.saved_cwd(&h.target), original);
    h.db.execute_batch("UPDATE task_groups SET delivery='ready' WHERE id='finished';")
        .unwrap();
    let saved = h.person(repair);
    assert_eq!(saved["reply"], "project-saved", "{saved}");
    assert_eq!(h.saved_cwd(&h.target), recovered.to_str().unwrap());
    for _ in 0..3 {
        h.svc.on_wake(&mut h.log);
    }
    let kept: (String, String, Option<i64>) =
        h.db.query_row(
            "SELECT g.delivery,t.cwd,g.return_turn FROM task_groups g JOIN tasks t ON t.group_id=g.id
             WHERE g.id='finished'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    assert_eq!(kept, ("held".into(), original, None));
    h.assert_at(&json!({"project":saved["project"],"cwd":recovered}));
    h.svc.shutdown(&mut h.log).unwrap();
}

#[test]
fn recovering_a_shared_folder_reviews_removed_owners_and_restores_only_the_selected_project() {
    let mut h = History::with_caller_in("Book");
    let request = h.move_request();
    h.settle();
    finish_turn(&mut h.svc, &h.handle, &mut h.log, &h.caller, 1);
    let primary = &request["from"]["project"];
    let other = &request["to"]["project"];
    let old = h.dir.0.join("Manual");
    h.project(json!({"op":"add-project-folder","project":other,"path":old}));
    let mut repair = h.repair(other, "Manual");
    assert_eq!(
        h.person(json!({"op":"remove-project","project":primary}))["reply"],
        "ok"
    );
    let new = h.dir.0.join("Renamed");
    fs::rename(&old, &new).unwrap();
    repair["action"] = json!({"kind":"locate","path":new});
    assert_eq!(h.person(repair.clone())["code"], "project-error");
    let list = h.person(json!({"op":"projects"}));
    assert_eq!(&list["hidden"][0]["id"], primary);
    repair["shared"] = json!([primary]);
    assert_eq!(&h.project(repair), other);
    let list = h.person(json!({"op":"projects"}));
    assert_eq!(&list["hidden"][0]["id"], primary);
    assert_eq!(list["hidden"][0]["primary"], json!(new));
    let identity = &list["hidden"][0]["folder_identities"][new.to_str().unwrap()];
    let restore = json!({"op":"recover-project-folder","project":primary,"path":new,"identity":identity,
        "shared":[other],"action":{"kind":"try-again"}});
    assert_eq!(&h.project(restore), primary);
    assert_eq!(
        h.person(json!({"op":"projects"}))["projects"].as_array().unwrap().len(),
        2
    );
}

#[test]
fn a_removed_registration_can_be_located_or_explicitly_replaced() {
    for replace in [false, true] {
        let mut h = History::with_caller_in("Book");
        let request = h.move_request();
        h.settle();
        let id = &request["from"]["project"];
        let old = h.dir.0.join("Manual");
        let new = h.dir.0.join("Renamed");
        assert_eq!(h.person(json!({"op":"remove-project","project":id}))["reply"], "ok");
        fs::rename(&old, &new).unwrap();
        let list = h.person(json!({"op":"projects"}));
        let saved = &list["hidden"][0];
        assert_eq!(&saved["id"], id);
        let identity = &saved["folder_identities"][old.to_str().unwrap()];
        let mut repair = json!({"op":"recover-project-folder","project":id,"path":old,"identity":identity,
            "action":{"kind":"try-again"}});
        if replace {
            fs::create_dir_all(old.join("Pictures")).unwrap();
            assert_eq!(h.person(repair.clone())["code"], "project-error");
            repair["action"] = h.change_to("Manual");
        } else {
            repair["action"] = json!({"kind":"locate","path":new});
        }
        assert_eq!(&h.project(repair), id);
        let restored = h.place(id, if replace { "Manual/Pictures" } else { "Renamed/Pictures" });
        h.assert_at(&restored);
    }
}
