mod automatic;
mod captures;
mod history;
mod reviews;
mod starts;

use super::*;

fn assert_continued(handle: &FakeHarnessHandle) {
    let calls = handle.calls();
    assert!(
        calls
            .iter()
            .any(|call| matches!(call, RecordedCall::SendPrompt { turn: 2, text, .. } if text == "continue")),
        "{calls:?}"
    );
}

fn resumed_session(svc: &mut Service, handle: &FakeHarnessHandle, log: &mut Log, thread: &str, effort: &str) {
    start_neon(svc, handle, log, thread, "main", "plan", effort);
    wait_for_project_prompt(svc, handle, log, thread, 2);
    assert_continued(handle);
}

fn start_neon(
    svc: &mut Service,
    handle: &FakeHarnessHandle,
    log: &mut Log,
    thread: &str,
    session: &str,
    mode: &str,
    effort: &str,
) {
    drive_harness_start(svc, log, thread);
    handle.set_session_mode(session, mode);
    handle.set_session_effort(
        session,
        EffortSelector {
            current: effort.into(),
            options: levels(effort),
        },
    );
    handle.push_event(HarnessEvent::Initialized);
    svc.on_harness_readable(log);
    let idle = svc.wait_poll_fds().len();
    handle.push_event(HarnessEvent::SessionReady {
        thread_id: thread.into(),
        session_id: session.into(),
        afresh: false,
        catalog: Some(neon()),
        current_model: Some("org/neon-8".into()),
    });
    svc.on_harness_readable(log);
    finish_checks(svc, log, idle);
}

fn check_offers(svc: &mut Service, log: &mut Log, dir: &TempDir, model: &str, name: &str, effort: &str) {
    let models = json!({"op":"models","cwd":dir.0});
    assert!(svc.handle_request(5, true, false, &models, log).reply.is_none());
    let reply = project_reply(svc, log, 5);
    assert_eq!(reply["default"], model);
    assert_eq!(reply["models"][0]["name"], name);
    let efforts = json!({"op":"efforts","cwd":dir.0,"model":model});
    assert!(svc.handle_request(6, true, false, &efforts, log).reply.is_none());
    assert_eq!(project_reply(svc, log, 6)["efforts"][0]["id"], effort);
}

fn read_neon(svc: &mut Service, handle: &FakeHarnessHandle, log: &mut Log, cwd: &TempDir) {
    read_catalog(svc, handle, log, cwd.0.to_str().unwrap(), "org/neon-8", "high");
}

fn saved_project_thread(dir: &TempDir, book: &TempDir, cwd: &TempDir) -> String {
    let (mut svc, handle, mut log, _) = build_service(dir, full_capabilities(), None);
    register(&mut svc, &mut log, book);
    let caller = Caller::start(&mut svc, &handle, &mut log, cwd);
    read_neon(&mut svc, &handle, &mut log, cwd);
    finish_turn(&mut svc, &handle, &mut log, &caller.thread, 1);
    caller.thread
}

fn send_reply(svc: &mut Service, log: &mut Log, request: &Value) -> Value {
    svc.handle_request(4, true, false, request, log)
        .reply
        .unwrap_or_else(|| project_reply(svc, log, 4))
}

#[test]
fn a_project_can_queue_a_second_reviewed_message_before_the_harness_confirms_configured_access() {
    let dir = TempDir::new();
    let book = TempDir::new();
    let config = HarnessConfig {
        kind: HarnessKind::Codex,
        ..fake_config()
    };
    let (mut svc, handle, mut log, _) = build_with_config(&dir, full_capabilities(), None, config);
    let project = register(&mut svc, &mut log, &book);
    let idle = svc.wait_poll_fds().len();
    let models = json!({"op":"models","cwd":book.0});
    assert!(svc.handle_request(1, true, false, &models, &mut log).reply.is_none());
    finish_checks(&mut svc, &mut log, idle);
    handle.push_event(HarnessEvent::Initialized);
    assert!(svc.on_harness_readable(&mut log).replies.is_empty());
    finish_checks(&mut svc, &mut log, idle);
    let catalog = ModelCatalog {
        access_source: Some(crowbar_protocol::lever::AccessSource::User),
        modes: vec!["read-only".into(), "unrestricted".into()],
        ..one_model_catalog("writer")
    };
    handle.push_event(HarnessEvent::ModelsProbed {
        cwd: book.0.to_str().unwrap().into(),
        result: Ok(catalog),
    });
    let offer = &project_replies(&mut svc, &mut log, 1)[0].message;
    assert_eq!(offer["modes"][0]["id"], "read-only", "{offer}");
    let first = |key: &str, mode: &str| {
        json!({
            "op":"send","project":project,"conversation":project,"cwd":book.0,
            "draft_key":key,"text":key,"expected_mode":mode
        })
    };
    let stale = send_reply(&mut svc, &mut log, &first("Review", "unrestricted"));
    assert_eq!(stale["code"], "invalid-mode", "{stale}");
    let sent = send_reply(&mut svc, &mut log, &first("Review", "read-only"));
    assert_eq!(sent["reply"], "sent", "{sent}");
    let second = svc.handle_request(5, true, false, &first("Continue", "read-only"), &mut log);
    assert!(second.reply.is_none());
    let queued = &project_replies(&mut svc, &mut log, 1)[0];
    assert_eq!(queued.peer_id, 5);
    assert_eq!(queued.message["reply"], "queued", "{}", queued.message);
    assert_eq!(sent["thread"], queued.message["thread"]);
    assert_eq!(queued.subscribe.as_deref(), sent["thread"].as_str());
    let list = send_reply(&mut svc, &mut log, &json!({"op":"list"}));
    assert_eq!(list["threads"].as_array().unwrap().len(), 1);
    assert_eq!(list["threads"][0]["mode"], "read-only");
    assert_eq!(list["threads"][0]["queued"], true);
}

#[test]
fn targets_only_show_saved_models_and_efforts_for_the_verified_parent_folder() {
    let dir = TempDir::new();
    let book = TempDir::new();
    let chapter = TempDir(book.0.join("Chapter"));
    std::fs::create_dir(&chapter.0).unwrap();
    let thread = saved_project_thread(&dir, &book, &chapter);
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    let request = json!({"op":"delegate-targets","thread":thread,"instance":"fake"});
    let mut targets = || send_reply(&mut svc, &mut log, &request)["targets"][0].clone();
    let before = targets();
    assert_eq!(
        before["models"],
        json!([{"id":"org/neon-8","efforts":["high"]}]),
        "{before}"
    );
    replace_project(&dir, &chapter);
    let stale = targets();
    assert_eq!(stale["models"], json!([]), "{stale}");
    assert_eq!(stale["status"], "catalog-unknown");
    std::fs::remove_dir(&chapter.0).unwrap();
    std::fs::rename(dir.0.join("Original"), &chapter.0).unwrap();
    assert_eq!(targets(), before);
    replace_project(&dir, &book);
    assert_eq!(targets()["status"], "project-unavailable");
    assert_eq!(handle.spawns(), 0);
}

#[test]
fn an_existing_send_ignores_restored_efforts_for_a_replaced_subfolder() {
    let dir = TempDir::new();
    let book = TempDir::new();
    let chapter = TempDir(book.0.join("Chapter"));
    std::fs::create_dir(&chapter.0).unwrap();
    let thread = saved_project_thread(&dir, &book, &chapter);
    replace_project(&dir, &chapter);
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    let request = json!({"op":"send","thread":thread,"text":"continue","effort":"low"});
    let sent = send_reply(&mut svc, &mut log, &request);
    assert_eq!(sent["reply"], "sent", "{sent}");
    assert_eq!(sent["turn"], 2);
    resumed_session(&mut svc, &handle, &mut log, &thread, "low");
    assert!(handle.calls().contains(&RecordedCall::EnsureSession {
        thread_id: thread.clone(),
        turn: 2,
        cwd: chapter.0.to_str().unwrap().into(),
        existing_session_id: Some("main".into()),
    }));
    check_offers(&mut svc, &mut log, &chapter, "org/neon-8", "Neon 8", "low");
    assert_eq!(handle.spawns(), 1);
}

#[test]
fn an_existing_send_checks_modes_and_models_in_the_current_subfolder_of_a_project() {
    let dir = TempDir::new();
    let book = TempDir::new();
    let chapter = TempDir(book.0.join("Chapter"));
    std::fs::create_dir(&chapter.0).unwrap();
    let alias = TempDir(dir.0.join("Current"));
    point_to(&alias, &book);
    let thread = saved_project_thread(&dir, &book, &alias);
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    let mode = json!({"op":"send","thread":thread,"text":"continue","mode":"full-access"});
    let mut model = json!({"op":"send","thread":thread,"text":"continue","instance":"fake","model":"revised"});
    assert_eq!(send_reply(&mut svc, &mut log, &mode)["code"], "invalid-mode");
    assert_eq!(send_reply(&mut svc, &mut log, &model)["code"], "invalid-model");
    assert_eq!(handle.spawns(), 0);
    point_to(&alias, &chapter);
    model["mode"] = mode["mode"].clone();
    let sent = send_reply(&mut svc, &mut log, &model);
    assert_eq!(sent["reply"], "sent", "{sent}");
    assert_eq!(sent["turn"], 2);
    assert_eq!(handle.spawns(), 1);
}

#[test]
fn an_existing_send_rechecks_the_project_after_loading_history_without_offers() {
    let dir = TempDir::new();
    let book = TempDir::new();
    let cwd = book.0.to_str().unwrap();
    let (mut svc, handle, mut log, path) = build_service(&dir, full_capabilities(), None);
    register(&mut svc, &mut log, &book);
    let thread = "discovered";
    Store::open(&path, unix_now())
        .unwrap()
        .create_discovered_thread(thread, "Existing", cwd, "fake", "Fake", "old", "plan", 1, 1)
        .unwrap();
    let request = json!({"op":"send","thread":thread,"text":"continue"});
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
    assert!(handle.take_calls().is_empty());
}

#[test]
fn a_resumed_project_session_updates_saved_models_and_efforts() {
    let dir = TempDir::new();
    let book = TempDir::new();
    let alias = TempDir(dir.0.join("Current"));
    point_to(&alias, &book);
    let thread = saved_project_thread(&dir, &book, &alias);
    {
        let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
        let request = json!({"op":"send","thread":thread,"text":"continue"});
        let sent = send_reply(&mut svc, &mut log, &request);
        assert_eq!(sent["reply"], "sent", "{sent}");
        resumed_session(&mut svc, &handle, &mut log, &thread, "high");
        handle.set_session_effort(
            "main",
            EffortSelector {
                current: "low".into(),
                options: levels("low"),
            },
        );
        handle.push_event(HarnessEvent::CatalogUpdated {
            thread_id: thread.clone(),
            catalog: Some(one_model_catalog("revised")),
            current_model: Some("revised".into()),
            current_mode: None,
            effort_changed: true,
        });
        svc.on_harness_readable(&mut log);
        check_offers(&mut svc, &mut log, &alias, "revised", "revised", "low");
        assert_eq!(handle.spawns(), 1);
        finish_turn(&mut svc, &handle, &mut log, &thread, 2);
    }
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    check_offers(&mut svc, &mut log, &alias, "revised", "revised", "low");
    assert_eq!(handle.spawns(), 0);
}

#[test]
fn switching_a_live_thread_keeps_the_new_sessions_offers_in_its_project() {
    let dir = TempDir::new();
    let book = TempDir::new();
    let target = HarnessInstanceConfig {
        id: "target".into(),
        name: "Target".into(),
        ..instance()
    };
    {
        let (mut svc, handle, mut log) = with_version(&dir, "2.4.1", vec![target.clone(), instance()]);
        settle_instances(&mut svc, &mut log);
        register(&mut svc, &mut log, &book);
        read_neon(&mut svc, &handle, &mut log, &book);
        let caller = Caller::start(&mut svc, &handle, &mut log, &book);
        finish_turn(&mut svc, &handle, &mut log, &caller.thread, 1);
        let request = json!({"op":"send","thread":caller.thread,"instance":"target","text":"continue"});
        assert!(svc.handle_request(4, true, false, &request, &mut log).reply.is_none());
        let sent = project_reply(&mut svc, &mut log, 4);
        assert_eq!(sent["reply"], "sent", "{sent}");
        resumed_session(&mut svc, &handle, &mut log, &caller.thread, "low");
        assert!(handle.calls().contains(&RecordedCall::Stopped));
    }
    let (mut svc, handle, mut log) = with_version(&dir, "2.4.1", vec![target, instance()]);
    settle_instances(&mut svc, &mut log);
    check_offers(&mut svc, &mut log, &book, "org/neon-8", "Neon 8", "low");
    assert_eq!(handle.spawns(), 0);
}

#[test]
fn registering_the_first_project_reopens_an_unchecked_session_in_the_verified_folder() {
    for prior_offers in [false, true] {
        let dir = TempDir::new();
        let original = TempDir::new();
        let book = TempDir::new();
        let chapter = TempDir(book.0.join("Chapter"));
        std::fs::create_dir(&chapter.0).unwrap();
        let alias = TempDir(dir.0.join("Current"));
        point_to(&alias, &original);
        let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
        let caller = Caller::start(&mut svc, &handle, &mut log, &alias);
        if prior_offers {
            offer_neon(&mut svc, &handle, &mut log, &caller);
        }
        let idle = svc.wait_poll_fds().len();
        point_to(&alias, &chapter);
        register(&mut svc, &mut log, &book);
        finish_checks(&mut svc, &mut log, idle);
        finish_turn(&mut svc, &handle, &mut log, &caller.thread, 1);
        handle.take_calls();
        let send = json!({"op":"send","thread":caller.thread,"text":"continue"});
        assert!(svc.handle_request(4, true, false, &send, &mut log).reply.is_none());
        let reply = project_reply(&mut svc, &mut log, 4);
        assert_eq!(reply["turn"], 2, "{reply}");
        assert!(handle.calls().contains(&RecordedCall::Stopped));
        assert!(
            !handle
                .calls()
                .iter()
                .any(|call| matches!(call, RecordedCall::SendPrompt { .. }))
        );
        resumed_session(&mut svc, &handle, &mut log, &caller.thread, "low");
        assert!(handle.calls().contains(&RecordedCall::EnsureSession {
            thread_id: caller.thread.clone(),
            turn: 2,
            cwd: alias.0.to_str().unwrap().into(),
            existing_session_id: Some("main".into()),
        }));
        check_offers(&mut svc, &mut log, &alias, "org/neon-8", "Neon 8", "low");
        finish_turn(&mut svc, &handle, &mut log, &caller.thread, 2);
        handle.take_calls();
        replace_project(&dir, &chapter);
        assert_eq!(send_reply(&mut svc, &mut log, &send)["code"], "project-error");
        assert!(handle.take_calls().is_empty());
    }
}

#[test]
fn registering_a_project_preserves_a_helper_still_using_the_unchecked_session() {
    let dir = TempDir::new();
    let book = TempDir::new();
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    let caller = Caller::start(&mut svc, &handle, &mut log, &book);
    handle.push_event(task_helper(&caller.thread, "working"));
    svc.on_harness_readable(&mut log);
    let idle = svc.wait_poll_fds().len();
    register(&mut svc, &mut log, &book);
    finish_checks(&mut svc, &mut log, idle);
    finish_turn(&mut svc, &handle, &mut log, &caller.thread, 1);
    handle.take_calls();
    let send = json!({"op":"send","thread":caller.thread,"text":"continue"});
    let reply = send_reply(&mut svc, &mut log, &send);
    assert_eq!(reply["code"], "working", "{reply}");
    assert!(handle.take_calls().is_empty());
    handle.push_event(task_helper(&caller.thread, "done"));
    svc.on_harness_readable(&mut log);
    assert_eq!(send_reply(&mut svc, &mut log, &send)["reply"], "sent");
    assert!(handle.calls().contains(&RecordedCall::Stopped));
}

#[test]
fn a_newly_registered_project_cannot_be_replaced_under_an_unchecked_session() {
    let dir = TempDir::new();
    let book = TempDir::new();
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    let caller = Caller::start(&mut svc, &handle, &mut log, &book);
    let idle = svc.wait_poll_fds().len();
    register(&mut svc, &mut log, &book);
    finish_checks(&mut svc, &mut log, idle);
    finish_turn(&mut svc, &handle, &mut log, &caller.thread, 1);
    replace_project(&dir, &book);
    handle.take_calls();
    let send = json!({"op":"send","thread":caller.thread,"text":"continue"});
    let reply = send_reply(&mut svc, &mut log, &send);
    assert_eq!(reply["code"], "project-error", "{reply}");
    assert!(handle.take_calls().is_empty());
}

#[test]
fn a_detached_session_cannot_start_in_a_replaced_project_after_a_move() {
    let dir = TempDir::new();
    let book = TempDir::new();
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    let caller = Caller::start(&mut svc, &handle, &mut log, &dir);
    finish_turn(&mut svc, &handle, &mut log, &caller.thread, 1);
    let moved = json!({"op":"make-project","thread":caller.thread,"path":book.0});
    assert_eq!(send_reply(&mut svc, &mut log, &moved)["reply"], "project-made");
    assert!(
        handle
            .take_calls()
            .iter()
            .any(|call| matches!(call, RecordedCall::DetachSession { .. }))
    );
    replace_project(&dir, &book);
    let send = json!({"op":"send","thread":caller.thread,"text":"continue"});
    let reply = send_reply(&mut svc, &mut log, &send);
    assert_eq!(reply["code"], "project-error", "{reply}");
    assert!(handle.take_calls().is_empty());
}

#[test]
fn an_idle_session_without_offers_rechecks_the_working_folder_before_changing_choices() {
    for kind in [HarnessKind::Acp, HarnessKind::ClaudeCode] {
        idle_session_choices(kind);
    }
}

fn idle_session_choices(kind: HarnessKind) {
    let dir = TempDir::new();
    let book = TempDir::new();
    let chapter = TempDir(book.0.join("Chapter"));
    std::fs::create_dir(&chapter.0).unwrap();
    let config = HarnessConfig { kind, ..fake_config() };
    let (mut svc, handle, mut log, _) = build_with_config(&dir, full_capabilities(), None, config);
    register(&mut svc, &mut log, &book);
    let caller = Caller::start(&mut svc, &handle, &mut log, &chapter);
    finish_turn(&mut svc, &handle, &mut log, &caller.thread, 1);
    replace_project(&dir, &chapter);
    handle.take_calls();
    for request in [
        json!({"op":"set-model","thread":caller.thread,"model":"example"}),
        json!({"op":"set-mode","thread":caller.thread,"mode":"ask-first"}),
        json!({"op":"set-effort","thread":caller.thread,"effort":"low"}),
    ] {
        let result = svc.handle_request(4, true, false, &request, &mut log);
        assert!(handle.calls().is_empty(), "{:?}", handle.calls());
        let reply = result.reply.unwrap_or_else(|| project_reply(&mut svc, &mut log, 4));
        assert_eq!(reply["code"], "project-error", "{reply}");
    }
    assert!(handle.calls().is_empty());
    std::fs::remove_dir(&chapter.0).unwrap();
    std::fs::rename(dir.0.join("Original"), &chapter.0).unwrap();
    let send = json!({"op":"send","thread":caller.thread,"text":"continue"});
    assert_eq!(send_reply(&mut svc, &mut log, &send)["turn"], 2);
    wait_for_project_prompt(&mut svc, &handle, &mut log, &caller.thread, 2);
    assert_continued(&handle);
}

#[test]
fn a_live_session_cannot_move_its_offers_into_a_replaced_working_folder() {
    let dir = TempDir::new();
    let book = TempDir::new();
    let chapter = TempDir(book.0.join("Chapter"));
    std::fs::create_dir(&chapter.0).unwrap();
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    register(&mut svc, &mut log, &book);
    let caller = Caller::start(&mut svc, &handle, &mut log, &chapter);
    offer_neon(&mut svc, &handle, &mut log, &caller);
    let idle = svc.wait_poll_fds().len();
    finish_turn(&mut svc, &handle, &mut log, &caller.thread, 1);
    finish_checks(&mut svc, &mut log, idle);
    replace_project(&dir, &chapter);
    read_catalog(&mut svc, &handle, &mut log, chapter.0.to_str().unwrap(), "fresh", "low");
    handle.take_calls();
    let send = json!({"op":"send","thread":caller.thread,"text":"continue"});
    assert!(svc.handle_request(4, true, false, &send, &mut log).reply.is_none());
    let reply = project_reply(&mut svc, &mut log, 4);
    assert_eq!(reply["code"], "project-error", "{reply}");
    assert!(handle.take_calls().is_empty());
    offer_neon(&mut svc, &handle, &mut log, &caller);
    check_offers(&mut svc, &mut log, &chapter, "fresh", "fresh", "low");
}

#[test]
fn stopping_an_existing_send_during_the_folder_check_leaves_the_thread_idle() {
    let dir = TempDir::new();
    let book = TempDir::new();
    let thread = saved_project_thread(&dir, &book, &book);
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    let idle = svc.wait_poll_fds().len();
    let send = json!({"op":"send","thread":thread,"text":"wait"});
    for stop in [json!({"op":"stop","thread":thread}), json!({"op":"stop-all"})] {
        assert!(svc.handle_request(4, true, false, &send, &mut log).reply.is_none());
        assert_eq!(
            svc.handle_request(5, true, false, &stop, &mut log).reply.unwrap()["reply"],
            "ok"
        );
        let replies = svc.take_peer_replies();
        assert_eq!(replies.len(), 1, "{stop}");
        assert_eq!(replies[0].peer_id, 4);
        assert_eq!(replies[0].message["code"], "refused");
        finish_checks(&mut svc, &mut log, idle);
        assert_eq!(handle.spawns(), 0);
    }
    assert!(svc.handle_request(4, true, false, &send, &mut log).reply.is_none());
    assert_eq!(project_reply(&mut svc, &mut log, 4)["turn"], 2);
}

#[test]
fn continuing_in_the_home_directory_needs_no_project_check() {
    for kind in [HarnessKind::Acp, HarnessKind::ClaudeCode] {
        let dir = TempDir::new();
        let book = TempDir::new();
        let config = HarnessConfig { kind, ..fake_config() };
        let thread = {
            let (mut svc, handle, mut log, _) = build_with_config(&dir, full_capabilities(), None, config.clone());
            register(&mut svc, &mut log, &book);
            let start = json!({"op":"send","text":"begin","mode":"plan"});
            let sent = send_reply(&mut svc, &mut log, &start);
            assert_eq!(sent["reply"], "sent", "{sent}");
            let thread = sent["thread"].as_str().unwrap();
            drive_init_and_session(&mut svc, &handle, &mut log, thread, "main", "plan");
            finish_turn(&mut svc, &handle, &mut log, thread, 1);
            thread.to_owned()
        };
        let (mut svc, _, mut log, _) = build_with_config(&dir, full_capabilities(), None, config);
        let request = json!({"op":"send","thread":thread,"text":"continue"});
        let sent = svc.handle_request(4, true, false, &request, &mut log).reply.unwrap();
        assert_eq!(sent["turn"], 2, "{kind:?} gave {sent}");
    }
}

#[test]
fn continuing_with_a_home_catalog_checks_the_project_without_probing_for_models() {
    for replaced in [false, true] {
        let dir = TempDir::new();
        let book = TempDir::new();
        let config = HarnessConfig {
            kind: HarnessKind::ClaudeCode,
            ..fake_config()
        };
        let (mut svc, handle, mut log, _) = build_with_config(&dir, full_capabilities(), None, config.clone());
        register(&mut svc, &mut log, &book);
        let caller = Caller::start(&mut svc, &handle, &mut log, &book);
        finish_turn(&mut svc, &handle, &mut log, &caller.thread, 1);
        drop(svc);
        if replaced {
            replace_project(&dir, &book);
        }
        let (mut svc, handle, mut log, _) = build_with_config(&dir, full_capabilities(), None, config);
        let request = json!({"op":"send","thread":caller.thread,"text":"continue"});
        assert!(svc.handle_request(4, true, false, &request, &mut log).reply.is_none());
        assert_eq!(handle.spawns(), 0);
        let reply = project_reply(&mut svc, &mut log, 4);
        if replaced {
            assert_eq!(reply["code"], "project-error", "{reply}");
            assert_eq!(handle.spawns(), 0);
        } else {
            assert_eq!(reply["turn"], 2, "{reply}");
            resumed_session(&mut svc, &handle, &mut log, &caller.thread, "low");
            assert!(!handle.calls().iter().any(|call| matches!(
                call,
                RecordedCall::ProbeModels { .. } | RecordedCall::ProbeEfforts { .. }
            )));
        }
    }
}

#[test]
fn a_thread_send_still_cannot_choose_access_or_lift_a_stop_after_a_folder_check() {
    let dir = TempDir::new();
    let book = TempDir::new();
    let thread = saved_project_thread(&dir, &book, &book);
    let (mut svc, handle, mut log, path) = build_service(&dir, full_capabilities(), None);
    stop_with_hourly_wait(&mut svc, &mut log, &path, &thread);
    let access = json!({"op":"send","thread":thread,"text":"continue","mode":"full-access"});
    let refused = svc
        .handle_thread_request(4, true, &thread, &access, &mut log)
        .reply
        .unwrap();
    assert_eq!(refused["code"], "invalid-mode", "{refused}");
    assert_eq!(handle.spawns(), 0);
    let request = json!({"op":"send","thread":thread,"text":"continue"});
    assert!(
        svc.handle_thread_request(4, true, &thread, &request, &mut log)
            .reply
            .is_none()
    );
    let replies = project_replies(&mut svc, &mut log, 1);
    assert_eq!(replies[0].peer_id, 4);
    assert!(replies[0].subscribe.is_none());
    assert_eq!(replies[0].message["reply"], "sent", "{}", replies[0].message);
    assert_eq!(first_wait_held(&mut svc, &mut log), "stop");
}

#[test]
fn a_busy_project_rejects_choices_before_reading_offers_and_keeps_steering_and_queueing() {
    let dir = TempDir::new();
    let book = TempDir::new();
    let (mut svc, handle, mut log, caller) = in_project(&dir, &book);
    let thread = caller.thread;
    read_neon(&mut svc, &handle, &mut log, &book);
    handle.set_session_model("main", "org/neon-8");
    handle.push_event(HarnessEvent::CatalogUpdated {
        thread_id: thread.clone(),
        catalog: None,
        current_model: Some("org/neon-8".into()),
        current_mode: None,
        effort_changed: false,
    });
    svc.on_harness_readable(&mut log);
    handle.take_calls();
    let idle = svc.wait_poll_fds().len();
    for request in [
        json!({"op":"set-model","thread":thread,"model":"absent"}),
        json!({"op":"set-effort","thread":thread,"effort":"low"}),
    ] {
        let reply = svc.handle_request(4, true, false, &request, &mut log).reply.unwrap();
        assert_eq!(reply["code"], "working", "{reply}");
    }
    assert_eq!(svc.wait_poll_fds().len(), idle);
    assert!(handle.take_calls().is_empty());
    let send = json!({"op":"send","thread":thread,"text":"continue"});
    let saved = svc.handle_request(5, true, false, &send, &mut log).reply.unwrap();
    assert_eq!(saved["state"], "steering", "{saved}");
    let steer = handle
        .take_calls()
        .into_iter()
        .find_map(|call| match call {
            RecordedCall::Steer { steer, .. } => Some(steer),
            _ => None,
        })
        .unwrap();
    handle.push_event(HarnessEvent::SteerAnswered {
        steer,
        taken: Err("busy".into()),
    });
    let refused = &svc.on_harness_readable(&mut log).broadcasts[0].message;
    assert_eq!(refused["queued"], saved["queued"], "{refused}");
    assert_eq!(refused["state"], "queued", "{refused}");
    finish_turn(&mut svc, &handle, &mut log, &thread, 1);
    finish_checks(&mut svc, &mut log, idle);
    assert_continued(&handle);
}

#[test]
fn a_private_message_can_queue_while_codex_confirms_the_configured_workspace_access() {
    for (mode, private_first) in [
        ("workspace-write", true),
        ("workspace-write", false),
        ("read-only", false),
    ] {
        check_configured_private_queue(mode, private_first);
    }
}

fn check_configured_private_queue(initial: &str, private_first: bool) {
    use std::os::unix::fs::PermissionsExt;

    let dir = TempDir::new();
    let runtime = TempDir::mounted();
    std::fs::set_permissions(&runtime.0, std::fs::Permissions::from_mode(0o700)).unwrap();
    let config = HarnessConfig {
        kind: HarnessKind::Codex,
        ..fake_config()
    };
    let (mut svc, handle, mut log, _) = build_with_config(&dir, full_capabilities(), None, config);
    svc.set_secret_runtime_dir_for_test(runtime.0.clone());
    let idle = svc.wait_poll_fds().len();
    let models = json!({"op":"models","cwd":dir.0});
    assert!(svc.handle_request(1, true, false, &models, &mut log).reply.is_none());
    finish_checks(&mut svc, &mut log, idle);
    handle.push_event(HarnessEvent::Initialized);
    assert!(svc.on_harness_readable(&mut log).replies.is_empty());
    finish_checks(&mut svc, &mut log, idle);
    handle.push_event(HarnessEvent::ModelsProbed {
        cwd: dir.0.to_str().unwrap().into(),
        result: Ok(ModelCatalog {
            access_source: Some(crowbar_protocol::lever::AccessSource::User),
            modes: vec![initial.into()],
            ..one_model_catalog("writer")
        }),
    });
    let offer = &project_replies(&mut svc, &mut log, 1)[0].message;
    assert_eq!(offer["modes"][0]["id"], initial, "{offer}");
    let private = json!({"Key":"sample-private"});
    let mut first = json!({"op":"send","cwd":dir.0,"text":"Check"});
    if private_first {
        first["secrets"] = private.clone();
    }
    let sent = send_reply(&mut svc, &mut log, &first);
    assert_eq!(sent["reply"], "sent", "{sent}");
    let thread = &sent["thread"];
    let send = json!({"op":"send","thread":thread,"text":"Next","secrets":private});
    let queued = send_reply(&mut svc, &mut log, &send);
    if initial == "read-only" {
        assert_eq!(queued["code"], "refused", "{queued}");
    } else {
        assert_eq!(queued["reply"], "queued", "{queued}");
    }
    let list = send_reply(&mut svc, &mut log, &json!({"op":"list"}));
    assert_eq!(
        list["threads"][0]["mode"],
        crowbar_protocol::lever::CONFIGURED_ACCESS,
        "{list}"
    );
}
