use super::*;

fn reviewer(dir: &TempDir, book: &TempDir, chapter: &TempDir) -> (Service, FakeHarnessHandle, Log, String) {
    start_review(dir, Some(book), chapter)
}

fn start_review(dir: &TempDir, book: Option<&TempDir>, chapter: &TempDir) -> (Service, FakeHarnessHandle, Log, String) {
    let config = HarnessConfig {
        kind: HarnessKind::Codex,
        ..fake_config()
    };
    let (mut svc, handle, mut log, _) = build_with_config(dir, full_capabilities(), None, config);
    if let Some(book) = book {
        register(&mut svc, &mut log, book);
    }
    let start = json!({"op":"send","text":"Check this chapter","cwd":chapter.0,"mode":"read-only+never"});
    let sent = send_reply(&mut svc, &mut log, &start);
    assert_eq!(sent["reply"], "sent", "{sent}");
    let parent = sent["thread"].as_str().unwrap();
    drive_init_and_session(&mut svc, &handle, &mut log, parent, "main", "read-only+never");
    wait_for_project_prompt(&mut svc, &handle, &mut log, parent, 1);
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

fn finished_review(dir: &TempDir, book: &TempDir) -> (Service, FakeHarnessHandle, Log, Value) {
    let (mut svc, handle, mut log, child) = reviewer(dir, book, book);
    ready(&mut svc, &handle, &mut log, &child, neon());
    assert!(
        handle
            .take_calls()
            .iter()
            .any(|call| matches!(call, RecordedCall::SendPrompt { turn: 1, .. }))
    );
    finish_turn(&mut svc, &handle, &mut log, &child, 1);
    svc.on_wake(&mut log);
    let record = send_reply(&mut svc, &mut log, &json!({"op":"resume","thread":child}));
    let task = record["parent"]["task"].as_str().unwrap();
    let recheck = json!({"op":"recheck","thread":child,"task":task,"text":"Check the new ending."});
    handle.take_calls();
    (svc, handle, log, recheck)
}

#[test]
fn rechecking_a_review_refreshes_the_verified_catalog_and_sends_the_prompt_once() {
    let dir = TempDir::new();
    let book = TempDir::new();
    let (mut svc, handle, mut log, recheck) = finished_review(&dir, &book);
    let child = recheck["thread"].as_str().unwrap();
    let sent = svc
        .handle_request(4, false, false, &recheck, &mut log)
        .reply
        .unwrap_or_else(|| project_reply(&mut svc, &mut log, 4));
    assert_eq!(sent["turn"], 2, "{sent}");
    drive_harness_start(&mut svc, &mut log, child);
    handle.push_event(HarnessEvent::Initialized);
    svc.on_harness_readable(&mut log);
    assert!(handle.take_calls().contains(&RecordedCall::EnsureSession {
        thread_id: child.into(),
        cwd: book.0.to_str().unwrap().into(),
        turn: 2,
        existing_session_id: Some("review".into()),
    }));
    let mut catalog = neon();
    catalog.models[0].name = "Revised Neon".into();
    ready(&mut svc, &handle, &mut log, child, catalog);
    assert!(matches!(handle.take_calls().as_slice(), [
        RecordedCall::SendPrompt { thread_id, turn: 2, session_id, text, .. }
    ] if thread_id == child && session_id == "review" && text == "Check the new ending."));
    check_offers(&mut svc, &mut log, &book, "org/neon-8", "Revised Neon", "low");
}

#[test]
fn a_recheck_revalidates_the_assignment_and_obeys_stop_and_disconnect_during_the_folder_check() {
    for action in ["stop", "stop-all", "disconnect", "archive-parent"] {
        let dir = TempDir::new();
        let book = TempDir::new();
        let (mut svc, handle, mut log, recheck) = finished_review(&dir, &book);
        let child = recheck["thread"].as_str().unwrap();
        let idle = svc.wait_poll_fds().len();
        assert!(svc.handle_request(4, false, false, &recheck, &mut log).reply.is_none());
        match action {
            "disconnect" => svc.on_peer_gone(4),
            "archive-parent" => {
                let db = rusqlite::Connection::open(dir.0.join("lever.db")).unwrap();
                assert_eq!(
                    db.execute("UPDATE threads SET archived=1 WHERE id<>?1", [child])
                        .unwrap(),
                    1
                );
                assert_eq!(project_reply(&mut svc, &mut log, 4)["code"], "refused");
            }
            op => {
                let request = if op == "stop" {
                    json!({"op":op,"thread":child})
                } else {
                    json!({"op":op})
                };
                assert_eq!(
                    svc.handle_request(5, true, false, &request, &mut log).reply.unwrap()["reply"],
                    "ok"
                );
                let replies = svc.take_peer_replies();
                assert_eq!(replies.len(), 1);
                assert_eq!(replies[0].peer_id, 4);
                assert_eq!(replies[0].message["code"], "refused");
            }
        }
        finish_checks(&mut svc, &mut log, idle);
        assert!(!handle.calls().iter().any(|call| matches!(call, RecordedCall::EnsureSession { thread_id, .. } | RecordedCall::SendPrompt { thread_id, .. } if thread_id == child)));
    }
}

#[test]
fn two_concurrent_rechecks_cannot_steer_each_other() {
    let dir = TempDir::new();
    let book = TempDir::new();
    let (mut svc, handle, mut log, recheck) = finished_review(&dir, &book);
    for peer in [4, 5] {
        assert!(
            svc.handle_request(peer, false, false, &recheck, &mut log)
                .reply
                .is_none()
        );
    }
    let replies = project_replies(&mut svc, &mut log, 2);
    assert_eq!(
        replies
            .iter()
            .filter(|r| r.message["turn"] == 2 && r.message["reply"] == "sent")
            .count(),
        1
    );
    assert_eq!(replies.iter().filter(|r| r.message["code"] == "working").count(), 1);
    assert!(
        !handle
            .calls()
            .iter()
            .any(|call| matches!(call, RecordedCall::Steer { .. }))
    );
}

#[test]
fn a_reviewer_opened_before_registration_cannot_use_the_new_projects_offers() {
    let dir = TempDir::new();
    let book = TempDir::new();
    let (mut svc, handle, mut log, child) = start_review(&dir, None, &book);
    let idle = svc.wait_poll_fds().len();
    register(&mut svc, &mut log, &book);
    finish_checks(&mut svc, &mut log, idle);
    read_neon(&mut svc, &handle, &mut log, &book);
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
    check_offers(&mut svc, &mut log, &book, "org/neon-8", "org/neon-8", "high");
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
