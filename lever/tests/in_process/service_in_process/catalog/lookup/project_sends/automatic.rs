use super::*;
use common::fake_root_helper::{Answer, FakeRootHelper};

fn saved_queue(dir: &TempDir, book: &TempDir, cwd: &TempDir) -> (String, String) {
    let (mut svc, handle, mut log, path) = build_service(dir, full_capabilities(), None);
    let store = Store::open(&path, unix_now()).unwrap();
    register(&mut svc, &mut log, book);
    let caller = Caller::start(&mut svc, &handle, &mut log, cwd);
    read_neon(&mut svc, &handle, &mut log, cwd);
    handle.set_decline_steer(true);
    let message = json!({"op":"send","thread":caller.thread,"text":"continue"});
    let queued = svc.handle_request(5, true, false, &message, &mut log).reply.unwrap();
    assert_eq!(queued["reply"], "queued", "{queued}");
    store
        .finish_turn(&caller.thread, 1, &TurnState::Done, None, unix_now())
        .unwrap();
    (caller.thread, queued["queued"].as_str().unwrap().to_owned())
}

fn restart(dir: &TempDir) -> (Service, FakeHarnessHandle, Log, usize) {
    let (mut svc, handle, mut log) = with_version(dir, "2.4.1", vec![instance()]);
    settle_instances(&mut svc, &mut log);
    let idle = svc.wait_poll_fds().len();
    svc.on_wake(&mut log);
    (svc, handle, log, idle)
}

#[test]
fn usage_limit_a_live_scheduled_harness_turn_ends_the_retry_and_tells_wait_watchers() {
    use crate::service_in_process::retry::{account_limit, at_reset};
    use crowbar_lever::harness::OwnTurnSource;

    let dir = TempDir::new();
    let book = TempDir::new();
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    register(&mut svc, &mut log, &book);
    let thread = Caller::start(&mut svc, &handle, &mut log, &book).thread;
    read_neon(&mut svc, &handle, &mut log, &book);
    let at = unix_now() + 3600;
    handle.report_own_turns();
    handle.set_session_wait(Some(
        serde_json::from_value(json!({
            "wait":"w-scheduled","thread":thread,"on":"session","what":"Claude Code job"
        }))
        .unwrap(),
    ));
    handle.push_event(HarnessEvent::PromptFinished {
        thread_id: thread.clone(),
        turn: 1,
        outcome: TurnOutcome::Failed(account_limit(Some(at))),
    });
    svc.on_harness_readable(&mut log);
    let mut retry = at_reset(&thread, 1, at);
    retry["retry"]["repeat"] = json!(true);
    let scheduled = send_reply(&mut svc, &mut log, &retry);
    assert_eq!(scheduled["reply"], "ok", "{scheduled}");
    let waits = json!({"op":"waits","thread":thread});
    let listed = send_reply(&mut svc, &mut log, &waits);
    let pending = listed["waits"].as_array().unwrap();
    assert_eq!(pending.len(), 2, "{listed}");
    let chosen = pending.iter().find(|wait| wait["retry_turn"] == 1).unwrap();
    handle.set_session_wait(None);
    handle.push_event(HarnessEvent::OwnTurnBegan {
        thread_id: thread.clone(),
        message: "Claude Code started a scheduled turn".into(),
        source: OwnTurnSource::Scheduled,
    });
    let effects = svc.on_harness_readable(&mut log);
    let record = send_reply(&mut svc, &mut log, &json!({"op":"resume","thread":thread}));
    assert_eq!(record["turns"][1]["origin"], "harness", "{record}");
    assert!(effects.broadcasts.iter().any(|event| {
        event.message["event"] == "wait"
            && event.message["state"] == "ended"
            && event.message["why"] == "superseded"
            && event.message["wait"]["wait"] == chosen["wait"]
    }));
    assert_eq!(send_reply(&mut svc, &mut log, &waits)["waits"], json!([]));
}

#[test]
fn usage_limit_reset_keeps_the_checked_folder_across_a_restart() {
    use crate::service_in_process::retry::{account_limit, at_reset, reset_passed};

    for (registered, replace, register_other) in [
        (true, false, false),
        (true, true, false),
        (false, true, false),
        (false, false, true),
    ] {
        let dir = TempDir::new();
        let book = TempDir::new();
        let chapter = TempDir(book.0.join("Chapter"));
        std::fs::create_dir(&chapter.0).unwrap();
        let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
        if registered {
            register(&mut svc, &mut log, &book);
        }
        let caller = Caller::start(&mut svc, &handle, &mut log, &chapter);
        read_neon(&mut svc, &handle, &mut log, &chapter);
        let thread = caller.thread;
        let at = unix_now() + 3600;
        handle.push_event(HarnessEvent::PromptFinished {
            thread_id: thread.clone(),
            turn: 1,
            outcome: TurnOutcome::Failed(account_limit(Some(at))),
        });
        svc.on_harness_readable(&mut log);
        let mut retry = at_reset(&thread, 1, at);
        retry["retry"]["repeat"] = json!(true);
        let scheduled = send_reply(&mut svc, &mut log, &retry);
        assert_eq!(scheduled["reply"], "ok", "{scheduled}");
        let other = TempDir::new();
        if register_other {
            register(&mut svc, &mut log, &other);
        }
        drop(svc);
        drop(reset_passed(&dir));
        if replace {
            replace_project(&dir, &chapter);
        }
        let (mut svc, handle, mut log, idle) = restart(&dir);
        finish_checks(&mut svc, &mut log, idle);
        if replace {
            assert_eq!(handle.spawns(), 0);
            let record = send_reply(&mut svc, &mut log, &json!({"op":"resume","thread":thread}));
            assert_eq!(record["turns"].as_array().unwrap().len(), 1);
            assert!(
                record["turns"][0]["notes"].to_string().contains("folder changed"),
                "{record}"
            );
        } else {
            start_neon(&mut svc, &handle, &mut log, &thread, "main", "plan", "low");
            assert!(
                handle.calls().iter().any(
                    |call| matches!(call, RecordedCall::SendPrompt { turn:2, text, .. } if text == "find choices")
                )
            );
        }
        let waits = send_reply(&mut svc, &mut log, &json!({"op":"waits","thread":thread}));
        assert_eq!(waits["waits"], json!([]));
    }
}

#[test]
fn a_saved_queue_starts_once_and_updates_the_verified_catalog_after_restart() {
    let dir = TempDir::new();
    let book = TempDir::new();
    let chapter = TempDir(book.0.join("Chapter"));
    std::fs::create_dir(&chapter.0).unwrap();
    let (thread, _) = saved_queue(&dir, &book, &chapter);
    let (mut svc, handle, mut log, _) = restart(&dir);
    assert_ne!(svc.poll_timeout_ms(), 0);
    resumed_session(&mut svc, &handle, &mut log, &thread, "low");
    finish_turn(&mut svc, &handle, &mut log, &thread, 2);
    svc.on_wake(&mut log);
    assert_eq!(
        handle
            .calls()
            .iter()
            .filter(|call| matches!(call, RecordedCall::SendPrompt { .. }))
            .count(),
        1
    );
    assert_eq!(
        handle
            .calls()
            .iter()
            .filter(|call| matches!(call, RecordedCall::EnsureSession { .. }))
            .count(),
        1
    );
    assert_eq!(handle.spawns(), 1);
    drop(svc);
    let (mut svc, handle, mut log, _) = restart(&dir);
    check_offers(&mut svc, &mut log, &chapter, "org/neon-8", "Neon 8", "low");
    assert_eq!(handle.spawns(), 0);
}

#[test]
fn a_saved_queue_waits_on_a_replaced_project_or_subfolder_and_survives_another_restart() {
    for replace_root in [false, true] {
        let dir = TempDir::new();
        let book = TempDir::new();
        let chapter = TempDir(book.0.join("Chapter"));
        std::fs::create_dir(&chapter.0).unwrap();
        let (thread, queued) = saved_queue(&dir, &book, &chapter);
        let replaced = if replace_root { &book } else { &chapter };
        replace_project(&dir, replaced);
        let (mut svc, handle, mut log, idle) = restart(&dir);
        finish_checks(&mut svc, &mut log, idle);
        assert_eq!(handle.spawns(), 0);
        let record = send_reply(&mut svc, &mut log, &json!({"op":"resume","thread":thread}));
        let waiting = &record["turns"][0]["queued"][0];
        assert_eq!(waiting["queued"], queued, "{record}");
        assert_eq!(waiting["text"], "continue");
        assert_eq!(waiting["state"], "queued");
        assert_ne!(svc.poll_timeout_ms(), 0);
        drop(svc);
        std::fs::remove_dir(&replaced.0).unwrap();
        std::fs::rename(dir.0.join("Original"), &replaced.0).unwrap();
        let (mut svc, handle, mut log, _) = restart(&dir);
        resumed_session(&mut svc, &handle, &mut log, &thread, "high");
    }
}

#[test]
fn a_saved_queue_can_be_taken_back_or_stopped_while_its_folder_is_checked() {
    for op in ["unqueue", "stop", "stop-all"] {
        let dir = TempDir::new();
        let book = TempDir::new();
        let (thread, queued) = saved_queue(&dir, &book, &book);
        let (mut svc, handle, mut log, idle) = restart(&dir);
        assert_eq!(handle.spawns(), 0, "{op}");
        let request = match op {
            "unqueue" => json!({"op":op,"thread":thread,"queued":queued}),
            "stop" => json!({"op":op,"thread":thread}),
            _ => json!({"op":op}),
        };
        let reply = svc.handle_request(7, true, false, &request, &mut log).reply.unwrap();
        assert_eq!(reply["reply"], "ok", "{reply}");
        finish_checks(&mut svc, &mut log, idle);
        assert_eq!(handle.spawns(), 0);
        drop(svc);
        let (mut svc, handle, mut log, idle) = restart(&dir);
        finish_checks(&mut svc, &mut log, idle);
        assert_eq!(handle.spawns(), 0);
    }
}

#[test]
fn a_queue_outside_projects_still_runs_after_an_unrelated_registration() {
    for reopen in [false, true] {
        let dir = TempDir::new();
        let cwd = TempDir::new();
        let book = TempDir::new();
        let (mut svc, handle, mut log, path) = build_service(&dir, full_capabilities(), None);
        let caller = Caller::start(&mut svc, &handle, &mut log, &cwd);
        handle.set_decline_steer(true);
        let message = json!({"op":"send","thread":caller.thread,"text":"continue"});
        assert_eq!(
            svc.handle_request(5, true, false, &message, &mut log).reply.unwrap()["reply"],
            "queued"
        );
        let idle = svc.wait_poll_fds().len();
        register(&mut svc, &mut log, &book);
        finish_checks(&mut svc, &mut log, idle);
        handle.take_calls();
        if reopen {
            Store::open(&path, unix_now())
                .unwrap()
                .finish_turn(&caller.thread, 1, &TurnState::Done, None, unix_now())
                .unwrap();
            drop(svc);
            let (mut svc, handle, mut log, _) = restart(&dir);
            resumed_session(&mut svc, &handle, &mut log, &caller.thread, "low");
        } else {
            finish_turn(&mut svc, &handle, &mut log, &caller.thread, 1);
            finish_checks(&mut svc, &mut log, idle);
            assert!(handle.calls().contains(&RecordedCall::Stopped));
            resumed_session(&mut svc, &handle, &mut log, &caller.thread, "low");
        }
    }
}

#[test]
fn an_unchecked_queue_cannot_follow_an_alias_into_the_first_project_after_restart() {
    let dir = TempDir::new();
    let former = TempDir::new();
    let book = TempDir::new();
    let alias = TempDir(dir.0.join("Current"));
    point_to(&alias, &former);
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    let caller = Caller::start(&mut svc, &handle, &mut log, &alias);
    handle.set_decline_steer(true);
    let message = json!({"op":"send","thread":caller.thread,"text":"continue"});
    let queued = svc.handle_request(5, true, false, &message, &mut log).reply.unwrap();
    assert_eq!(queued["reply"], "queued", "{queued}");
    let idle = svc.wait_poll_fds().len();
    point_to(&alias, &book);
    register(&mut svc, &mut log, &book);
    finish_checks(&mut svc, &mut log, idle);
    read_neon(&mut svc, &handle, &mut log, &alias);
    handle.take_calls();
    finish_turn(&mut svc, &handle, &mut log, &caller.thread, 1);
    finish_checks(&mut svc, &mut log, idle);
    assert!(handle.take_calls().is_empty());
    drop(svc);
    let (mut svc, handle, mut log, idle) = restart(&dir);
    finish_checks(&mut svc, &mut log, idle);
    assert_eq!(handle.spawns(), 0);
    let record = send_reply(&mut svc, &mut log, &json!({"op":"resume","thread":caller.thread}));
    assert_eq!(record["turns"][0]["queued"][0]["queued"], queued["queued"], "{record}");
    let take = json!({"op":"unqueue","thread":caller.thread,"queued":queued["queued"]});
    assert_eq!(send_reply(&mut svc, &mut log, &take)["reply"], "ok");
    assert_eq!(send_reply(&mut svc, &mut log, &message)["turn"], 2);
    resumed_session(&mut svc, &handle, &mut log, &caller.thread, "low");
}

fn park_ask(dir: &TempDir, svc: &mut Service, log: &mut Log, caller: &Caller) -> std::sync::mpsc::Sender<Answer> {
    let (answer, wait) = std::sync::mpsc::channel();
    let mut wait = Some(wait);
    let root = FakeRootHelper::spawn(&dir.0.join("root.sock"), move |_| Answer::Hold(wait.take().unwrap()));
    svc.set_root_helper_socket(root.path);
    svc.set_root_ask_in_turn_wait_for_test(Duration::ZERO);
    let mut ask = caller.call(json!({"argv":["true"]}));
    ask["tool"] = json!("run_as_root");
    assert!(svc.handle_request(7, false, true, &ask, log).reply.is_none());
    assert_eq!(received(svc, log, 7)["ok"], true);
    answer
}

#[test]
fn a_parked_answer_for_a_registered_project_can_start_its_turn_after_restart() {
    let dir = TempDir::new();
    let book = TempDir::new();
    let (mut svc, handle, mut log, caller) = in_project(&dir, &book);
    read_neon(&mut svc, &handle, &mut log, &book);
    let _pending = park_ask(&dir, &mut svc, &mut log, &caller);
    finish_turn(&mut svc, &handle, &mut log, &caller.thread, 1);
    drop(svc);

    let root = FakeRootHelper::spawn(&dir.0.join("after.sock"), |_| Answer::No);
    let (mut svc, handle, mut log) = with_version(&dir, "2.4.1", vec![instance()]);
    svc.set_root_helper_socket(root.path);
    settle_instances(&mut svc, &mut log);
    start_neon(&mut svc, &handle, &mut log, &caller.thread, "main", "plan", "low");
    assert_eq!(handle.spawns(), 1);
    assert_eq!(
        handle.calls().iter().filter(|call| matches!(call, RecordedCall::SendPrompt { turn: 2, text, .. } if text.contains("The person refused"))).count(),
        1
    );
    check_offers(&mut svc, &mut log, &book, "org/neon-8", "Neon 8", "low");
}

#[test]
fn a_parked_answer_without_a_checked_folder_stays_queued_after_registration_and_restart() {
    let dir = TempDir::new();
    let book = TempDir::new();
    let (mut svc, handle, mut log, path) = build_service(&dir, full_capabilities(), None);
    let caller = Caller::start(&mut svc, &handle, &mut log, &book);
    park_ask(&dir, &mut svc, &mut log, &caller).send(Answer::No).unwrap();
    let store = Store::open(&path, unix_now()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(3);
    let queued = loop {
        svc.on_wake(&mut log);
        if let Some((_, queued)) = store.queued_of(&caller.thread, false).unwrap().pop() {
            break queued;
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(1));
    };
    replace_project(&dir, &book);
    let idle = svc.wait_poll_fds().len();
    register(&mut svc, &mut log, &book);
    finish_checks(&mut svc, &mut log, idle);
    read_neon(&mut svc, &handle, &mut log, &book);
    store
        .finish_turn(&caller.thread, 1, &TurnState::Done, None, unix_now())
        .unwrap();
    drop(svc);
    let (mut svc, handle, mut log, idle) = restart(&dir);
    finish_checks(&mut svc, &mut log, idle);
    assert_eq!(handle.spawns(), 0);
    let waiting = store.queued_of(&caller.thread, false).unwrap();
    assert_eq!(waiting.len(), 1);
    assert_eq!(waiting[0].1.id, queued.id);
}

#[test]
fn new_offers_for_a_replaced_subfolder_cannot_redirect_a_saved_message() {
    let dir = TempDir::new();
    let book = TempDir::new();
    let chapter = TempDir(book.0.join("Chapter"));
    std::fs::create_dir(&chapter.0).unwrap();
    let (thread, queued) = saved_queue(&dir, &book, &chapter);
    replace_project(&dir, &chapter);
    {
        let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
        read_catalog(
            &mut svc,
            &handle,
            &mut log,
            chapter.0.to_str().unwrap(),
            "revised",
            "low",
        );
    }
    let (mut svc, handle, mut log, idle) = restart(&dir);
    finish_checks(&mut svc, &mut log, idle);
    assert_eq!(handle.spawns(), 0);
    let record = send_reply(&mut svc, &mut log, &json!({"op":"resume","thread":thread}));
    assert_eq!(record["turns"][0]["queued"][0]["queued"], queued, "{record}");
    check_offers(&mut svc, &mut log, &chapter, "revised", "revised", "low");
}

#[test]
fn a_home_catalog_keeps_a_queue_out_of_a_new_or_replaced_project_folder() {
    for registered in [false, true] {
        let dir = TempDir::new();
        let book = TempDir::new();
        let chapter = TempDir(book.0.join("Chapter"));
        std::fs::create_dir(&chapter.0).unwrap();
        let target = HarnessInstanceConfig {
            kind: HarnessKind::ClaudeCode,
            ..instance()
        };
        let (mut svc, handle, mut log) = with_version(&dir, "2.4.1", vec![target.clone()]);
        settle_instances(&mut svc, &mut log);
        if registered {
            register(&mut svc, &mut log, &book);
        }
        let caller = Caller::start(&mut svc, &handle, &mut log, &chapter);
        handle.set_decline_steer(true);
        let message = json!({"op":"send","thread":caller.thread,"text":"continue"});
        let queued = send_reply(&mut svc, &mut log, &message);
        assert_eq!(queued["reply"], "queued", "{queued}");
        let idle = svc.wait_poll_fds().len();
        if registered {
            replace_project(&dir, &chapter);
        } else {
            register(&mut svc, &mut log, &book);
            finish_checks(&mut svc, &mut log, idle);
        }
        handle.take_calls();
        finish_turn(&mut svc, &handle, &mut log, &caller.thread, 1);
        finish_checks(&mut svc, &mut log, idle);
        assert!(handle.take_calls().is_empty());
        drop(svc);
        let (mut svc, handle, mut log) = with_version(&dir, "2.4.1", vec![target]);
        settle_instances(&mut svc, &mut log);
        let idle = svc.wait_poll_fds().len();
        svc.on_wake(&mut log);
        finish_checks(&mut svc, &mut log, idle);
        assert_eq!(handle.spawns(), 0);
        let record = send_reply(&mut svc, &mut log, &json!({"op":"resume","thread":caller.thread}));
        assert_eq!(record["turns"][0]["queued"][0]["queued"], queued["queued"], "{record}");
        let take = json!({"op":"unqueue","thread":caller.thread,"queued":queued["queued"]});
        assert_eq!(send_reply(&mut svc, &mut log, &take)["reply"], "ok");
        assert_eq!(send_reply(&mut svc, &mut log, &message)["turn"], 2);
        resumed_session(&mut svc, &handle, &mut log, &caller.thread, "low");
    }
}

#[test]
fn a_home_catalog_does_not_redirect_a_checked_queue_when_the_harness_changes() {
    let dir = TempDir::new();
    let book = TempDir::new();
    let chapter = TempDir(book.0.join("Chapter"));
    std::fs::create_dir(&chapter.0).unwrap();
    let (thread, queued) = saved_queue(&dir, &book, &chapter);
    replace_project(&dir, &chapter);
    let target = HarnessInstanceConfig {
        kind: HarnessKind::ClaudeCode,
        id: "target".into(),
        name: "Target".into(),
        ..instance()
    };
    let settings = vec![instance(), target];
    let (mut svc, handle, mut log) = with_version(&dir, "2.4.1", settings.clone());
    settle_instances(&mut svc, &mut log);
    let idle = svc.wait_poll_fds().len();
    svc.on_wake(&mut log);
    finish_checks(&mut svc, &mut log, idle);
    assert_eq!(handle.spawns(), 0);
    let models = json!({"op":"models","instance":"target"});
    assert!(svc.handle_request(4, true, false, &models, &mut log).reply.is_none());
    handle.push_events([
        HarnessEvent::Initialized,
        HarnessEvent::ModelsProbed {
            cwd: common::home_dir(),
            result: Ok(neon()),
        },
    ]);
    assert_eq!(svc.on_harness_readable(&mut log).replies[0].message["reply"], "models");
    let idle = svc.wait_poll_fds().len();
    let change = json!({"op":"set-model","thread":thread,"instance":"target","model":"org/neon-8"});
    let chosen = send_reply(&mut svc, &mut log, &change);
    assert_eq!(chosen["instance"], "target", "{chosen}");
    svc.on_wake(&mut log);
    finish_checks(&mut svc, &mut log, idle);
    let record = send_reply(&mut svc, &mut log, &json!({"op":"resume","thread":thread}));
    assert_eq!(record["turns"].as_array().unwrap().len(), 1, "{record}");
    assert_eq!(record["turns"][0]["queued"][0]["queued"], queued);
    assert_eq!(record["turns"][0]["queued"][0]["state"], "queued");
    drop(svc);
    std::fs::remove_dir(&chapter.0).unwrap();
    std::fs::rename(dir.0.join("Original"), &chapter.0).unwrap();
    let (mut svc, handle, mut log) = with_version(&dir, "2.4.1", settings);
    settle_instances(&mut svc, &mut log);
    svc.on_wake(&mut log);
    resumed_session(&mut svc, &handle, &mut log, &thread, "high");
}

#[test]
fn a_rejected_queue_commit_keeps_the_checked_folder_for_one_retry() {
    let dir = TempDir::new();
    let book = TempDir::new();
    let (thread, queued) = saved_queue(&dir, &book, &book);
    let db = rusqlite::Connection::open(dir.0.join("lever.db")).unwrap();
    db.execute_batch("CREATE TRIGGER refuse_turn BEFORE INSERT ON turns BEGIN SELECT RAISE(ABORT,'full'); END;")
        .unwrap();
    let (mut svc, handle, mut log, idle) = restart(&dir);
    finish_checks(&mut svc, &mut log, idle);
    assert_eq!(handle.spawns(), 0);
    assert_ne!(svc.poll_timeout_ms(), 0);
    let saved = || {
        db.query_row(
            "SELECT count(*) FROM meta WHERE key='queued_folder:' || ?1",
            [&queued],
            |r| r.get::<_, i64>(0),
        )
        .unwrap()
    };
    assert_eq!(saved(), 1);
    db.execute_batch("DROP TRIGGER refuse_turn").unwrap();
    svc.on_wake(&mut log);
    resumed_session(&mut svc, &handle, &mut log, &thread, "low");
    assert_eq!(saved(), 0);
    assert_eq!(handle.spawns(), 1);
}

fn save_wait(dir: &TempDir, thread: &str) {
    Store::open(&dir.0.join("lever.db"), unix_now())
        .unwrap()
        .insert_wait(&crowbar_lever::store::WaitRecord {
            id: "w-0123456789ac".into(),
            thread_id: thread.to_owned(),
            kind: "time".into(),
            spec: r#"{"every":3600,"note":"Check the build log."}"#.into(),
            what: "Every hour".into(),
            repeat: true,
            held: None,
            held_at: None,
            lifted_at: None,
            next_at: Some(unix_now() - 1),
            pending: None,
            fired: Vec::new(),
            turns: 0,
            created_at: unix_now(),
        })
        .unwrap();
}

#[test]
fn a_home_catalog_wait_can_deliver_a_follow_up_in_the_same_project() {
    let dir = TempDir::new();
    let book = TempDir::new();
    let target = HarnessInstanceConfig {
        kind: HarnessKind::ClaudeCode,
        ..instance()
    };
    let (mut svc, handle, mut log) = with_version(&dir, "2.4.1", vec![target.clone()]);
    settle_instances(&mut svc, &mut log);
    register(&mut svc, &mut log, &book);
    let caller = Caller::start(&mut svc, &handle, &mut log, &book);
    finish_turn(&mut svc, &handle, &mut log, &caller.thread, 1);
    drop(svc);
    save_wait(&dir, &caller.thread);

    let (mut svc, handle, mut log) = with_version(&dir, "2.4.1", vec![target]);
    settle_instances(&mut svc, &mut log);
    svc.on_wake(&mut log);
    start_neon(&mut svc, &handle, &mut log, &caller.thread, "main", "plan", "low");
    handle.set_decline_steer(true);
    let message = json!({"op":"send","thread":caller.thread,"text":"continue"});
    let queued = send_reply(&mut svc, &mut log, &message);
    assert_eq!(queued["reply"], "queued", "{queued}");
    let idle = svc.wait_poll_fds().len();
    handle.take_calls();
    finish_turn(&mut svc, &handle, &mut log, &caller.thread, 2);
    finish_checks(&mut svc, &mut log, idle);
    let calls = handle.calls();
    assert!(
        calls
            .iter()
            .any(|call| matches!(call, RecordedCall::SendPrompt { turn: 3, text, .. } if text == "continue")),
        "{calls:?}"
    );
}

#[test]
fn a_wait_checks_its_project_before_claiming_the_event_and_refreshes_offers_once() {
    let dir = TempDir::new();
    let book = TempDir::new();
    let thread = saved_project_thread(&dir, &book, &book);
    save_wait(&dir, &thread);
    let (mut svc, handle, mut log, idle) = restart(&dir);
    assert_eq!(handle.spawns(), 0);
    assert_ne!(svc.poll_timeout_ms(), 0);
    assert!(svc.wait_poll_fds().len() > idle);
    start_neon(&mut svc, &handle, &mut log, &thread, "main", "plan", "low");
    assert!(
        handle
            .calls()
            .iter()
            .any(|call| matches!(call, RecordedCall::SendPrompt { turn: 2, text, .. } if text.starts_with("Check the build log.\n\n[A wait you set came: Every hour.]")))
    );
    finish_turn(&mut svc, &handle, &mut log, &thread, 2);
    svc.on_wake(&mut log);
    assert_ne!(svc.poll_timeout_ms(), 0);
    let record = send_reply(&mut svc, &mut log, &json!({"op":"resume","thread":thread}));
    assert_eq!(record["turns"].as_array().unwrap().len(), 2);
    assert_eq!(record["turns"][1]["origin"], "wait");
    check_offers(&mut svc, &mut log, &book, "org/neon-8", "Neon 8", "low");
}

#[test]
fn a_wait_keeps_its_event_when_the_project_changes_and_obeys_a_stop_during_verification() {
    let dir = TempDir::new();
    let book = TempDir::new();
    let thread = saved_project_thread(&dir, &book, &book);
    save_wait(&dir, &thread);
    replace_project(&dir, &book);
    let (mut svc, handle, mut log, idle) = restart(&dir);
    finish_checks(&mut svc, &mut log, idle);
    assert_eq!(handle.spawns(), 0);
    assert_ne!(svc.poll_timeout_ms(), 0);
    drop(svc);
    let store = Store::open(&dir.0.join("lever.db"), unix_now()).unwrap();
    let wait = store.wait("w-0123456789ac").unwrap().unwrap();
    assert!(wait.pending.is_some() && wait.fired.is_empty());
    assert_eq!(wait.turns, 0);
    std::fs::remove_dir(&book.0).unwrap();
    std::fs::rename(dir.0.join("Original"), &book.0).unwrap();
    let (mut svc, handle, mut log, idle) = restart(&dir);
    assert!(svc.wait_poll_fds().len() > idle);
    let stop = send_reply(&mut svc, &mut log, &json!({"op":"stop","thread":thread}));
    assert_eq!(stop["reply"], "ok", "{stop}");
    finish_checks(&mut svc, &mut log, idle);
    assert_eq!(handle.spawns(), 0);
    assert_eq!(first_wait_held(&mut svc, &mut log), "stop");
}

fn assigned_project(dir: &TempDir, book: &TempDir) -> (Service, FakeHarnessHandle, Log, rusqlite::Connection, String) {
    let (mut svc, handle, mut log, db, child) = assigned_turn(dir);
    let idle = svc.wait_poll_fds().len();
    let cwd = book.0.to_str().unwrap();
    db.execute("UPDATE threads SET cwd=?1,mode='full-access',harness_instance='fake',session_instance='fake' WHERE id='parent'", [cwd]).unwrap();
    db.execute("UPDATE tasks SET cwd=?1", [cwd]).unwrap();
    db.execute(
        "UPDATE task_groups SET delivery='collecting',folder_id=?1",
        [folder_identity(&book.0)],
    )
    .unwrap();
    register(&mut svc, &mut log, book);
    finish_checks(&mut svc, &mut log, idle);
    handle.take_calls();
    read_neon(&mut svc, &handle, &mut log, book);
    handle.take_calls();
    (svc, handle, log, db, child)
}

fn finish_one_check(svc: &mut Service, log: &mut Log, idle: &[i32]) {
    let extra: Vec<_> = svc
        .wait_poll_fds()
        .into_iter()
        .filter(|fd| !idle.contains(fd))
        .collect();
    let [fd] = extra.as_slice() else {
        panic!("expected one folder check")
    };
    let mut fds = [libc::pollfd {
        fd: *fd,
        events: libc::POLLIN,
        revents: 0,
    }];
    assert_eq!(crowbar_lever::sys::poll(&mut fds, LIMIT.as_millis() as i32).unwrap(), 1);
    assert!(svc.on_wake(log).replies.is_empty());
}

#[test]
fn a_failed_queue_and_a_changed_task_folder_do_not_restart_each_others_checks() {
    let dir = TempDir::new();
    let book = TempDir::new();
    let other = TempDir::new();
    let (mut svc, handle, mut log, db, child) = assigned_project(&dir, &book);
    let caller = Caller::start(&mut svc, &handle, &mut log, &other);
    let message = json!({"op":"send","thread":caller.thread,"text":"continue"});
    assert_eq!(
        svc.handle_request(5, true, false, &message, &mut log).reply.unwrap()["reply"],
        "queued"
    );
    let idle = svc.wait_poll_fds();
    replace_project(&dir, &book);
    refuse_turn_commit(&db);
    finish_turn(&mut svc, &handle, &mut log, &caller.thread, 1);
    finish_turn(&mut svc, &handle, &mut log, &child, 1);
    finish_one_check(&mut svc, &mut log, &idle);
    assert_eq!(task_delivery(&db), "ready");
    finish_one_check(&mut svc, &mut log, &idle);
    assert_eq!(svc.wait_poll_fds(), idle);
    assert_eq!(task_delivery(&db), "held");
    assert_ne!(svc.poll_timeout_ms(), 0);
    assert!(handle.take_calls().is_empty());
    db.execute_batch("DROP TRIGGER refuse_turn").unwrap();
    svc.on_wake(&mut log);
    finish_one_check(&mut svc, &mut log, &idle);
    assert_continued(&handle);
    assert_eq!(svc.wait_poll_fds(), idle);
    assert_eq!(task_delivery(&db), "held");
}

#[test]
fn a_task_result_checks_the_folder_before_claiming_a_return_and_uses_the_parents_catalog() {
    for stop in [false, true] {
        let dir = TempDir::new();
        let book = TempDir::new();
        let (mut svc, handle, mut log, db, child) = assigned_project(&dir, &book);
        let idle = svc.wait_poll_fds().len();
        finish_turn(&mut svc, &handle, &mut log, &child, 1);
        svc.on_wake(&mut log);
        assert_eq!(task_delivery(&db), "ready");
        assert!(svc.wait_poll_fds().len() > idle);
        if stop {
            let reply = send_reply(&mut svc, &mut log, &json!({"op":"stop","thread":"parent"}));
            assert_eq!(reply["reply"], "ok");
            finish_checks(&mut svc, &mut log, idle);
            assert_ne!(task_delivery(&db), "delivered");
            assert!(
                !handle
                    .calls()
                    .iter()
                    .any(|call| matches!(call, RecordedCall::EnsureSession { thread_id, .. } if thread_id == "parent"))
            );
            continue;
        }
        start_neon(&mut svc, &handle, &mut log, "parent", "s-parent", "full-access", "low");
        assert_eq!(task_delivery(&db), "delivered");
        svc.on_wake(&mut log);
        finish_checks(&mut svc, &mut log, idle);
        assert_eq!(handle.calls().iter().filter(|call| matches!(call, RecordedCall::SendPrompt { thread_id, turn: 2, text, .. } if thread_id == "parent" && text.contains("ok-1"))).count(), 1);
        check_offers(&mut svc, &mut log, &book, "org/neon-8", "Neon 8", "low");
    }
}

fn assert_nothing_runs(dir: &TempDir, thread: &str, queued: Option<&str>) {
    let (mut svc, handle, mut log, idle) = restart(dir);
    finish_checks(&mut svc, &mut log, idle);
    assert_eq!(handle.spawns(), 0);
    let record = send_reply(&mut svc, &mut log, &json!({"op":"resume","thread":thread}));
    if let Some(queued) = queued {
        let waiting = &record["turns"][0]["queued"][0];
        assert_eq!(
            (waiting["queued"].as_str(), waiting["state"].as_str()),
            (Some(queued), Some("queued")),
            "{record}"
        );
    }
    assert_eq!(record["turns"].as_array().unwrap().len(), 1, "{record}");
}

#[test]
fn a_saved_queue_runs_only_while_its_own_folder_is_in_place() {
    for subfolder in [false, true] {
        for replaced in [false, true] {
            let dir = TempDir::mounted();
            let book = TempDir::mounted();
            let chapter = TempDir(book.0.join("Chapter"));
            std::fs::create_dir(&chapter.0).unwrap();
            let cwd = if subfolder { &chapter } else { &book };
            let (thread, queued) = saved_queue(&dir, &book, cwd);
            if replaced {
                replace_project(&dir, cwd);
                assert_nothing_runs(&dir, &thread, Some(&queued));
            } else {
                let (mut svc, handle, mut log, _) = restart(&dir);
                resumed_session(&mut svc, &handle, &mut log, &thread, "low");
            }
        }
    }
}

#[test]
fn saved_work_never_follows_its_path_into_a_folder_opened_as_a_project_later() {
    for waiting in [false, true] {
        let dir = TempDir::mounted();
        let other = TempDir::mounted();
        let book = TempDir::mounted();
        let (thread, queued) = if waiting {
            let thread = saved_project_thread(&dir, &other, &book);
            save_wait(&dir, &thread);
            (thread, None)
        } else {
            let (thread, queued) = saved_queue(&dir, &other, &book);
            (thread, Some(queued))
        };
        replace_project(&dir, &book);
        let (mut svc, handle, mut log, idle) = restart(&dir);
        finish_checks(&mut svc, &mut log, idle);
        let project = register(&mut svc, &mut log, &book);
        finish_checks(&mut svc, &mut log, idle);
        let listed = send_reply(&mut svc, &mut log, &json!({"op":"list"}));
        assert_eq!(listed["threads"][0]["project"], project, "{listed}");
        assert_eq!(handle.spawns(), 0);
        drop(svc);
        assert_nothing_runs(&dir, &thread, queued.as_deref());
    }
}

#[test]
fn a_promoted_childs_queue_stays_behind_when_its_project_changes_folder() {
    let dir = TempDir::mounted();
    let book = TempDir::mounted();
    let (thread, queued) = saved_queue(&dir, &book, &book);
    rusqlite::Connection::open(dir.0.join("lever.db"))
        .unwrap()
        .execute(
            "INSERT INTO promotions(child_thread,folder_id,parent_thread,parent_turn,group_id,task_id,instance,model,effort,cwd,access,limited_to,child_turn)
             VALUES (?1,'folder','parent',1,'given','assigned','fake','m','high',?2,'plan','commands',1)",
            [&thread, book.0.to_str().unwrap()],
        )
        .unwrap();
    let saved = folder_identity(&book.0);
    replace_project(&dir, &book);
    let (mut svc, handle, mut log, idle) = restart(&dir);
    finish_checks(&mut svc, &mut log, idle);
    let listed = send_reply(&mut svc, &mut log, &json!({"op":"projects"}));
    let change = json!({"op":"recover-project-folder","project":listed["projects"][0]["id"],"path":book.0,
        "identity":saved,"action":{"kind":"change","path":book.0,"identity":folder_identity(&book.0)}});
    assert!(svc.handle_request(8, true, false, &change, &mut log).reply.is_none());
    let changed = project_reply(&mut svc, &mut log, 8);
    assert!(changed["project"].is_string(), "{changed}");
    finish_checks(&mut svc, &mut log, idle);
    assert_eq!(handle.spawns(), 0);
    drop(svc);
    assert_nothing_runs(&dir, &thread, Some(&queued));
}
