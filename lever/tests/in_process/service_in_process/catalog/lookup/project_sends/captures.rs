use super::*;

fn capture_service(dir: &TempDir, book: &TempDir) -> (Service, FakeHarnessHandle, Log, FakeShareFulcrum) {
    let fulcrum = display_for_wait(dir);
    let mut caps = full_capabilities();
    caps.supports_prompt_images = true;
    let (mut svc, handle, mut log, _) = build_service_with_fulcrum(dir, caps, fulcrum.sock.clone());
    register(&mut svc, &mut log, book);
    (svc, handle, log, fulcrum)
}

fn capture(svc: &mut Service, log: &mut Log, fulcrum: &FakeShareFulcrum, cwd: &TempDir, thread: Option<&str>) {
    let key = thread.unwrap_or("pending:new");
    fulcrum.grant_visual(key, "display", "Virtual-1", "once");
    let mut send = json!({
        "op":"send","text":"Look at this.",
        "shares":[{"kind":"display","scope":"once","target":"Virtual-1"}]
    });
    if let Some(thread) = thread {
        send["thread"] = json!(thread);
    } else {
        send["draft_key"] = json!("d".repeat(32));
        send["cwd"] = json!(cwd.0);
        send["shares"][0]["share_thread"] = json!(key);
    }
    let outcome = svc.handle_request(4, false, false, &send, log);
    assert!(outcome.reply.is_none(), "{:?}", outcome.reply);
    let deadline = Instant::now() + Duration::from_secs(5);
    while !capture_ready(svc, 1) {
        let wake = svc.on_wake(log);
        assert!(wake.replies.is_empty(), "{:?}", wake.replies[0].message);
        assert!(
            Instant::now() < deadline,
            "missing capture after the project folder check"
        );
    }
}

#[test]
fn a_new_thread_delivers_its_captured_share_once_in_the_verified_project() {
    let dir = TempDir::new();
    let book = TempDir::new();
    let (mut svc, handle, mut log, fulcrum) = capture_service(&dir, &book);
    capture(&mut svc, &mut log, &fulcrum, &book, None);
    assert!(wait_capture(&mut svc, &mut log).replies.is_empty());
    assert_eq!(handle.spawns(), 0);
    let sent = project_reply(&mut svc, &mut log, 4);
    let thread = sent["thread"].as_str().unwrap();
    start_neon(&mut svc, &handle, &mut log, thread, "main", "ask-first", "low");
    assert!(handle.calls().contains(&RecordedCall::EnsureSession {
        thread_id: thread.to_string(),
        cwd: book.0.to_str().unwrap().into(),
        turn: 1,
        existing_session_id: None,
    }));
    assert_eq!(
        handle
            .calls()
            .iter()
            .filter(|call| matches!(call, RecordedCall::SendPrompt { images, text, .. }
        if images.len() == 1 && text == "Look at this."))
            .count(),
        1
    );
    check_offers(&mut svc, &mut log, &book, "org/neon-8", "Neon 8", "low");
}

#[test]
fn a_captured_share_survives_a_declined_steer_and_the_project_queue_check() {
    let dir = TempDir::new();
    let book = TempDir::new();
    let (mut svc, handle, mut log, fulcrum) = capture_service(&dir, &book);
    let caller = Caller::start(&mut svc, &handle, &mut log, &book);
    handle.set_decline_steer(true);
    let idle = svc.wait_poll_fds().len();
    capture(&mut svc, &mut log, &fulcrum, &book, Some(&caller.thread));
    assert!(wait_capture(&mut svc, &mut log).replies.is_empty());
    let queued = received(&mut svc, &mut log, 4);
    assert_eq!(queued["reply"], "queued", "{queued}");
    handle.take_calls();
    finish_turn(&mut svc, &handle, &mut log, &caller.thread, 1);
    finish_checks(&mut svc, &mut log, idle);
    assert!(
        matches!(handle.take_calls().as_slice(), [RecordedCall::SendPrompt { turn: 2, images, text, .. }] if images.len() == 1 && text == "Look at this.")
    );
}

#[test]
fn a_capture_cannot_start_a_new_thread_in_a_replaced_subfolder() {
    let dir = TempDir::new();
    let book = TempDir::new();
    let chapter = TempDir(book.0.join("Chapter"));
    std::fs::create_dir(&chapter.0).unwrap();
    let (mut svc, handle, mut log, fulcrum) = capture_service(&dir, &book);
    capture(&mut svc, &mut log, &fulcrum, &chapter, None);
    replace_project(&dir, &chapter);
    assert!(wait_capture(&mut svc, &mut log).replies.is_empty());
    let reply = project_reply(&mut svc, &mut log, 4);
    assert_eq!(reply["code"], "project-error", "{reply}");
    assert_eq!(reply["request"], "d".repeat(32));
    assert_eq!(handle.spawns(), 0);
    assert!(
        send_reply(&mut svc, &mut log, &json!({"op":"list"}))["threads"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn a_capture_cannot_continue_in_a_replaced_folder_even_if_the_turn_ends_while_it_waits() {
    for busy in [false, true] {
        let dir = TempDir::new();
        let book = TempDir::new();
        let chapter = TempDir(book.0.join("Chapter"));
        std::fs::create_dir(&chapter.0).unwrap();
        let (mut svc, handle, mut log, fulcrum) = capture_service(&dir, &book);
        let caller = Caller::start(&mut svc, &handle, &mut log, &chapter);
        if !busy {
            finish_turn(&mut svc, &handle, &mut log, &caller.thread, 1);
        }
        capture(&mut svc, &mut log, &fulcrum, &chapter, Some(&caller.thread));
        if busy {
            finish_turn(&mut svc, &handle, &mut log, &caller.thread, 1);
        }
        handle.take_calls();
        replace_project(&dir, &chapter);
        assert!(wait_capture(&mut svc, &mut log).replies.is_empty());
        let reply = project_reply(&mut svc, &mut log, 4);
        assert_eq!(reply["code"], "project-error", "{reply}");
        assert!(handle.take_calls().is_empty());
        let record = send_reply(&mut svc, &mut log, &json!({"op":"resume","thread":caller.thread}));
        assert_eq!(record["turns"].as_array().unwrap().len(), 1);
    }
}

#[test]
fn a_captured_project_send_preserves_its_single_image_and_accepts_stop_and_disconnect() {
    for action in ["stop", "stop-all", "disconnect", "send"] {
        let dir = TempDir::new();
        let book = TempDir::new();
        let (mut svc, handle, mut log, fulcrum) = capture_service(&dir, &book);
        let caller = Caller::start(&mut svc, &handle, &mut log, &book);
        std::fs::write(book.0.join("chapter"), "A new paragraph.").unwrap();
        finish_turn(&mut svc, &handle, &mut log, &caller.thread, 1);
        stop_with_hourly_wait(&mut svc, &mut log, &dir.0.join("lever.db"), &caller.thread);
        capture(&mut svc, &mut log, &fulcrum, &book, Some(&caller.thread));
        let idle = svc.wait_poll_fds().len();
        handle.take_calls();
        assert!(wait_capture(&mut svc, &mut log).replies.is_empty());
        assert!(svc.wait_poll_fds().len() > idle);
        assert_eq!(first_wait_held(&mut svc, &mut log), "stop");
        match action {
            "disconnect" => svc.on_peer_gone(4),
            "send" => {
                assert_eq!(project_reply(&mut svc, &mut log, 4)["turn"], 2);
                wait_for_project_prompt(&mut svc, &handle, &mut log, &caller.thread, 2);
                assert!(
                    matches!(handle.take_calls().as_slice(), [RecordedCall::SendPrompt { turn: 2, images, text, .. }] if images.len() == 1 && text == "Look at this.")
                );
                let changes = svc
                    .handle_request(
                        5,
                        true,
                        false,
                        &json!({"op":"read-changes","thread":caller.thread,"turn":1}),
                        &mut log,
                    )
                    .reply
                    .unwrap();
                assert_eq!(changes["files"][0]["path"], "chapter", "{changes}");
                assert_ne!(first_wait_held(&mut svc, &mut log), "stop");
                continue;
            }
            op => {
                let stop = if op == "stop" {
                    json!({"op":op,"thread":caller.thread})
                } else {
                    json!({"op":op})
                };
                assert_eq!(
                    svc.handle_request(5, true, false, &stop, &mut log).reply.unwrap()["reply"],
                    "ok"
                );
            }
        }
        let reply = project_reply(&mut svc, &mut log, 4);
        assert_eq!(reply["code"], "cancelled", "{reply}");
        assert!(handle.take_calls().is_empty());
        assert_eq!(first_wait_held(&mut svc, &mut log), "stop");
    }
}
