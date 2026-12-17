use super::*;

fn reviewer(dir: &TempDir, book: &TempDir, chapter: &TempDir) -> (Service, FakeHarnessHandle, Log, String) {
    let config = HarnessConfig {
        kind: HarnessKind::Codex,
        ..fake_config()
    };
    let (mut svc, handle, mut log, _) = build_with_config(dir, full_capabilities(), None, config);
    register(&mut svc, &mut log, book);
    let start = json!({"op":"send","text":"Check this chapter","cwd":chapter.0,"mode":"read-only+never"});
    let sent = send_reply(&mut svc, &mut log, &start);
    assert_eq!(sent["reply"], "sent", "{sent}");
    let parent = sent["thread"].as_str().unwrap();
    drive_init_and_session(&mut svc, &handle, &mut log, parent, "main", "read-only+never");
    handle.push_event(HarnessEvent::AccessChanged {
        thread_id: parent.into(),
        session_id: Some("main".into()),
        mode: "read-only+never".into(),
        configured: "read-only".into(),
    });
    svc.on_harness_readable(&mut log);
    handle.take_calls();
    read_neon(&mut svc, &handle, &mut log, chapter);
    let review = json!({"op":"review","thread":parent,"turn":1,"key":"chapter","instance":"fake",
        "model":"org/neon-8","effort":"high","brief":"Check the ending."});
    let assigned = send_reply(&mut svc, &mut log, &review);
    assert_eq!(assigned["reply"], "review-accepted", "{assigned}");
    let child = assigned["child"].as_str().unwrap();
    drive_harness_start(&mut svc, &mut log, child);
    handle.push_event(HarnessEvent::Initialized);
    svc.on_harness_readable(&mut log);
    assert!(handle.take_calls().contains(&RecordedCall::EnsureSession {
        thread_id: child.into(),
        cwd: chapter.0.to_str().unwrap().into(),
        turn: 1,
        existing_session_id: None,
    }));
    (svc, handle, log, child.to_owned())
}

fn ready(svc: &mut Service, handle: &FakeHarnessHandle, log: &mut Log, child: &str, catalog: ModelCatalog) {
    handle.set_session_mode("review", "read-only+never");
    let mut options = levels("low");
    options.extend(levels("high"));
    handle.set_session_effort(
        "review",
        EffortSelector {
            current: "high".into(),
            options,
        },
    );
    handle.push_event(HarnessEvent::SessionReady {
        thread_id: child.into(),
        session_id: "review".into(),
        afresh: false,
        catalog: Some(catalog),
        current_model: Some("org/neon-8".into()),
    });
    svc.on_harness_readable(log);
    let idle = svc.wait_poll_fds().len();
    svc.on_wake(log);
    finish_checks(svc, log, idle);
}

#[test]
fn a_reviewer_refreshes_the_verified_project_catalog_and_receives_its_brief_once() {
    let dir = TempDir::new();
    let book = TempDir::new();
    let chapter = TempDir(book.0.join("Chapter"));
    std::fs::create_dir(&chapter.0).unwrap();
    let (mut svc, handle, mut log, child) = reviewer(&dir, &book, &chapter);
    ready(&mut svc, &handle, &mut log, &child, neon());
    assert!(matches!(handle.take_calls().as_slice(), [
        RecordedCall::SendPrompt { thread_id, turn: 1, session_id, text, .. }
    ] if thread_id == &child && session_id == "review" && text.contains("Check the ending.")));
    check_offers(&mut svc, &mut log, &chapter, "org/neon-8", "Neon 8", "low");
    drop(svc);
    let config = HarnessConfig {
        kind: HarnessKind::Codex,
        ..fake_config()
    };
    let (mut svc, handle, mut log, _) = build_with_config(&dir, full_capabilities(), None, config);
    check_offers(&mut svc, &mut log, &chapter, "org/neon-8", "Neon 8", "low");
    assert_eq!(handle.spawns(), 0);
}

#[test]
fn a_replaced_review_folder_keeps_its_own_catalog_and_receives_no_brief() {
    let dir = TempDir::new();
    let book = TempDir::new();
    let chapter = TempDir(book.0.join("Chapter"));
    std::fs::create_dir(&chapter.0).unwrap();
    let (mut svc, handle, mut log, child) = reviewer(&dir, &book, &chapter);
    replace_project(&dir, &chapter);
    read_neon(&mut svc, &handle, &mut log, &chapter);
    handle.take_calls();
    ready(&mut svc, &handle, &mut log, &child, neon());
    assert!(
        !handle
            .calls()
            .iter()
            .any(|call| matches!(call, RecordedCall::SendPrompt { .. }))
    );
    let record = send_reply(&mut svc, &mut log, &json!({"op":"resume","thread":child}));
    assert_eq!(record["turns"][0]["state"], "failed", "{record}");
    check_offers(&mut svc, &mut log, &chapter, "org/neon-8", "org/neon-8", "high");
}

#[test]
fn the_review_prompt_rechecks_the_offer_returned_by_the_child_session() {
    let dir = TempDir::new();
    let book = TempDir::new();
    let (mut svc, handle, mut log, child) = reviewer(&dir, &book, &book);
    let mut updated = one_model_catalog("replacement");
    updated.efforts.insert("replacement".into(), levels("medium"));
    ready(&mut svc, &handle, &mut log, &child, updated);
    assert!(
        !handle
            .calls()
            .iter()
            .any(|call| matches!(call, RecordedCall::SendPrompt { .. }))
    );
    let record = send_reply(&mut svc, &mut log, &json!({"op":"resume","thread":child}));
    assert_eq!(record["turns"][0]["state"], "failed", "{record}");
    check_offers(&mut svc, &mut log, &book, "replacement", "replacement", "medium");
}
