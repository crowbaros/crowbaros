use super::*;

fn request(svc: &mut Service, log: &mut Log, request: serde_json::Value) -> serde_json::Value {
    svc.handle_request(1, true, false, &request, log).reply.unwrap()
}

fn offer() -> ModelCatalog {
    let mut catalog = one_model_catalog("acme/a");
    catalog.modes = ["ask-first", "auto", "plan"].map(String::from).to_vec();
    catalog
}

fn start_session(svc: &mut Service, handle: &FakeHarnessHandle, log: &mut Log, thread: &str) {
    drive_harness_start(svc, log, thread);
    handle.set_session_mode("s1", "ask-first");
    handle.push_event(HarnessEvent::Initialized);
    svc.on_harness_readable(log);
    handle.push_event(HarnessEvent::SessionReady {
        thread_id: thread.into(),
        session_id: "s1".into(),
        afresh: false,
        catalog: Some(offer()),
        current_model: Some("acme/a".into()),
    });
    svc.on_harness_readable(log);
}

fn waiting(svc: &mut Service, handle: &FakeHarnessHandle, log: &mut Log) -> (String, String) {
    wait_for_access(
        svc,
        handle,
        log,
        json!({"op":"send","text":"keep this message","mode":"auto"}),
    )
}

fn wait_for_access(
    svc: &mut Service,
    handle: &FakeHarnessHandle,
    log: &mut Log,
    send: serde_json::Value,
) -> (String, String) {
    let sent = svc
        .handle_request(1, true, false, &send, log)
        .reply
        .unwrap_or_else(|| project_reply(svc, log, 1));
    assert_eq!(sent["reply"], "sent", "{sent}");
    let thread = sent["thread"].as_str().unwrap().to_owned();
    start_session(svc, handle, log, &thread);
    handle.push_event(HarnessEvent::ModeSetFailed {
        thread_id: thread.clone(),
        turn: Some(1),
        message: "Auto is disabled by settings.".into(),
    });
    let effects = svc.on_harness_readable(log);
    let choice = effects
        .broadcasts
        .iter()
        .find(|b| b.message["event"] == "request")
        .unwrap();
    assert_eq!(choice.message["kind"], "choose-access");
    assert!(
        choice.message["detail"]
            .as_str()
            .unwrap()
            .contains("disabled by settings")
    );
    assert!(
        !handle
            .calls()
            .iter()
            .any(|call| matches!(call, RecordedCall::SendPrompt { .. }))
    );
    (thread, choice.message["request"].as_str().unwrap().to_owned())
}

#[test]
fn project_budgets_keep_the_waiting_turn_when_its_folder_becomes_a_project() {
    use std::fs;

    let dir = TempDir::new();
    let (mut svc, handle, mut log, db) = build_service(&dir, full_capabilities(), None);
    let root = dir.0.join("groups");
    fs::create_dir(&root).unwrap();
    fs::write(root.join("cgroup.procs"), "").unwrap();
    svc.set_cgroup_root_for_test(root.clone(), &mut log);
    let folder = dir.0.join("Book");
    fs::create_dir(&folder).unwrap();
    let send = json!({"op":"send","cwd":folder,"text":"Keep this message","mode":"auto"});
    let (thread, id) = wait_for_access(&mut svc, &handle, &mut log, send);
    let group = root.join("threads").join(&thread);
    fs::write(group.join("cgroup.events"), "populated 1\n").unwrap();
    let open = json!({"op":"open-project","path":folder});
    let opened = svc
        .handle_request(1, true, false, &open, &mut log)
        .reply
        .unwrap_or_else(|| project_reply(&mut svc, &mut log, 1));
    let project = opened["project"].as_str().unwrap();
    let db = rusqlite::Connection::open(db).unwrap();
    activity::wait_for_match(&mut svc, &mut log, &db, &thread, project);
    let answer = json!({"op":"answer","thread":thread,"request":id,"answer":"ask-first"});
    let reply = request(&mut svc, &mut log, answer);
    assert_eq!(reply["reply"], "ok", "{reply}");
    let record = request(&mut svc, &mut log, json!({"op":"resume","thread":thread}));
    assert_eq!(
        record["turns"][0]["state"], "working",
        "{}",
        record["turns"][0]["error"]
    );
    wait_for_project_prompt(&mut svc, &handle, &mut log, &thread, 1);
    assert_eq!(
        handle
            .calls()
            .iter()
            .filter(|call| matches!(call, RecordedCall::SendPrompt { turn: 1, .. }))
            .count(),
        1
    );
    assert!(!root.join("threads/.projects").join(project).join(&thread).exists());
    fs::write(group.join("cgroup.events"), "populated 0\n").unwrap();
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn choosing_after_restart_withholds_the_message_when_required_effort_is_gone() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    handle.set_session_effort(
        "s1",
        EffortSelector {
            current: "high".into(),
            options: vec![EffortOption {
                id: "high".into(),
                name: "High".into(),
            }],
        },
    );
    let send = json!({"op":"send","text":"Check the proof","mode":"auto","model":"acme/a","effort":"high"});
    let (thread, id) = wait_for_access(&mut svc, &handle, &mut log, send);
    svc.shutdown(&mut log).unwrap();
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    let answer = json!({"op":"answer","thread":thread,"request":id,"answer":"ask-first"});
    let reply = request(&mut svc, &mut log, answer);
    assert_eq!(reply["reply"], "ok", "{reply}");
    start_session(&mut svc, &handle, &mut log, &thread);
    let record = request(&mut svc, &mut log, json!({"op":"resume","thread":thread}));
    assert_eq!(record["turns"][0]["state"], "failed", "{record}");
    assert!(
        record["turns"][0]["error"]
            .as_str()
            .unwrap()
            .contains("no longer offers high effort")
    );
    assert!(
        !handle
            .calls()
            .iter()
            .any(|call| matches!(call, RecordedCall::SendPrompt { .. }))
    );
}

#[test]
fn choosing_after_restart_keeps_the_original_turn_and_never_repeats_the_prompt() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    let (thread, id) = waiting(&mut svc, &handle, &mut log);
    svc.shutdown(&mut log).unwrap();
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    assert_eq!(
        request(&mut svc, &mut log, json!({"op":"watch"}))["waiting"],
        json!([thread])
    );
    let answer = |mode| json!({"op":"answer","thread":thread,"request":id,"answer":mode});
    for mode in ["auto", "full-access", "remember-full-access"] {
        assert_eq!(request(&mut svc, &mut log, answer(mode))["code"], "invalid-answer");
    }
    let reply = request(&mut svc, &mut log, answer("ask-first"));
    assert_eq!(reply["reply"], "ok", "{reply}");
    drive_init_and_session(&mut svc, &handle, &mut log, &thread, "s1", "ask-first");
    assert!(
        handle
            .calls()
            .iter()
            .any(|call| matches!(call,RecordedCall::SetSessionModel{turn:Some(1),model,..} if model=="acme/a"))
    );
    handle.push_event(HarnessEvent::ModelSet {
        thread_id: thread.clone(),
        turn: Some(1),
        model: "acme/a".into(),
        catalog: Some(offer()),
    });
    svc.on_harness_readable(&mut log);
    assert_ne!(request(&mut svc, &mut log, answer("plan"))["reply"], "ok");
    let prompts: Vec<_> = handle
        .calls()
        .into_iter()
        .filter_map(|call| match call {
            RecordedCall::SendPrompt { text, turn, .. } => Some((turn, text)),
            _ => None,
        })
        .collect();
    assert_eq!(prompts, [(1, "keep this message".to_owned())]);
    assert!(svc.settings_snapshot().new_thread.remembered_modes.is_empty());
}

#[test]
fn remembering_is_explicit_and_clearing_restores_the_instance_default() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    let (thread, id) = waiting(&mut svc, &handle, &mut log);
    let reply = request(
        &mut svc,
        &mut log,
        json!({"op":"answer","thread":thread,"request":id,"answer":"remember-plan"}),
    );
    assert_eq!(reply["reply"], "ok", "{reply}");
    assert_eq!(svc.settings_snapshot().new_thread.remembered_modes["fake"], "plan");
    let next = request(&mut svc, &mut log, json!({"op":"send","text":"another message"}));
    assert_eq!(next["reply"], "sent", "{next}");
    let get = json!({"op":"resume","thread":next["thread"]});
    assert_eq!(request(&mut svc, &mut log, get)["mode"], "plan");
    let cleared = request(&mut svc, &mut log, json!({"op":"set-new-thread","new_thread":{}}));
    assert_eq!(cleared["reply"], "new-thread", "{cleared}");
    assert!(svc.settings_snapshot().new_thread.remembered_modes.is_empty());
}

#[test]
fn a_reminder_rechecks_auto_even_when_it_was_already_on_and_marks_the_thread_waiting() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    let thread = set_wait_between_turns(
        &mut svc,
        &handle,
        &mut log,
        &dir.0,
        json!({"on":"notification_arrived"}),
    );
    let change = json!({"op":"set-mode","thread":thread,"mode":"auto"});
    let pending = svc.handle_request(1, true, false, &change, &mut log);
    assert!(pending.reply.is_none(), "{:?}", pending.reply);
    handle.push_event(HarnessEvent::ModeSet {
        thread_id: thread.clone(),
        turn: None,
    });
    svc.on_harness_readable(&mut log);
    handle.take_calls();
    notify(&mut svc, &mut log, "Editor");
    svc.on_wake(&mut log);
    assert!(
        handle
            .calls()
            .iter()
            .any(|c| matches!(c,RecordedCall::SetSessionMode{turn:Some(2),mode,..} if mode=="auto"))
    );
    handle.push_event(HarnessEvent::ModeSetFailed {
        thread_id: thread.clone(),
        turn: Some(2),
        message: "Auto unavailable in fast mode.".into(),
    });
    let effects = svc.on_harness_readable(&mut log);
    assert!(
        effects
            .broadcasts
            .iter()
            .any(|event| event.message["kind"] == "choose-access"
                && event.message["detail"].as_str().unwrap().contains("fast mode"))
    );
    assert_eq!(
        request(&mut svc, &mut log, json!({"op":"watch"}))["waiting"],
        json!([thread])
    );
    assert!(
        !handle
            .calls()
            .iter()
            .any(|c| matches!(c, RecordedCall::SendPrompt { .. }))
    );
}

#[test]
fn remembered_modes_are_validated_before_saving_settings() {
    let dir = TempDir::new();
    let (mut svc, _, mut log, _) = build_service(&dir, full_capabilities(), None);
    for (id, mode, code) in [
        ("fake", "auto", "invalid-mode"),
        ("fake", "unknown", "invalid-mode"),
        ("missing", "plan", "no-instance"),
    ] {
        let reply = request(
            &mut svc,
            &mut log,
            json!({"op":"set-new-thread","new_thread":{"remembered_modes":{(id):mode}}}),
        );
        assert_eq!(reply["code"], code, "{reply}");
        assert!(svc.settings_snapshot().new_thread.remembered_modes.is_empty());
    }
}

#[test]
fn a_share_that_cannot_survive_restart_is_never_silently_omitted() {
    let dir = TempDir::new();
    let fulcrum = FakeShareFulcrum::start(&dir.0);
    let text = "contents of a private clipboard";
    fulcrum.set_clipboard(
        json!({"reply":"clipboard","empty":false,"mime":"text/plain","text":text,"bytes":text.len(),"truncated":false}),
    );
    fulcrum.grant("pending:abc123", "once");
    let (mut svc, handle, mut log, path) = build_service_with_fulcrum(&dir, full_capabilities(), fulcrum.sock.clone());
    let sent = svc
        .handle_request(
            1,
            false,
            false,
            &json!({
                "op":"send","text":"Summarize my clipboard","mode":"auto",
                "shares":[{"kind":"clipboard","scope":"once","share_thread":"pending:abc123"}]
            }),
            &mut log,
        )
        .reply
        .unwrap();
    let thread = sent["thread"].as_str().unwrap_or_else(|| panic!("{sent}"));
    drive_init_and_session(&mut svc, &handle, &mut log, thread, "session", "ask-first");
    handle.push_event(HarnessEvent::ModeSetFailed {
        thread_id: thread.into(),
        turn: Some(1),
        message: "Auto disabled".into(),
    });
    svc.on_harness_readable(&mut log);
    let db = rusqlite::Connection::open(&path).unwrap();
    let held: String = db
        .query_row("SELECT value FROM meta WHERE key GLOB 'held_access:*'", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert!(!held.contains(text));
    drop(svc);
    let (mut svc, handle, mut log, _) = build_service_with_fulcrum(&dir, full_capabilities(), fulcrum.sock.clone());
    let resumed = request(&mut svc, &mut log, json!({"op":"resume","thread":thread}));
    assert_eq!(resumed["turns"][0]["state"], "failed", "{resumed}");
    assert!(
        resumed["turns"][0]["error"]
            .as_str()
            .unwrap()
            .contains("Attach your Share again")
    );
    assert_eq!(
        db.query_row("SELECT count(*) FROM meta WHERE key GLOB 'held_access:*'", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
    assert!(handle.calls().is_empty());
}

#[test]
fn losing_auto_after_a_live_model_change_holds_only_the_new_message() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    let sent = request(&mut svc, &mut log, json!({"op":"send","text":"First","mode":"auto"}));
    let thread = sent["thread"].as_str().unwrap();
    drive_init_and_session(&mut svc, &handle, &mut log, thread, "s", "auto");
    composer_delegate::drive_turn_prompt(&mut svc, &handle, &mut log, thread, 1);
    finish_turn(&mut svc, &handle, &mut log, thread, 1);
    svc.on_wake(&mut log);
    handle.set_session_model("s", "acme/a");
    handle.push_event(HarnessEvent::CatalogUpdated {
        thread_id: thread.into(),
        catalog: Some(offer()),
        current_model: Some("acme/a".into()),
        current_mode: None,
        effort_changed: false,
    });
    svc.on_harness_readable(&mut log);
    let sent = request(&mut svc, &mut log, json!({"op":"send","thread":thread,"text":"Second"}));
    assert_eq!(sent["reply"], "sent", "{sent}");
    handle.push_event(HarnessEvent::ModeSetFailed {
        thread_id: thread.into(),
        turn: Some(2),
        message: "Auto unavailable with the new Model".into(),
    });
    let effects = svc.on_harness_readable(&mut log);
    assert!(effects.broadcasts.iter().any(|b| b.message["kind"] == "choose-access"));
    assert!(
        !handle
            .calls()
            .iter()
            .any(|c| matches!(c, RecordedCall::SendPrompt { turn: 2, .. }))
    );
}

pub(super) fn refuse_start(
    svc: &mut Service,
    handle: &FakeHarnessHandle,
    log: &mut Log,
    db: &rusqlite::Connection,
    peer: u64,
    model: &str,
    retry: bool,
) -> serde_json::Value {
    let deadline = std::time::Instant::now() + LIMIT;
    let thread = loop {
        for reply in svc.on_wake(log).replies {
            assert_ne!(reply.peer_id, peer, "{}", reply.message);
        }
        if let Ok(thread) = db.query_row(
            "SELECT thread_id FROM turns WHERE origin='assignment' OR thread_id IN (SELECT thread FROM thread_launches)",
            [],
            |row| row.get::<_, String>(0),
        ) {
            break thread;
        }
        assert!(std::time::Instant::now() < deadline, "the harness did not start");
        std::thread::sleep(Duration::from_millis(1));
    };
    for start in 0..=usize::from(retry) {
        drive_harness_start(svc, log, &thread);
        handle.set_session_mode("new", if start == 0 { "ask-first" } else { "auto" });
        handle.set_session_effort(
            "new",
            EffortSelector {
                current: "high".into(),
                options: vec![EffortOption {
                    id: "high".into(),
                    name: "High".into(),
                }],
            },
        );
        handle.buffer_events(&thread, [HarnessEvent::Initialized]);
        svc.on_harness_readable(log);
        let mut catalog = one_model_catalog(model);
        catalog.modes = vec!["ask-first".into(), "auto".into()];
        handle.buffer_events(
            &thread,
            [HarnessEvent::SessionReady {
                thread_id: thread.clone(),
                session_id: "new".into(),
                afresh: false,
                catalog: Some(catalog),
                current_model: Some(model.into()),
            }],
        );
        svc.on_harness_readable(log);
        let calls = handle.calls();
        let checks = calls
            .iter()
            .filter(|call| {
                matches!(call,
                    RecordedCall::SetSessionMode {thread_id, mode, ..}
                        if thread_id == &thread && mode == "auto"
                )
            })
            .count();
        assert_eq!(checks, start + 1, "{calls:?}");
        if retry && start == 0 {
            handle.buffer_events(
                &thread,
                [HarnessEvent::ModeSet {
                    thread_id: thread.clone(),
                    turn: Some(1),
                }],
            );
            svc.on_harness_readable(log);
            handle.buffer_events(&thread, [HarnessEvent::Exited]);
            let effects = svc.on_harness_readable(log);
            assert!(effects.replies.iter().all(|reply| reply.peer_id != peer));
            svc.start_again_after(Duration::from_secs(10), log);
        }
    }
    handle.buffer_events(
        &thread,
        [HarnessEvent::ModeSetFailed {
            thread_id: thread.clone(),
            turn: Some(1),
            message: "Auto disabled by settings.".into(),
        }],
    );
    let effects = svc.on_harness_readable(log);
    let reply = effects
        .replies
        .into_iter()
        .find(|r| r.peer_id == peer)
        .map_or_else(|| project_reply(svc, log, peer), |r| r.message);
    assert!(reply.to_string().contains("Auto disabled by settings."), "{reply}");
    assert!(
        !handle
            .calls()
            .iter()
            .any(|c| matches!(c,RecordedCall::SendPrompt{thread_id,..} if thread_id==&thread))
    );
    reply
}

#[test]
fn a_saved_stop_takes_precedence_over_a_held_access_choice() {
    for (share, shutdown) in [(false, false), (false, true), (true, false), (true, true)] {
        let dir = TempDir::new();
        let fulcrum = FakeShareFulcrum::start(&dir.0);
        let (mut svc, handle, mut log, path) =
            build_service_with_fulcrum(&dir, full_capabilities(), fulcrum.sock.clone());
        let mut send = json!({"op":"send","text":"Read the draft","mode":"auto"});
        if share {
            let text = "A short draft";
            fulcrum.set_clipboard(json!({"reply":"clipboard","empty":false,"mime":"text/plain","text":text,"bytes":text.len(),"truncated":false}));
            fulcrum.grant("pending:abc123", "once");
            send["shares"] = json!([{"kind":"clipboard","scope":"once","share_thread":"pending:abc123"}]);
        }
        let (thread, _) = wait_for_access(&mut svc, &handle, &mut log, send);
        let db = rusqlite::Connection::open(&path).unwrap();
        assert_eq!(db.execute(
            "INSERT INTO meta(key,value) SELECT 'stopping_turn:'||id,'1' FROM turns WHERE thread_id=?1 AND turn_number=1",
            [&thread],
        ).unwrap(), 1);
        if shutdown {
            svc.shutdown(&mut log).unwrap();
        } else {
            drop(svc);
        }
        let (mut svc, handle, mut log, _) = build_service_with_fulcrum(&dir, full_capabilities(), fulcrum.sock.clone());
        let resumed = request(&mut svc, &mut log, json!({"op":"resume","thread":thread}));
        assert_eq!(resumed["turns"][0]["state"], "stopped", "{resumed}");
        assert_eq!(resumed["turns"][0]["requests"][0]["state"], "withdrawn", "{resumed}");
        let marks: i64 = db
            .query_row(
                "SELECT count(*) FROM meta WHERE key GLOB 'held_access:*' OR key GLOB 'stopping_turn:*'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(marks, 0);
        assert!(handle.calls().is_empty());
    }
}

#[test]
fn stop_withdraws_the_choice_and_restart_never_sends_the_message() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    let (thread, id) = waiting(&mut svc, &handle, &mut log);
    let stopped = request(&mut svc, &mut log, json!({"op":"stop","thread":thread}));
    assert_eq!(stopped["reply"], "ok", "{stopped}");
    svc.shutdown(&mut log).unwrap();
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    let stale = request(
        &mut svc,
        &mut log,
        json!({"op":"answer","thread":thread,"request":id,"answer":"remember-plan"}),
    );
    assert_eq!(stale["code"], "no-request", "{stale}");
    assert!(svc.settings_snapshot().new_thread.remembered_modes.is_empty());
    assert!(handle.calls().is_empty());
}

#[test]
fn the_drawer_and_terminal_can_remember_one_offered_mode_before_sending() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    let settings = json!({"op":"set-new-thread","new_thread":{"instance":"fake","model":"acme/a"}});
    let surface =
        |svc: &mut Service, log: &mut Log, frame: &serde_json::Value| svc.handle_request(2, false, false, frame, log);
    assert_eq!(
        surface(&mut svc, &mut log, &settings).reply.unwrap()["code"],
        "unsupported"
    );
    assert_eq!(request(&mut svc, &mut log, settings.clone())["reply"], "new-thread");
    let mut expected = svc.settings_snapshot().new_thread.clone();
    let choice = |mode: &str| json!({"op":"remember-mode","instance":"fake","model":"acme/a","mode":mode});
    let plan = choice("plan");
    assert_eq!(
        surface(&mut svc, &mut log, &plan).reply.unwrap()["code"],
        "invalid-mode"
    );
    assert!(
        surface(&mut svc, &mut log, &json!({"op":"models","instance":"fake"}))
            .reply
            .is_none()
    );
    handle.push_event(HarnessEvent::Initialized);
    svc.on_harness_readable(&mut log);
    let mut catalog = offer();
    catalog.models[0].auto_unavailable = true;
    catalog.forbidden.push("ask-first".into());
    handle.push_event(HarnessEvent::ModelsProbed {
        cwd: common::home_dir(),
        result: Ok(catalog),
    });
    svc.on_harness_readable(&mut log);
    let agent = svc.handle_thread_request(3, false, "t-agent", &plan, &mut log);
    assert_eq!(agent.reply.unwrap()["code"], "invalid-mode");
    let mut other = plan.clone();
    other["model"] = json!("acme/other");
    for frame in [choice("auto"), choice("ask-first"), choice("full-access"), other] {
        let denied = surface(&mut svc, &mut log, &frame).reply.unwrap();
        assert_eq!(denied["code"], "invalid-mode", "{frame} {denied}");
    }
    assert_eq!(svc.settings_snapshot().new_thread, expected);
    let saved = surface(&mut svc, &mut log, &plan);
    let reply = saved.reply.unwrap();
    assert_eq!(reply["reply"], "ok", "{reply}");
    assert!(saved.broadcasts.iter().any(|b| b.message["event"] == "instances"
        && b.message["new_thread"]["remembered_modes"]["fake"] == "plan"));
    expected.remembered_modes.insert("fake".into(), "plan".into());
    assert_eq!(svc.settings_snapshot().new_thread, expected);
    let clear = request(&mut svc, &mut log, settings);
    assert_eq!(clear["reply"], "new-thread", "{clear}");
    assert!(svc.settings_snapshot().new_thread.remembered_modes.is_empty());
    let saved = request(&mut svc, &mut log, plan.clone());
    assert_eq!(saved["reply"], "ok", "{saved}");
    assert_eq!(svc.settings_snapshot().new_thread, expected);
    let agent = svc.handle_thread_request(3, true, "t-agent", &plan, &mut log);
    assert_eq!(agent.reply.unwrap()["code"], "invalid-mode");
}

#[test]
fn a_subagent_callback_can_go_quiet_while_access_still_waits() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, _) = build_with_timeouts(
        &dir,
        full_capabilities(),
        None,
        fake_config(),
        DEFAULT_STOP_TIMEOUT,
        Duration::ZERO,
    );
    let sent = request(&mut svc, &mut log, json!({"op":"send","text":"Check references"}));
    let thread = sent["thread"].as_str().unwrap();
    drive_init_and_session(&mut svc, &handle, &mut log, thread, "book", "ask-first");
    wait_for_project_prompt(&mut svc, &handle, &mut log, thread, 1);
    handle.push_events([task_helper(thread, "working"), task_helper(thread, "done")]);
    svc.on_harness_readable(&mut log);
    finish_turn(&mut svc, &handle, &mut log, thread, 1);
    let sent = request(
        &mut svc,
        &mut log,
        json!({"op":"send","thread":thread,"text":"Compare endings","mode":"auto"}),
    );
    assert_eq!(sent["turn"], 2, "{sent}");
    handle.push_events([
        HarnessEvent::ModeSetFailed {
            thread_id: thread.into(),
            turn: Some(2),
            message: "Auto disabled by settings".into(),
        },
        HarnessEvent::TextChunk {
            thread_id: thread.into(),
            text: "Report.".into(),
        },
    ]);
    svc.on_harness_readable(&mut log);
    svc.on_wake(&mut log);
    let record = request(&mut svc, &mut log, json!({"op":"resume","thread":thread}));
    assert_eq!(record["turns"][1]["answer"], "", "{record}");
    assert_eq!(record["turns"][1]["requests"][0]["state"], "waiting", "{record}");
    assert_eq!(record["turns"][2]["answer"], "Report.", "{record}");
    assert_eq!(record["turns"][2]["state"], "done", "{record}");
}
