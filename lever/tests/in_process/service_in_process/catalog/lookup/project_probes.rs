use super::*;
use crowbar_lever::service::HarnessKey;

fn restore_project(dir: &TempDir, book: &TempDir) {
    std::fs::remove_dir(&book.0).unwrap();
    std::fs::rename(dir.0.join("Original"), &book.0).unwrap();
}

fn project_probes(handle: &FakeHarnessHandle) -> Vec<RecordedCall> {
    handle
        .take_calls()
        .into_iter()
        .filter(|c| matches!(c, RecordedCall::ProbeModels { .. } | RecordedCall::ProbeEfforts { .. }))
        .collect()
}

fn initialize_probe(svc: &mut Service, handle: &FakeHarnessHandle, log: &mut Log, idle: usize) {
    handle.push_event(HarnessEvent::Initialized);
    assert!(svc.on_harness_readable(log).replies.is_empty());
    finish_checks(svc, log, idle);
    assert_eq!(project_probes(handle).len(), 1);
}

fn project_result_event(book: &TempDir, efforts: bool, value: &str) -> HarnessEvent {
    let cwd = book.0.to_str().unwrap();
    if efforts {
        HarnessEvent::EffortsProbed {
            target: EffortTarget::new(cwd, "org/neon-8"),
            result: Ok(levels(value)),
        }
    } else {
        HarnessEvent::ModelsProbed {
            cwd: cwd.into(),
            result: Ok(ModelCatalog {
                modes: vec!["ask-first".into(), "plan".into()],
                forbidden: Vec::new(),
                access_source: None,
                requires_mode: false,
                ..one_model_catalog(value)
            }),
        }
    }
}

fn replace_parent(book: &TempDir) {
    let parent = book.0.parent().unwrap();
    let original = parent.with_file_name("Original");
    std::fs::rename(parent, &original).unwrap();
    std::fs::create_dir(parent).unwrap();
    std::fs::rename(original.join(book.0.file_name().unwrap()), &book.0).unwrap();
}

fn assert_send_matches_launch(
    svc: &mut Service,
    handle: &FakeHarnessHandle,
    log: &mut Log,
    sent: &Value,
    launch: &Value,
) {
    assert_eq!(sent["reply"], "sent", "{sent}");
    let thread = sent["thread"].as_str().unwrap();
    let list = svc
        .handle_request(5, true, false, &json!({"op":"list"}), log)
        .reply
        .unwrap();
    let row = list["threads"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["thread"] == thread)
        .unwrap();
    assert_eq!(row["project"], launch["project_id"]);
    for field in ["cwd", "instance", "effort", "mode"] {
        assert_eq!(row[field], launch[field], "{field} in {row} and {launch}");
    }
    drive_init_and_session(svc, handle, log, thread, "notes", "ask-first");
    let chosen = handle.take_calls().into_iter().find_map(|call| match call {
        RecordedCall::SetSessionModel { thread_id, model, .. } if thread_id == thread => Some(model),
        _ => None,
    });
    assert_eq!(chosen.as_deref(), launch["model"].as_str());
}

#[test]
fn checking_models_distinguishes_a_missing_project_from_another_folder_at_its_path() {
    let dir = TempDir::new();
    let book = TempDir::new();
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    register(&mut svc, &mut log, &book);
    let query = json!({"op":"models","cwd":book.0,"instance":"fake"});
    let saved = dir.0.join("Original");
    std::fs::rename(&book.0, &saved).unwrap();
    for (replacement, expected) in [
        (
            false,
            "The project folder is missing. Restore it or choose Recover folder.",
        ),
        (
            true,
            "The project folder was replaced or redirected. Choose Recover folder to review it.",
        ),
    ] {
        if replacement {
            std::fs::create_dir(&book.0).unwrap();
        }
        let reply = svc
            .handle_request(2, true, false, &query, &mut log)
            .reply
            .unwrap_or_else(|| project_reply(&mut svc, &mut log, 2));
        assert_eq!(reply["code"], "project-error", "{reply}");
        assert_eq!(reply["message"], expected);
        assert_eq!(book.0.exists(), replacement);
        assert_eq!(handle.spawns(), 0);
    }
}

#[test]
fn a_first_launch_and_send_agree_on_effort_in_an_additional_project_folder() {
    for (preferred, explicit, expected) in [
        (None, None, Ok(None)),
        (Some("high"), None, Err("invalid-effort")),
        (None, Some("high"), Err("invalid-effort")),
        (Some("high"), Some("low"), Ok(Some("low"))),
    ] {
        let dir = TempDir::new();
        let book = TempDir::new();
        let notes = TempDir::new();
        let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
        let project = register(&mut svc, &mut log, &book);
        let add = json!({"op":"add-project-folder","project":project,"path":notes.0});
        assert!(svc.handle_request(1, true, false, &add, &mut log).reply.is_none());
        assert_eq!(project_reply(&mut svc, &mut log, 1)["reply"], "project-saved");
        let root = book.0.to_str().unwrap();
        read_catalog(&mut svc, &handle, &mut log, root, "org/neon-8", "high");
        handle.take_calls();
        let settings = json!({"instance":"fake","model":"org/neon-8","effort":"high","mode":"full-access"});
        let update = json!({"op":"set-new-thread","new_thread":settings});
        let result = svc.handle_request(1, true, false, &update, &mut log).reply.unwrap();
        assert_eq!(result["reply"], "new-thread", "{result}");
        let start = json!({"instance":"fake","model":"org/neon-8","effort":preferred,"mode":"ask-first"});
        let save = json!({"op":"set-project-start","project":project,"expected":{},"start":start});
        assert!(svc.handle_request(1, true, false, &save, &mut log).reply.is_none());
        let saved = project_reply(&mut svc, &mut log, 1);
        assert_eq!(saved["reply"], "project-saved", "{saved}");
        let idle = svc.wait_poll_fds().len();
        let mut launch = json!({"op":"launch-thread","cwd":notes.0});
        if let Some(level) = explicit {
            launch["effort"] = json!(level);
        }
        assert!(svc.handle_request(2, true, false, &launch, &mut log).reply.is_none());
        finish_checks(&mut svc, &mut log, idle);
        let probes = project_probes(&handle);
        assert!(
            matches!(probes.as_slice(), [RecordedCall::ProbeModels { cwd }] if cwd == notes.0.to_str().unwrap()),
            "{probes:?}"
        );
        handle.push_event(HarnessEvent::ModelsProbed {
            cwd: notes.0.to_str().unwrap().into(),
            result: Ok(neon()),
        });
        assert!(svc.on_harness_readable(&mut log).replies.is_empty());
        wait_for_effort(&mut svc, &handle, &mut log, &notes);
        handle.push_event(project_result_event(&notes, true, "low"));
        let result = &project_replies(&mut svc, &mut log, 1)[0].message;
        let send = json!({"op":"send","cwd":notes.0,"expected_start":start,
            "text":"Check the notes","effort":explicit});
        assert!(svc.handle_request(4, true, false, &send, &mut log).reply.is_none());
        let sent = project_reply(&mut svc, &mut log, 4);
        match expected {
            Ok(effort) => {
                assert_eq!(result["reply"], "thread-launched", "{result}");
                assert_eq!(result["project_id"], project);
                assert_eq!(result["cwd"], json!(notes.0));
                assert_eq!(result["model"], "org/neon-8");
                assert_eq!(result["mode"], "ask-first");
                assert_eq!(result["effort"], json!(effort));
                assert_send_matches_launch(&mut svc, &handle, &mut log, &sent, result);
            }
            Err(code) => {
                assert_eq!(result["code"], code, "{result}");
                assert_eq!(sent["code"], code, "{sent}");
            }
        }
        let launch = json!({"op":"launch-thread","project":project});
        assert!(svc.handle_request(3, true, false, &launch, &mut log).reply.is_none());
        let primary = project_reply(&mut svc, &mut log, 3);
        assert_eq!(primary["cwd"], json!(book.0), "{primary}");
        assert_eq!(primary["effort"], "high");
    }
}

#[test]
fn a_launch_reuses_saved_models_and_efforts_only_with_the_same_folder_and_ancestors() {
    let dir = TempDir::new();
    let book = TempDir(dir.0.join("Shelf/Book"));
    std::fs::create_dir_all(&book.0).unwrap();
    {
        let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
        register(&mut svc, &mut log, &book);
        read_catalog(&mut svc, &handle, &mut log, book.0.to_str().unwrap(), "first", "high");
    }
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    let launch = json!({"op":"launch-thread","cwd":book.0,"instance":"fake","effort":"high"});
    assert!(svc.handle_request(5, true, false, &launch, &mut log).reply.is_none());
    let first = project_reply(&mut svc, &mut log, 5);
    assert_eq!(first["model"], "first", "{first}");
    assert_eq!(first["effort"], "high");
    assert_eq!(handle.spawns(), 0);
    replace_parent(&book);
    let idle = svc.wait_poll_fds().len();
    assert!(svc.handle_request(5, true, false, &launch, &mut log).reply.is_none());
    finish_checks(&mut svc, &mut log, idle);
    initialize_probe(&mut svc, &handle, &mut log, idle);
    let mut updated = one_model_catalog("second");
    updated.modes.push("ask-first".into());
    updated.efforts.insert("second".into(), levels("high"));
    handle.push_event(HarnessEvent::ModelsProbed {
        cwd: book.0.to_str().unwrap().into(),
        result: Ok(updated),
    });
    let fresh = &project_replies(&mut svc, &mut log, 1)[0].message;
    assert_eq!(fresh["model"], "second", "{fresh}");
    assert_eq!(fresh["effort"], "high");
    assert_eq!(handle.spawns(), 1);
}

#[test]
fn stop_reaches_a_reserved_thread_while_its_next_setup_command_is_being_checked() {
    assert!(
        (0..50).any(|_| stopped_between_setup_commands()),
        "the second command always started before Stop"
    );
}

/// Stops a launch after its first setup command. False when Lever finished
/// checking the second command in the same wake and had already started it.
fn stopped_between_setup_commands() -> bool {
    use crowbar_lever::channel::PeerProcess;
    use std::fs;

    let dir = TempDir::new();
    let book = TempDir::new();
    let (mut svc, handle, mut log, db) = build_service(&dir, full_capabilities(), None);
    let project = register(&mut svc, &mut log, &book);
    let ask = |svc: &mut Service, log: &mut Log, request: Value| {
        let pid = std::process::id();
        let person = PeerProcess {
            pid,
            start_time: crowbar_lever::sys::start_time(pid),
        };
        svc.handle_request_from(2, true, false, Some(person), &request, log)
            .reply
            .unwrap_or_else(|| project_reply(svc, log, 2))
    };
    let saved = ask(
        &mut svc,
        &mut log,
        json!({"op":"create-project-copy","project":project,"key":"prepare"}),
    );
    assert_eq!(saved["reply"], "project-copy", "{saved}");
    let copy = &saved["copy"];
    let path = copy["working"]["path"].as_str().unwrap();
    let scripts = json!([
        {"id":"first","name":"First","command":"printf first > order","run_on_copy_create":true},
        {"id":"second","name":"Second","command":"printf second >> order","run_on_copy_create":true}
    ]);
    let updated = ask(
        &mut svc,
        &mut log,
        json!({"op":"update-project","project":project,"scripts":scripts}),
    );
    assert_eq!(updated["reply"], "project-updated", "{updated}");
    let grants = scripts
        .as_array()
        .unwrap()
        .iter()
        .map(|script| json!({"script_id":script["id"],"command":script["command"],"copy_path":path}))
        .collect::<Vec<_>>();
    let approved = ask(
        &mut svc,
        &mut log,
        json!({"op":"update-project","project":project,
        "expected_revision":updated["revision"],"trusted_setup":grants}),
    );
    assert_eq!(approved["reply"], "project-updated", "{approved}");
    let thread = "t-reserved";
    let db = rusqlite::Connection::open(db).unwrap();
    db.execute(
        "UPDATE project_copies SET setup=?1 WHERE id=?2",
        [
            json!({"review":thread}).to_string(),
            copy["id"].as_str().unwrap().to_string(),
        ],
    )
    .unwrap();
    let groups = dir.0.join("groups");
    let parent = groups.join("threads/.projects").join(project.as_str().unwrap());
    fs::create_dir_all(&parent).unwrap();
    fs::write(parent.join("cgroup.procs"), "").unwrap();
    fs::write(parent.join("cgroup.events"), "populated 0\n").unwrap();
    let owner = parent.join(thread);
    let action = owner.join("project-action");
    fs::create_dir_all(&action).unwrap();
    fs::write(groups.join("cgroup.procs"), "").unwrap();
    for group in [&owner, &action] {
        fs::write(group.join("cgroup.procs"), "").unwrap();
        fs::write(group.join("cgroup.events"), "populated 0\n").unwrap();
        fs::write(group.join("cgroup.kill"), "").unwrap();
    }
    svc.set_cgroup_root_for_test(groups, &mut log);
    read_catalog(&mut svc, &handle, &mut log, path, "org/neon-8", "high");
    let idle = svc.wait_poll_fds().len();
    let start = json!({"op":"launch-thread","project":project,"instance":"fake","mode":"ask-first",
        "message":"Begin","request_id":"once","workspace":{"type":"existing_copy","id":copy["id"]}});
    assert!(svc.handle_request(3, true, false, &start, &mut log).reply.is_none());
    let deadline = Instant::now() + LIMIT;
    loop {
        let effects = svc.on_wake(&mut log);
        if let Some(reply) = effects.replies.first() {
            panic!("unexpected launch reply: {}", reply.message);
        }
        let ran = |id: &str| {
            effects
                .broadcasts
                .iter()
                .filter(|event| event.message["event"] == "project-script" && event.message["script_id"] == id)
                .map(|event| event.message["status"].clone())
                .collect::<Vec<_>>()
        };
        if ran("first").contains(&json!("succeeded")) {
            if !ran("second").is_empty() {
                svc.shutdown(&mut log).unwrap();
                return false;
            }
            break;
        }
        assert!(Instant::now() < deadline, "first command did not finish");
        std::thread::sleep(Duration::from_millis(1));
    }
    let stopped = ask(&mut svc, &mut log, json!({"op":"stop","thread":thread}));
    assert_eq!(stopped["reply"], "ok", "{stopped}");
    let replies = svc.take_peer_replies();
    assert_eq!(replies.len(), 1);
    assert_eq!(replies[0].peer_id, 3);
    assert_eq!(replies[0].message["reply"], "error");
    assert!(replies[0].message["message"].as_str().unwrap().contains("stopped"));
    finish_checks(&mut svc, &mut log, idle);
    assert_eq!(fs::read(std::path::Path::new(path).join("order")).unwrap(), b"first");
    assert_eq!(ask(&mut svc, &mut log, json!({"op":"list"}))["threads"], json!([]));
    assert!(
        !handle
            .take_calls()
            .iter()
            .any(|call| matches!(call, RecordedCall::SendPrompt { .. }))
    );
    true
}

#[test]
fn a_copy_launch_probes_models_and_lazy_efforts_in_the_copy_and_pins_its_ancestors() {
    let dir = TempDir::new();
    let book = TempDir::new();
    {
        let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
        register(&mut svc, &mut log, &book);
        read_catalog(
            &mut svc,
            &handle,
            &mut log,
            book.0.to_str().unwrap(),
            "source-only",
            "high",
        );
    }
    let launch = json!({"op":"launch-thread","cwd":book.0,"instance":"fake","effort":"high",
        "request_id":"once","workspace":{"type":"copy"}});
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    let idle = svc.wait_poll_fds().len();
    assert!(svc.handle_request(5, true, false, &launch, &mut log).reply.is_none());
    finish_checks(&mut svc, &mut log, idle);
    handle.push_event(HarnessEvent::Initialized);
    assert!(svc.on_harness_readable(&mut log).replies.is_empty());
    finish_checks(&mut svc, &mut log, idle);
    let calls = project_probes(&handle);
    let [RecordedCall::ProbeModels { cwd }] = calls.as_slice() else {
        panic!("expected one Model probe in the copy");
    };
    let copies = dir.0.join("copies");
    assert_eq!(std::path::Path::new(cwd).parent(), Some(copies.as_path()));
    let copy = TempDir(cwd.into());
    handle.push_event(project_result_event(&copy, false, "org/neon-8"));
    assert!(svc.on_harness_readable(&mut log).replies.is_empty());
    wait_for_effort(&mut svc, &handle, &mut log, &copy);
    handle.push_event(project_result_event(&copy, true, "high"));
    let receipt = project_replies(&mut svc, &mut log, 1).remove(0).message;
    assert_eq!(receipt["copy_path"], *cwd, "{receipt}");
    assert_eq!(receipt["model"], "org/neon-8");
    assert_eq!(receipt["effort"], "high");
    assert_eq!(receipt["state"], "idle");
    drop(svc);
    replace_parent(&copy);
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    let mut retry = || {
        assert!(svc.handle_request(5, true, false, &launch, &mut log).reply.is_none());
        project_reply(&mut svc, &mut log, 5)
    };
    assert_eq!(retry()["reply"], "error");
    let original = dir.0.join("Original");
    std::fs::rename(&copy.0, original.join(copy.0.file_name().unwrap())).unwrap();
    std::fs::remove_dir(&copies).unwrap();
    std::fs::rename(original, copies).unwrap();
    assert_eq!(retry(), receipt);
    assert_eq!(handle.spawns(), 0);
}

#[test]
fn a_launch_refuses_conflicting_probe_identities_immediately_and_releases_the_peer_for_retry() {
    let dir = TempDir::new();
    let book = TempDir(dir.0.join("Shelf/Book"));
    std::fs::create_dir_all(&book.0).unwrap();
    let (mut svc, handle, mut log, path) = build_service(&dir, full_capabilities(), None);
    register(&mut svc, &mut log, &book);
    let launch = json!({"op":"launch-thread","cwd":book.0,"instance":"fake","request_id":"once"});
    let idle = svc.wait_poll_fds().len();
    assert!(svc.handle_request(5, true, false, &launch, &mut log).reply.is_none());
    finish_checks(&mut svc, &mut log, idle);
    initialize_probe(&mut svc, &handle, &mut log, idle);
    let refresh = json!({"op":"models","cwd":book.0,"refresh":true});
    assert!(svc.handle_request(7, true, false, &refresh, &mut log).reply.is_none());
    assert_eq!(project_reply(&mut svc, &mut log, 7)["code"], "working");
    replace_parent(&book);
    assert!(svc.handle_request(6, true, false, &launch, &mut log).reply.is_none());
    let refused = project_reply(&mut svc, &mut log, 6);
    assert_eq!(refused["code"], "project-error", "{refused}");
    assert!(project_probes(&handle).is_empty());
    handle.push_event(project_result_event(&book, false, "stale"));
    let replies = project_replies(&mut svc, &mut log, 1);
    assert_eq!(replies[0].peer_id, 5);
    assert_eq!(replies[0].message["code"], "project-error");
    let db = rusqlite::Connection::open(path).unwrap();
    for table in ["threads", "launch_requests", "harness_catalogs"] {
        let count: i64 = db
            .query_row(&format!("SELECT count(*) FROM {table}"), [], |row| row.get(0))
            .unwrap();
        assert_eq!(count, 0, "{table}");
    }
    assert!(svc.handle_request(6, true, false, &launch, &mut log).reply.is_none());
    finish_checks(&mut svc, &mut log, idle);
    assert_eq!(project_probes(&handle).len(), 1);
    handle.push_event(project_result_event(&book, false, "current"));
    let reply = &project_replies(&mut svc, &mut log, 1)[0].message;
    assert_eq!(reply["model"], "current", "{reply}");
    assert_eq!(handle.spawns(), 1);
}

#[test]
fn selecting_a_saved_offer_cannot_follow_an_alias_out_of_the_threads_project() {
    let dir = TempDir::new();
    let first = TempDir::new();
    let second = TempDir::new();
    let alias = TempDir(dir.0.join("Current"));
    point_to(&alias, &first);
    let thread = {
        let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
        register(&mut svc, &mut log, &first);
        register(&mut svc, &mut log, &second);
        let caller = Caller::start(&mut svc, &handle, &mut log, &alias);
        let cwd = alias.0.to_str().unwrap();
        read_catalog(&mut svc, &handle, &mut log, cwd, "first", "high");
        handle.push_event(HarnessEvent::PromptFinished {
            thread_id: caller.thread.clone(),
            turn: 1,
            outcome: TurnOutcome::Done,
        });
        svc.on_harness_readable(&mut log);
        caller.thread
    };
    point_to(&alias, &second);
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    for request in [
        json!({"op":"set-model","thread":thread,"model":"first"}),
        json!({"op":"set-mode","thread":thread,"mode":"plan"}),
        json!({"op":"set-effort","thread":thread,"effort":"high"}),
        json!({"op":"send","thread":thread,"text":"continue","cwd":first.0}),
    ] {
        let reply = svc
            .handle_request(4, true, false, &request, &mut log)
            .reply
            .unwrap_or_else(|| project_reply(&mut svc, &mut log, 4));
        assert_eq!(reply["code"], "project-error", "{request} returned {reply}");
    }
    assert_eq!(handle.spawns(), 0);
}

#[test]
fn a_model_change_rechecks_saved_offers_after_waiting_for_history() {
    let dir = TempDir::new();
    let book = TempDir::new();
    let cwd = book.0.to_str().unwrap();
    {
        let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
        register(&mut svc, &mut log, &book);
        read_catalog(&mut svc, &handle, &mut log, cwd, "first", "high");
    }
    let source = HarnessInstanceConfig {
        id: "source".into(),
        name: "Source".into(),
        ..instance()
    };
    let (mut svc, handle, mut log) = with_version(&dir, "2.4.1", vec![instance(), source]);
    settle_instances(&mut svc, &mut log);
    let thread = "existing";
    Store::open(&dir.0.join("lever.db"), unix_now())
        .unwrap()
        .create_discovered_thread(thread, "Existing", cwd, "source", "Source", "old", "plan", 1, 1)
        .unwrap();
    let request = json!({"op":"set-model","thread":thread,"instance":"fake","model":"first"});
    assert!(svc.handle_request(4, true, false, &request, &mut log).reply.is_none());
    drive_harness_start(&mut svc, &mut log, thread);
    handle.push_event(HarnessEvent::Initialized);
    svc.on_harness_readable(&mut log);
    assert!(
        handle
            .take_calls()
            .iter()
            .any(|c| matches!(c, RecordedCall::LoadSessionHistory { .. }))
    );
    replace_project(&dir, &book);
    handle.push_event(HarnessEvent::HistoryLoaded {
        thread_id: thread.into(),
        history: SessionHistory::default(),
        catalog: None,
    });
    let reply = project_replies(&mut svc, &mut log, 1);
    assert_eq!(reply[0].message["code"], "project-error", "{}", reply[0].message);
    assert!(project_probes(&handle).is_empty());
}

#[test]
fn a_late_live_catalog_cannot_replace_offers_after_an_alias_moves() {
    let dir = TempDir::new();
    let first = TempDir::new();
    let second = TempDir::new();
    let alias = TempDir(dir.0.join("Current"));
    point_to(&alias, &first);
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    register(&mut svc, &mut log, &first);
    register(&mut svc, &mut log, &second);
    let caller = Caller::start(&mut svc, &handle, &mut log, &alias);
    offer_neon(&mut svc, &handle, &mut log, &caller);
    point_to(&alias, &second);
    let cwd = alias.0.to_str().unwrap();
    read_catalog(&mut svc, &handle, &mut log, cwd, "second", "low");
    offer_neon(&mut svc, &handle, &mut log, &caller);
    let models = json!({"op":"models","cwd":alias.0});
    assert!(svc.handle_request(4, true, false, &models, &mut log).reply.is_none());
    assert_eq!(project_reply(&mut svc, &mut log, 4)["default"], "second");
}

#[test]
fn the_first_project_cannot_adopt_completed_offers_from_an_unchecked_alias() {
    let dir = TempDir::new();
    let first = TempDir::new();
    let second = TempDir::new();
    let alias = TempDir(dir.0.join("Current"));
    point_to(&alias, &first);
    let cwd = alias.0.to_str().unwrap();
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    read_catalog(&mut svc, &handle, &mut log, cwd, "original", "high");
    point_to(&alias, &second);
    register(&mut svc, &mut log, &second);
    read_catalog(&mut svc, &handle, &mut log, cwd, "second", "low");
}

#[test]
fn completed_project_offers_do_not_follow_an_alias_to_another_project() {
    for restart in [false, true] {
        let dir = TempDir::new();
        let first = TempDir::new();
        let second = TempDir::new();
        let alias = TempDir(dir.0.join("Current"));
        point_to(&alias, &first);
        let cwd = alias.0.to_str().unwrap();
        let (mut svc, mut handle, mut log, _) = build_service(&dir, full_capabilities(), None);
        register(&mut svc, &mut log, &first);
        register(&mut svc, &mut log, &second);
        read_catalog(&mut svc, &handle, &mut log, cwd, "org/neon-8", "high");
        handle.take_calls();
        if restart {
            drop(svc);
            (svc, handle, log, _) = build_service(&dir, full_capabilities(), None);
        }
        let models = json!({"op":"models","cwd":alias.0});
        let efforts = json!({"op":"efforts","cwd":alias.0,"model":"org/neon-8"});
        for (peer, request) in [(4, &models), (5, &efforts)] {
            assert!(svc.handle_request(peer, true, false, request, &mut log).reply.is_none());
        }
        let saved = project_replies(&mut svc, &mut log, 2);
        assert_eq!(saved[0].message["default"], "org/neon-8");
        assert_eq!(saved[1].message["efforts"][0]["id"], "high");
        assert!(project_probes(&handle).is_empty());
        point_to(&alias, &second);
        if restart {
            drop(svc);
            (svc, handle, log, _) = build_service(&dir, full_capabilities(), None);
        }
        let idle = svc.wait_poll_fds().len();
        for (peer, request) in [(6, &efforts), (7, &models)] {
            assert!(svc.handle_request(peer, true, false, request, &mut log).reply.is_none());
        }
        finish_checks(&mut svc, &mut log, idle);
        if restart {
            handle.push_event(HarnessEvent::Initialized);
            svc.on_harness_readable(&mut log);
            finish_checks(&mut svc, &mut log, idle);
        }
        let probes = project_probes(&handle);
        assert!(probes.contains(&RecordedCall::ProbeModels { cwd: cwd.into() }));
        assert!(probes.contains(&RecordedCall::ProbeEfforts {
            cwd: cwd.into(),
            model: "org/neon-8".into()
        }));
        let mut fresh = neon();
        fresh.models[0].name = "Second".into();
        handle.push_events([
            HarnessEvent::ModelsProbed {
                cwd: cwd.into(),
                result: Ok(fresh),
            },
            project_result_event(&alias, true, "low"),
        ]);
        let replies = project_replies(&mut svc, &mut log, 2);
        assert_eq!(replies[0].message["efforts"][0]["id"], "low");
        assert_eq!(replies[1].message["models"][0]["name"], "Second");
    }
}

#[test]
fn a_first_send_ignores_restored_offers_for_a_replaced_subfolder() {
    let dir = TempDir::new();
    let book = TempDir::new();
    let chapter = TempDir(book.0.join("Chapter"));
    std::fs::create_dir(&chapter.0).unwrap();
    {
        let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
        register(&mut svc, &mut log, &book);
        let cwd = chapter.0.to_str().unwrap();
        read_catalog(&mut svc, &handle, &mut log, cwd, "org/neon-8", "high");
    }
    replace_project(&dir, &chapter);
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    let send = json!({"op":"send","text":"write","cwd":chapter.0,"model":"org/neon-8","effort":"low"});
    assert!(svc.handle_request(4, true, false, &send, &mut log).reply.is_none());
    let reply = project_reply(&mut svc, &mut log, 4);
    assert_eq!(reply["reply"], "sent", "{reply}");
    assert_eq!(handle.spawns(), 1);
}

#[test]
fn a_harness_search_reads_fresh_offers_for_a_replaced_subfolder_in_the_same_project() {
    let dir = TempDir::new();
    let book = TempDir::new();
    let chapter = TempDir(book.0.join("Chapter"));
    std::fs::create_dir(&chapter.0).unwrap();
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    register(&mut svc, &mut log, &book);
    let caller = Caller::start(&mut svc, &handle, &mut log, &chapter);
    let cwd = chapter.0.to_str().unwrap();
    read_catalog(&mut svc, &handle, &mut log, cwd, "org/neon-8", "high");
    handle.take_calls();
    replace_project(&dir, &chapter);
    let idle = svc.wait_poll_fds().len();
    caller.begin(&mut svc, &mut log, 4, json!({}));
    finish_checks(&mut svc, &mut log, idle);
    assert!(matches!(
        project_probes(&handle).as_slice(),
        [RecordedCall::ProbeModels { .. }]
    ));
    handle.push_event(HarnessEvent::ModelsProbed {
        cwd: cwd.into(),
        result: Err("offline".into()),
    });
    svc.on_harness_readable(&mut log);
    let missing = payload(&received(&mut svc, &mut log, 4));
    assert_eq!(missing["instances"][0]["models"], json!([]));
    assert!(missing["instances"][0]["default_model"].is_null());
    caller.begin(&mut svc, &mut log, 5, json!({"search":"org/neon-8"}));
    finish_checks(&mut svc, &mut log, idle);
    assert!(matches!(
        project_probes(&handle).as_slice(),
        [RecordedCall::ProbeModels { .. }]
    ));
    handle.push_event(project_result_event(&chapter, false, "org/neon-8"));
    svc.on_harness_readable(&mut log);
    wait_for_effort(&mut svc, &handle, &mut log, &chapter);
    handle.push_event(project_result_event(&chapter, true, "low"));
    svc.on_harness_readable(&mut log);
    let reply = payload(&received(&mut svc, &mut log, 5));
    assert_eq!(reply["instances"][0]["models"][0]["efforts"][0]["id"], "low");
}

#[test]
fn a_harness_search_rechecks_the_folder_before_returning_choices_or_probing_efforts() {
    for search in ["", "org/neon-8"] {
        let dir = TempDir::new();
        let book = TempDir::new();
        let (mut svc, handle, mut log, caller) = in_project(&dir, &book);
        let idle = svc.wait_poll_fds().len();
        caller.begin(&mut svc, &mut log, 5, json!({"search":search}));
        let query = json!({"op":"models","cwd":book.0});
        assert!(svc.handle_request(6, true, false, &query, &mut log).reply.is_none());
        finish_checks(&mut svc, &mut log, idle);
        initialize_probe(&mut svc, &handle, &mut log, idle);
        handle.push_event(HarnessEvent::ModelsProbed {
            cwd: book.0.to_str().unwrap().into(),
            result: Ok(neon()),
        });
        assert!(svc.on_harness_readable(&mut log).replies.is_empty());
        assert_eq!(project_reply(&mut svc, &mut log, 6)["default"], "org/neon-8");
        replace_project(&dir, &book);
        let refused = received(&mut svc, &mut log, 5);
        assert_eq!(refused["ok"], false, "{refused}");
        assert!(refused["text"].as_str().unwrap().contains("folder"));
        assert!(!refused.to_string().contains("neon"));
        assert!(project_probes(&handle).is_empty());
        restore_project(&dir, &book);
        caller.begin(&mut svc, &mut log, 7, json!({}));
        let result = payload(&received(&mut svc, &mut log, 7));
        assert_eq!(result["instances"][0]["default_model"], "org/neon-8");
    }
}

#[test]
fn a_project_probe_rechecks_the_folder_after_harness_startup_and_retries_from_scratch() {
    for efforts in [true, false] {
        let dir = TempDir::new();
        let book = TempDir::new();
        let (mut svc, handle, mut log, caller) = in_project(&dir, &book);
        let idle = svc.wait_poll_fds().len();
        if efforts {
            offer_neon(&mut svc, &handle, &mut log, &caller);
        }
        let args = if efforts {
            json!({"search":"org/neon-8"})
        } else {
            json!({})
        };
        caller.begin(&mut svc, &mut log, 5, args.clone());
        finish_checks(&mut svc, &mut log, idle);
        assert_eq!(handle.spawns(), 2);
        replace_project(&dir, &book);
        handle.push_event(HarnessEvent::Initialized);
        svc.on_harness_readable(&mut log);
        assert!(project_probes(&handle).is_empty());
        let refused = received(&mut svc, &mut log, 5);
        assert_eq!(refused["ok"], false, "{refused}");
        assert!(refused["text"].as_str().unwrap().contains("folder"));
        assert!(!refused.to_string().contains("neon"));
        assert!(project_probes(&handle).is_empty());
        restore_project(&dir, &book);
        caller.begin(&mut svc, &mut log, 6, args);
        finish_checks(&mut svc, &mut log, idle);
        assert_eq!(project_probes(&handle).len(), 1);
        handle.push_event(project_result_event(&book, efforts, "fresh"));
        svc.on_harness_readable(&mut log);
        let result = payload(&received(&mut svc, &mut log, 6));
        let model = &result["instances"][0]["models"][0];
        assert_eq!(
            if efforts {
                &model["efforts"][0]["id"]
            } else {
                &model["id"]
            },
            "fresh"
        );
    }
}

#[test]
fn a_project_probe_rejects_replaced_results_for_every_reader_before_saving_them() {
    for efforts in [true, false] {
        let dir = TempDir::new();
        let book = TempDir::new();
        let (mut svc, handle, mut log, caller) = in_project(&dir, &book);
        let idle = svc.wait_poll_fds().len();
        let query = if efforts {
            offer_neon(&mut svc, &handle, &mut log, &caller);
            json!({"op":"efforts","cwd":book.0,"model":"org/neon-8"})
        } else {
            json!({"op":"models","cwd":book.0})
        };
        for peer in [5, 6] {
            caller.begin(&mut svc, &mut log, peer, json!({"search":"org/neon-8"}));
        }
        for peer in [7, 8] {
            assert!(svc.handle_request(peer, true, false, &query, &mut log).reply.is_none());
        }
        finish_checks(&mut svc, &mut log, idle);
        assert_eq!(handle.spawns(), 2);
        initialize_probe(&mut svc, &handle, &mut log, idle);
        replace_project(&dir, &book);
        handle.push_event(project_result_event(&book, efforts, "wrong-folder"));
        let replies = project_replies(&mut svc, &mut log, 4);
        assert_eq!(replies.iter().map(|r| r.peer_id).collect::<Vec<_>>(), [5, 6, 7, 8]);
        for reply in replies {
            if reply.peer_id < 7 {
                assert_eq!(reply.message["ok"], false);
                assert!(reply.message["text"].as_str().unwrap().contains("folder"));
            } else {
                assert_eq!(reply.message["code"], "project-error", "{}", reply.message);
            }
            assert!(!reply.message.to_string().contains("wrong-folder"));
        }
        assert!(project_probes(&handle).is_empty());
        restore_project(&dir, &book);
        assert!(svc.handle_request(9, true, false, &query, &mut log).reply.is_none());
        finish_checks(&mut svc, &mut log, idle);
        assert_eq!(project_probes(&handle).len(), 1);
        drop(svc);
        let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
        let idle = svc.wait_poll_fds().len();
        assert!(svc.handle_request(10, true, false, &query, &mut log).reply.is_none());
        finish_checks(&mut svc, &mut log, idle);
        assert_eq!(handle.spawns(), 1);
    }
}

#[test]
fn a_project_probe_never_hands_an_abandoned_answer_to_a_new_reader() {
    for efforts in [false, true] {
        let dir = TempDir::new();
        let book = TempDir::new();
        let (mut svc, handle, mut log, caller) = in_project(&dir, &book);
        let idle = svc.wait_poll_fds().len();
        if efforts {
            offer_neon(&mut svc, &handle, &mut log, &caller);
        }
        let args = if efforts {
            json!({"search":"org/neon-8"})
        } else {
            json!({})
        };
        caller.begin(&mut svc, &mut log, 5, args.clone());
        finish_checks(&mut svc, &mut log, idle);
        initialize_probe(&mut svc, &handle, &mut log, idle);
        svc.on_peer_gone(5);
        caller.begin(&mut svc, &mut log, 6, args);
        finish_checks(&mut svc, &mut log, idle);
        handle.push_event(project_result_event(&book, efforts, "abandoned"));
        assert!(svc.on_harness_readable(&mut log).replies.is_empty());
        finish_checks(&mut svc, &mut log, idle);
        assert_eq!(project_probes(&handle).len(), 1);
        handle.push_event(project_result_event(&book, efforts, "fresh"));
        assert!(svc.on_harness_readable(&mut log).replies.is_empty());
        let result = payload(&received(&mut svc, &mut log, 6));
        let model = &result["instances"][0]["models"][0];
        assert_eq!(
            if efforts {
                &model["efforts"][0]["id"]
            } else {
                &model["id"]
            },
            "fresh"
        );
    }
}

#[test]
fn a_project_probe_does_not_outlive_its_last_reader_during_either_folder_check() {
    for answering in [false, true] {
        let dir = TempDir::new();
        let book = TempDir::new();
        let (mut svc, handle, mut log, caller) = in_project(&dir, &book);
        let idle = svc.wait_poll_fds().len();
        caller.begin(&mut svc, &mut log, 5, json!({}));
        finish_checks(&mut svc, &mut log, idle);
        handle.push_event(HarnessEvent::Initialized);
        svc.on_harness_readable(&mut log);
        if answering {
            finish_checks(&mut svc, &mut log, idle);
            assert_eq!(project_probes(&handle).len(), 1);
            handle.push_event(project_result_event(&book, false, "abandoned"));
            svc.on_harness_readable(&mut log);
        }
        assert!(svc.wait_poll_fds().len() > idle);
        svc.on_peer_gone(5);
        finish_checks(&mut svc, &mut log, idle);
        assert!(project_probes(&handle).is_empty());
        caller.begin(&mut svc, &mut log, 6, json!({}));
        finish_checks(&mut svc, &mut log, idle);
        assert_eq!(project_probes(&handle).len(), 1);
    }
}

#[test]
fn a_project_probe_fails_every_reader_when_a_folder_check_cannot_start() {
    for answering in [false, true] {
        let dir = TempDir::new();
        let book = TempDir::new();
        let (mut svc, handle, mut log, caller) = in_project(&dir, &book);
        let idle = svc.wait_poll_fds().len();
        caller.begin(&mut svc, &mut log, 5, json!({}));
        let query = json!({"op":"models","cwd":book.0});
        assert!(svc.handle_request(6, true, false, &query, &mut log).reply.is_none());
        let launch = json!({"op":"launch-thread","cwd":book.0,"instance":"fake","request_id":"once"});
        assert!(svc.handle_request(8, true, false, &launch, &mut log).reply.is_none());
        finish_checks(&mut svc, &mut log, idle);
        if answering {
            initialize_probe(&mut svc, &handle, &mut log, idle);
        }
        for peer in 10..18 {
            assert!(svc.handle_request(peer, true, false, &query, &mut log).reply.is_none());
        }
        handle.push_event(if answering {
            project_result_event(&book, false, "unverified")
        } else {
            HarnessEvent::Initialized
        });
        let replies = svc.on_harness_readable(&mut log).replies;
        assert_eq!(replies.len(), 1);
        assert_eq!(replies[0].peer_id, 6);
        assert_eq!(replies[0].message["code"], "project-error");
        for peer in 10..18 {
            svc.on_peer_gone(peer);
        }
        let replies = project_replies(&mut svc, &mut log, 2);
        assert_eq!(replies[0].peer_id, 5);
        assert_eq!(replies[1].peer_id, 8);
        assert_eq!(replies[1].message["code"], "project-error");
        let refused = &replies[0].message;
        assert_eq!(refused["ok"], false, "{refused}");
        assert!(refused["text"].as_str().unwrap().contains("folder"));
        finish_checks(&mut svc, &mut log, idle);
        assert!(project_probes(&handle).is_empty());
        caller.begin(&mut svc, &mut log, 7, json!({}));
        assert!(svc.handle_request(8, true, false, &launch, &mut log).reply.is_none());
        finish_checks(&mut svc, &mut log, idle);
        assert_eq!(project_probes(&handle).len(), 1);
        handle.push_event(project_result_event(&book, false, "current"));
        let replies = project_replies(&mut svc, &mut log, 2);
        assert_eq!(replies[0].message["ok"], true);
        assert_eq!(replies[1].message["model"], "current");
    }
}

#[test]
fn a_project_refresh_joins_the_same_refresh_without_scheduling_a_second_read() {
    let dir = TempDir::new();
    let book = TempDir::new();
    let (mut svc, handle, mut log, caller) = in_project(&dir, &book);
    let idle = svc.wait_poll_fds().len();
    offer_neon(&mut svc, &handle, &mut log, &caller);
    let refresh = json!({"op":"models","cwd":book.0,"refresh":true});
    for peer in [5, 6] {
        assert!(
            svc.handle_request(peer, true, false, &refresh, &mut log)
                .reply
                .is_none()
        );
        finish_checks(&mut svc, &mut log, idle);
    }
    initialize_probe(&mut svc, &handle, &mut log, idle);
    handle.push_event(project_result_event(&book, false, "fresh"));
    let replies = project_replies(&mut svc, &mut log, 2);
    assert_eq!([replies[0].peer_id, replies[1].peer_id], [5, 6]);
    assert!(replies.iter().all(|r| r.message["default"] == "fresh"));
    assert_eq!(handle.spawns(), 2);
    drop(svc);
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    let query = json!({"op":"models","cwd":book.0});
    assert!(svc.handle_request(7, true, false, &query, &mut log).reply.is_none());
    assert_eq!(project_reply(&mut svc, &mut log, 7)["default"], "fresh");
    assert_eq!(handle.spawns(), 0);
}

#[test]
fn a_project_refresh_leaves_an_active_effort_read_and_verified_models_alone() {
    let dir = TempDir::new();
    let book = TempDir::new();
    let (mut svc, handle, mut log, caller) = in_project(&dir, &book);
    let idle = svc.wait_poll_fds().len();
    offer_neon(&mut svc, &handle, &mut log, &caller);
    let query = json!({"op":"efforts","model":"org/neon-8","cwd":book.0});
    assert!(svc.handle_request(5, true, false, &query, &mut log).reply.is_none());
    finish_checks(&mut svc, &mut log, idle);
    initialize_probe(&mut svc, &handle, &mut log, idle);
    let refresh = json!({"op":"models","cwd":book.0,"refresh":true});
    assert!(svc.handle_request(6, true, false, &refresh, &mut log).reply.is_none());
    assert_eq!(project_reply(&mut svc, &mut log, 6)["code"], "working");
    assert!(project_probes(&handle).is_empty());
    handle.push_event(project_result_event(&book, true, "high"));
    assert!(svc.on_harness_readable(&mut log).replies.is_empty());
    assert_eq!(project_reply(&mut svc, &mut log, 5)["efforts"][0]["id"], "high");
    caller.begin(&mut svc, &mut log, 7, json!({}));
    let reply = payload(&received(&mut svc, &mut log, 7));
    assert_eq!(reply["instances"][0]["default_model"], "org/neon-8");
    assert_eq!(handle.spawns(), 2);
}

#[test]
fn a_project_probe_cannot_reuse_an_unchecked_read_started_before_registration() {
    let dir = TempDir::new();
    let book = TempDir::new();
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    let idle = svc.wait_poll_fds().len();
    let query = json!({"op":"models","cwd":book.0});
    assert!(svc.handle_request(5, true, false, &query, &mut log).reply.is_none());
    handle.push_event(HarnessEvent::Initialized);
    svc.on_harness_readable(&mut log);
    assert_eq!(project_probes(&handle).len(), 1);
    let open = json!({"op":"open-project","path":book.0});
    assert!(svc.handle_request(1, true, false, &open, &mut log).reply.is_none());
    assert!(project_reply(&mut svc, &mut log, 1)["project"].is_string());
    assert!(svc.handle_request(6, true, false, &query, &mut log).reply.is_none());
    finish_checks(&mut svc, &mut log, idle);
    handle.push_event(project_result_event(&book, false, "unverified"));
    let replies = project_replies(&mut svc, &mut log, 2);
    assert_eq!([replies[0].peer_id, replies[1].peer_id], [5, 6]);
    for reply in replies {
        assert_eq!(reply.message["code"], "project-error", "{}", reply.message);
        assert!(reply.message["message"].as_str().unwrap().contains("newly registered"));
    }
    assert!(svc.handle_request(7, true, false, &query, &mut log).reply.is_none());
    finish_checks(&mut svc, &mut log, idle);
    assert_eq!(project_probes(&handle).len(), 1);
}

#[test]
fn a_project_probe_does_not_outlive_its_harness_during_either_folder_check() {
    for answering in [false, true] {
        let dir = TempDir::new();
        let book = TempDir::new();
        let (mut svc, handle, mut log, _) = in_project(&dir, &book);
        let idle = svc.wait_poll_fds().len();
        let query = json!({"op":"models","cwd":book.0});
        assert!(svc.handle_request(5, true, false, &query, &mut log).reply.is_none());
        finish_checks(&mut svc, &mut log, idle);
        handle.push_event(HarnessEvent::Initialized);
        svc.on_harness_readable(&mut log);
        if answering {
            finish_checks(&mut svc, &mut log, idle);
            assert_eq!(project_probes(&handle).len(), 1);
            handle.push_event(project_result_event(&book, false, "abandoned"));
            svc.on_harness_readable(&mut log);
        }
        assert!(svc.wait_poll_fds().len() > idle);
        handle.push_event(HarnessEvent::Exited);
        let replies = svc
            .on_harness_readable_for(&HarnessKey::Probe("fake".into()), &mut log)
            .replies;
        assert_eq!(replies.len(), 1);
        assert_eq!(replies[0].peer_id, 5);
        assert_eq!(replies[0].message["code"], "harness-error");
        assert!(svc.handle_request(6, true, false, &query, &mut log).reply.is_none());
        finish_checks(&mut svc, &mut log, idle);
        assert!(project_probes(&handle).is_empty());
        initialize_probe(&mut svc, &handle, &mut log, idle);
        handle.push_event(project_result_event(&book, false, "fresh"));
        svc.on_harness_readable(&mut log);
        assert_eq!(project_reply(&mut svc, &mut log, 6)["default"], "fresh");
    }
}

#[test]
fn a_project_probe_detects_a_repointed_alias_even_within_the_same_project() {
    for answering in [false, true] {
        let dir = TempDir::new();
        let book = TempDir::new();
        let (mut svc, handle, mut log, _) = in_project(&dir, &book);
        let idle = svc.wait_poll_fds().len();
        let alias = TempDir(dir.0.join("Reading"));
        let chapter = book.0.join("Chapter");
        std::fs::create_dir(&chapter).unwrap();
        std::os::unix::fs::symlink(&chapter, &alias.0).unwrap();
        let query = json!({"op":"models","cwd":alias.0});
        assert!(svc.handle_request(5, true, false, &query, &mut log).reply.is_none());
        finish_checks(&mut svc, &mut log, idle);
        if answering {
            initialize_probe(&mut svc, &handle, &mut log, idle);
        }
        std::fs::remove_file(&alias.0).unwrap();
        std::os::unix::fs::symlink(&book.0, &alias.0).unwrap();
        handle.push_event(if answering {
            project_result_event(&alias, false, "wrong-folder")
        } else {
            HarnessEvent::Initialized
        });
        assert!(svc.on_harness_readable(&mut log).replies.is_empty());
        assert_eq!(project_reply(&mut svc, &mut log, 5)["code"], "project-error");
        assert!(project_probes(&handle).is_empty());
    }
}

#[test]
fn a_project_model_change_rejects_a_moved_alias_and_releases_the_thread_for_retry() {
    let dir = TempDir::new();
    let book = TempDir::new();
    let alias = TempDir(dir.0.join("Reading"));
    std::os::unix::fs::symlink(&book.0, &alias.0).unwrap();
    let (mut svc, handle, mut log, caller) = in_project(&dir, &alias);
    handle.push_event(HarnessEvent::PromptFinished {
        thread_id: caller.thread.clone(),
        turn: 1,
        outcome: TurnOutcome::Done,
    });
    svc.on_harness_readable(&mut log);
    drop(svc);
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    let idle = svc.wait_poll_fds().len();
    let request = json!({"op":"set-model","thread":caller.thread,"model":"org/neon-8"});
    assert!(svc.handle_request(5, true, false, &request, &mut log).reply.is_none());
    std::fs::remove_file(&alias.0).unwrap();
    std::os::unix::fs::symlink(&dir.0, &alias.0).unwrap();
    handle.push_event(HarnessEvent::Initialized);
    svc.on_harness_readable(&mut log);
    assert_eq!(project_reply(&mut svc, &mut log, 5)["code"], "project-error");
    assert!(project_probes(&handle).is_empty());
    std::fs::remove_file(&alias.0).unwrap();
    std::os::unix::fs::symlink(&book.0, &alias.0).unwrap();
    assert!(svc.handle_request(6, true, false, &request, &mut log).reply.is_none());
    finish_checks(&mut svc, &mut log, idle);
    assert_eq!(project_probes(&handle).len(), 1);
    handle.push_event(project_result_event(&alias, false, "org/neon-8"));
    assert!(svc.on_harness_readable(&mut log).replies.is_empty());
    assert_eq!(project_reply(&mut svc, &mut log, 6)["reply"], "model-set");
}

#[test]
fn a_project_refresh_keeps_the_verified_offers_when_the_folder_changes_during_the_read() {
    for tool in [false, true] {
        let dir = TempDir::new();
        let book = TempDir::new();
        let (mut svc, handle, mut log, caller) = in_project(&dir, &book);
        let idle = svc.wait_poll_fds().len();
        offer_neon(&mut svc, &handle, &mut log, &caller);
        if tool {
            caller.begin(&mut svc, &mut log, 5, json!({"refresh":true}));
        } else {
            let request = json!({"op":"models","cwd":book.0,"refresh":true});
            assert!(svc.handle_request(5, true, false, &request, &mut log).reply.is_none());
        }
        finish_checks(&mut svc, &mut log, idle);
        initialize_probe(&mut svc, &handle, &mut log, idle);
        replace_project(&dir, &book);
        handle.push_event(project_result_event(&book, false, "wrong-folder"));
        assert!(svc.on_harness_readable(&mut log).replies.is_empty());
        let refused = received(&mut svc, &mut log, 5);
        if tool {
            assert_eq!(refused["ok"], false, "{refused}");
        } else {
            assert_eq!(refused["code"], "project-error", "{refused}");
        }
        restore_project(&dir, &book);
        caller.begin(&mut svc, &mut log, 6, json!({}));
        let result = payload(&received(&mut svc, &mut log, 6));
        assert_eq!(result["instances"][0]["default_model"], "org/neon-8");
        assert!(project_probes(&handle).is_empty());
        drop(svc);
        let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
        let request = json!({"op":"models","cwd":book.0});
        assert!(svc.handle_request(7, true, false, &request, &mut log).reply.is_none());
        assert_eq!(project_reply(&mut svc, &mut log, 7)["default"], "org/neon-8");
        assert_eq!(handle.spawns(), 0);
    }
}

#[test]
fn project_preferences_and_first_send_receipts_require_the_current_folder_and_ancestors() {
    let dir = TempDir::new();
    let book = TempDir(dir.0.join("Shelf/Book"));
    std::fs::create_dir_all(&book.0).unwrap();
    let cwd = book.0.to_str().unwrap();
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    read_catalog(&mut svc, &handle, &mut log, cwd, "writer", "high");
    let project = register(&mut svc, &mut log, &book);
    let start = json!({"instance":"fake","model":"writer","effort":"high"});
    let save = json!({"op":"set-project-start","project":project,"expected":{},"start":start});
    assert!(svc.handle_request(1, true, false, &save, &mut log).reply.is_none());
    let refused = project_reply(&mut svc, &mut log, 1);
    assert_eq!(refused["code"], "invalid-model", "{refused}");
    read_catalog(&mut svc, &handle, &mut log, cwd, "writer", "high");
    assert!(svc.handle_request(1, true, false, &save, &mut log).reply.is_none());
    let saved = project_reply(&mut svc, &mut log, 1);
    assert_eq!(saved["reply"], "project-saved", "{saved}");
    replace_parent(&book);
    for attempt in 1..=2 {
        let key = format!("{attempt:032x}");
        let send = json!({
            "op":"send","project":project,"cwd":cwd,"text":"Write",
            "expected_start":start,"draft_key":key
        });
        assert!(svc.handle_request(2, false, false, &send, &mut log).reply.is_none());
        let reply = project_reply(&mut svc, &mut log, 2);
        let lookup = json!({"op":"resolve-draft","key":key});
        let receipt = svc.handle_request(3, false, false, &lookup, &mut log).reply.unwrap();
        assert_eq!(receipt["reply"], "draft-resolved", "{receipt}");
        if attempt == 1 {
            assert_eq!(reply["code"], "invalid-model", "{reply}");
            assert!(receipt["thread"].is_null());
            let listed = svc.handle_request(4, true, false, &json!({"op":"list"}), &mut log);
            assert_eq!(listed.reply.unwrap()["threads"], json!([]));
            assert_eq!(handle.spawns(), 1);
            read_catalog(&mut svc, &handle, &mut log, cwd, "writer", "high");
        } else {
            assert_eq!(reply["reply"], "sent", "{reply}");
            assert_eq!(receipt["thread"], reply["thread"]);
            assert_eq!(handle.spawns(), 2);
        }
    }
}

#[test]
fn a_hidden_owner_never_makes_a_shared_folder_unique_for_launch_or_send() {
    let dir = TempDir::new();
    let book = TempDir::new();
    let art = TempDir::new();
    let (mut svc, _handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    let first = register(&mut svc, &mut log, &book);
    let second = register(&mut svc, &mut log, &art);
    let mut request = |msg: Value| {
        svc.handle_request(1, true, false, &msg, &mut log)
            .reply
            .unwrap_or_else(|| project_reply(&mut svc, &mut log, 1))
    };
    assert_eq!(
        request(json!({"op":"add-project-folder","project":second,"path":book.0}))["reply"],
        "project-saved"
    );
    assert_eq!(request(json!({"op":"remove-project","project":first}))["reply"], "ok");
    let ambiguous = request(json!({"op":"launch-thread","cwd":book.0,"instance":"fake"}));
    assert_eq!(
        ambiguous["message"], "Several projects match. Choose one by its project ID.",
        "{ambiguous}"
    );
    let sent = request(json!({"op":"send","text":"Look at this","cwd":book.0,"instance":"fake"}));
    assert_eq!(sent["reply"], "sent", "{sent}");
    let list = request(json!({"op":"list"}));
    let row = list["threads"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["thread"] == sent["thread"])
        .unwrap();
    assert!(row["project"].is_null());
    let choices = row["project_choices"].as_array().unwrap();
    assert!(choices.contains(&first) && choices.contains(&second));
}
