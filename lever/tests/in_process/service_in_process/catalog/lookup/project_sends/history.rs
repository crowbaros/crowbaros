use super::*;

fn discovered(dir: &TempDir, cwd: &TempDir) {
    Store::open(&dir.0.join("lever.db"), unix_now())
        .unwrap()
        .create_discovered_thread(
            "external",
            "Existing",
            cwd.0.to_str().unwrap(),
            Some("fake"),
            Some("Fake"),
            "old",
            "plan",
            1,
            1,
        )
        .unwrap();
}

fn load_history(svc: &mut Service, handle: &FakeHarnessHandle, log: &mut Log, cwd: &TempDir, request: Value) {
    assert!(svc.handle_request(4, true, false, &request, log).reply.is_none());
    drive_harness_start(svc, log, "external");
    handle.push_event(HarnessEvent::Initialized);
    svc.on_harness_readable(log);
    assert!(handle.take_calls().contains(&RecordedCall::LoadSessionHistory {
        thread_id: "external".into(),
        session_id: "old".into(),
        cwd: cwd.0.to_str().unwrap().into(),
    }));
    handle.set_session_mode("old", "plan");
    handle.set_session_effort(
        "old",
        EffortSelector {
            current: "low".into(),
            options: levels("low"),
        },
    );
    handle.push_event(HarnessEvent::HistoryLoaded {
        thread_id: "external".into(),
        history: SessionHistory {
            model: Some("org/neon-8".into()),
            ..Default::default()
        },
        catalog: Some(neon()),
    });
}

#[test]
fn resuming_an_external_session_keeps_its_history_and_live_offers_in_the_checked_folder() {
    let dir = TempDir::new();
    let book = TempDir::new();
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    register(&mut svc, &mut log, &book);
    read_neon(&mut svc, &handle, &mut log, &book);
    discovered(&dir, &book);
    load_history(
        &mut svc,
        &handle,
        &mut log,
        &book,
        json!({"op":"resume","thread":"external"}),
    );
    let replies = project_replies(&mut svc, &mut log, 1);
    assert_eq!(replies[0].subscribe.as_deref(), Some("external"));
    assert_eq!(replies[0].message["reply"], "resumed");
    check_offers(&mut svc, &mut log, &book, "org/neon-8", "Neon 8", "low");
    handle.push_event(HarnessEvent::CatalogUpdated {
        thread_id: "external".into(),
        catalog: Some(one_model_catalog("revised")),
        current_model: Some("revised".into()),
        current_mode: None,
        effort_changed: true,
    });
    svc.on_harness_readable(&mut log);
    let sent = send_reply(
        &mut svc,
        &mut log,
        &json!({"op":"send","thread":"external","text":"continue"}),
    );
    assert_eq!(sent["reply"], "sent", "{sent}");
    assert!(
        matches!(handle.take_calls().as_slice(), [RecordedCall::SendPrompt { session_id, .. }] if session_id == "old")
    );
    drop(svc);
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    check_offers(&mut svc, &mut log, &book, "revised", "revised", "low");
    assert_eq!(handle.spawns(), 0);
}

#[test]
fn a_send_cannot_rebind_a_loaded_external_session_to_a_replaced_subfolder() {
    let dir = TempDir::new();
    let book = TempDir::new();
    let chapter = TempDir(book.0.join("Chapter"));
    std::fs::create_dir(&chapter.0).unwrap();
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    register(&mut svc, &mut log, &book);
    discovered(&dir, &chapter);
    load_history(
        &mut svc,
        &handle,
        &mut log,
        &chapter,
        json!({"op":"resume","thread":"external"}),
    );
    replace_project(&dir, &chapter);
    assert_eq!(project_replies(&mut svc, &mut log, 1)[0].message["reply"], "resumed");
    let reply = send_reply(
        &mut svc,
        &mut log,
        &json!({"op":"send","thread":"external","text":"continue"}),
    );
    assert_eq!(reply["code"], "project-error", "{reply}");
    assert!(handle.take_calls().is_empty());
}

#[test]
fn changing_harness_imports_offers_from_the_history_source_even_without_a_target_catalog() {
    let dir = TempDir::new();
    let book = TempDir::new();
    let target = HarnessInstanceConfig {
        id: "target".into(),
        name: "Target".into(),
        ..instance()
    };
    let (mut svc, handle, mut log) = with_version(&dir, "2.4.1", vec![instance(), target]);
    settle_instances(&mut svc, &mut log);
    register(&mut svc, &mut log, &book);
    read_neon(&mut svc, &handle, &mut log, &book);
    discovered(&dir, &book);
    let request = json!({"op":"set-model","thread":"external","instance":"target","model":"example"});
    load_history(&mut svc, &handle, &mut log, &book, request);
    assert!(svc.on_harness_readable(&mut log).replies.is_empty());
    check_offers(&mut svc, &mut log, &book, "org/neon-8", "Neon 8", "low");
}

#[test]
fn a_disconnected_reader_or_replaced_project_cannot_start_a_history_load() {
    let dir = TempDir::new();
    let book = TempDir::new();
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    register(&mut svc, &mut log, &book);
    discovered(&dir, &book);
    let idle = svc.wait_poll_fds().len();
    let request = json!({"op":"resume","thread":"external"});
    assert!(svc.handle_request(4, true, false, &request, &mut log).reply.is_none());
    svc.on_peer_gone(4);
    finish_checks(&mut svc, &mut log, idle);
    assert_eq!(handle.spawns(), 0);
    replace_project(&dir, &book);
    let reply = send_reply(&mut svc, &mut log, &request);
    assert_eq!(reply["code"], "project-error", "{reply}");
    assert_eq!(handle.spawns(), 0);
}
