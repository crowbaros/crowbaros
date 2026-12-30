use super::*;

fn saved_thread(dir: &TempDir, session: &str) -> String {
    saved_thread_in(dir, session, &common::home_dir())
}

fn saved_thread_in(dir: &TempDir, session: &str, cwd: &str) -> String {
    let (mut svc, handle, mut log, _) = build_service(dir, full_capabilities(), None);
    let send = json!({"op":"send","text":"hello","cwd":cwd});
    let sent = svc.handle_request(1, true, false, &send, &mut log);
    let thread = sent.reply.unwrap()["thread"].as_str().unwrap().to_owned();
    drive_harness_start(&mut svc, &mut log, &thread);
    handle.set_session_mode(session, "ask-first");
    handle.set_session_model(session, "m/kept");
    handle.push_event(HarnessEvent::Initialized);
    svc.on_harness_readable(&mut log);
    handle.push_event(HarnessEvent::SessionReady {
        thread_id: thread.clone(),
        session_id: session.into(),
        afresh: false,
        catalog: None,
        current_model: Some("m/kept".into()),
    });
    svc.on_harness_readable(&mut log);
    handle.push_event(HarnessEvent::PromptFinished {
        thread_id: thread.clone(),
        turn: 1,
        outcome: TurnOutcome::Done,
    });
    svc.on_harness_readable(&mut log);
    svc.shutdown(&mut log).unwrap();
    thread
}

fn change_model(service: &mut Service, log: &mut Log, thread: &str) {
    let change = json!({"op":"set-model","thread":thread,"model":"m/wanted"});
    assert!(service.handle_request(2, true, false, &change, log).reply.is_none());
}

fn expire_model_lookup(svc: &mut Service, log: &mut Log) {
    svc.age_model_lookup_for_test(2, Duration::from_secs(24));
    assert_eq!(svc.poll_timeout_ms(), 0);
    let expired = svc.on_wake(log);
    let [refusal] = expired.replies.as_slice() else {
        panic!("expected only the change to time out")
    };
    assert_eq!(refusal.peer_id, 2);
    assert_eq!(refusal.message["code"], "harness-error");
}

#[test]
fn a_model_lookup_allows_a_cold_start_past_the_stop_timeout() {
    let dir = TempDir::new();
    let thread = saved_thread(&dir, "s-1");
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    change_model(&mut svc, &mut log, &thread);
    svc.age_model_lookup_for_test(2, Duration::from_secs(6));
    assert!(svc.poll_timeout_ms() > 0);
    assert!(svc.on_wake(&mut log).replies.is_empty());
    handle.push_events([
        HarnessEvent::Initialized,
        HarnessEvent::ModelsProbed {
            cwd: common::home_dir(),
            result: Ok(one_model_catalog("m/wanted")),
        },
    ]);
    let result = svc.on_harness_readable(&mut log);
    let reply = result.replies.iter().find(|r| r.peer_id == 2).unwrap();
    assert_eq!(reply.message["reply"], "model-set", "{}", reply.message);
}

#[test]
fn a_model_lookup_on_the_same_list_gets_its_own_deadline() {
    let dir = TempDir::new();
    let thread = saved_thread(&dir, "s-1");
    let other = saved_thread(&dir, "s-2");
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    change_model(&mut svc, &mut log, &thread);
    handle.push_event(HarnessEvent::Initialized);
    svc.on_harness_readable(&mut log);
    let change = json!({"op":"set-model","thread":other,"model":"m/wanted"});
    assert!(svc.handle_request(3, true, false, &change, &mut log).reply.is_none());
    expire_model_lookup(&mut svc, &mut log);
    assert!(!handle.calls().contains(&RecordedCall::KilledTree));
    handle.push_event(HarnessEvent::ModelsProbed {
        cwd: common::home_dir(),
        result: Ok(one_model_catalog("m/wanted")),
    });
    let read = svc.on_harness_readable(&mut log);
    assert_eq!(read.replies.len(), 1);
    assert_eq!(read.replies[0].peer_id, 3);
    assert_eq!(read.replies[0].message["reply"], "model-set");
}

#[test]
fn a_model_lookup_timeout_does_not_interrupt_the_deletion_of_another_session() {
    let dir = TempDir::new();
    let thread = saved_thread(&dir, "s-1");
    let other = saved_thread(&dir, "s-2");
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    change_model(&mut svc, &mut log, &thread);
    handle.push_event(HarnessEvent::Initialized);
    svc.on_harness_readable(&mut log);
    let delete = json!({"op":"delete","thread":other});
    assert!(svc.handle_request(3, true, false, &delete, &mut log).reply.is_none());
    assert!(handle.calls().contains(&RecordedCall::DeleteSession {
        thread_id: other.clone(),
        session_id: "s-2".into()
    }));
    expire_model_lookup(&mut svc, &mut log);
    assert!(!handle.calls().contains(&RecordedCall::KilledTree));
    handle.push_event(HarnessEvent::SessionDeleted {
        thread_id: other,
        result: Ok(()),
    });
    let deleted = svc.on_harness_readable(&mut log);
    assert!(
        deleted
            .replies
            .iter()
            .any(|r| r.peer_id == 3 && r.message["reply"] == "deleted")
    );
    svc.on_wake(&mut log);
    assert!(handle.calls().contains(&RecordedCall::KilledTree));
}

#[test]
fn a_model_lookup_releases_a_wedged_probe_once_an_effort_reply_arrives() {
    let dir = TempDir::new();
    let thread = saved_thread(&dir, "s-1");
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    change_model(&mut svc, &mut log, &thread);
    let efforts = json!({"op":"efforts","cwd":common::home_dir(),"model":"shared"});
    let wait = svc.handle_request(3, true, false, &efforts, &mut log).reply;
    assert!(wait.is_none(), "{wait:?}");
    handle.push_event(HarnessEvent::Initialized);
    svc.on_harness_readable(&mut log);
    expire_model_lookup(&mut svc, &mut log);
    assert!(!handle.calls().contains(&RecordedCall::KilledTree));
    handle.push_event(HarnessEvent::EffortsProbed {
        target: EffortTarget::new(common::home_dir(), "shared"),
        result: Ok(levels("high")),
    });
    let read = svc.on_harness_readable(&mut log);
    assert!(
        read.replies
            .iter()
            .any(|r| r.peer_id == 3 && r.message["efforts"][0]["id"] == "high")
    );
    svc.on_wake(&mut log);
    assert!(handle.calls().contains(&RecordedCall::KilledTree));
}

fn expired_lookup_during_startup(dir: &TempDir) -> (Service, FakeHarnessHandle, Log) {
    let thread = saved_thread(dir, "s-1");
    let (mut svc, handle, mut log, _) = build_service(dir, full_capabilities(), None);
    change_model(&mut svc, &mut log, &thread);
    let efforts = json!({"op":"efforts","model":"shared"});
    assert!(svc.handle_request(3, true, false, &efforts, &mut log).reply.is_none());
    expire_model_lookup(&mut svc, &mut log);
    assert!(!handle.calls().contains(&RecordedCall::KilledTree));
    (svc, handle, log)
}

#[test]
fn a_model_lookup_after_slow_initialization_sends_the_retry() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log) = expired_lookup_during_startup(&dir);
    handle.push_event(HarnessEvent::Initialized);
    svc.on_harness_readable(&mut log);
    assert!(handle.calls().contains(&RecordedCall::ProbeEfforts {
        cwd: common::home_dir(),
        model: "shared".into(),
    }));
    let models = json!({"op":"models"});
    assert!(svc.handle_request(4, true, false, &models, &mut log).reply.is_none());
    assert!(handle.calls().contains(&RecordedCall::ProbeModels {
        cwd: common::home_dir(),
    }));
    handle.push_event(HarnessEvent::ModelsProbed {
        cwd: common::home_dir(),
        result: Ok(one_model_catalog("m/wanted")),
    });
    let read = svc.on_harness_readable(&mut log);
    assert_eq!(read.replies.len(), 1);
    assert_eq!(read.replies[0].peer_id, 4);
    assert_eq!(read.replies[0].message["reply"], "models");
}

#[test]
fn a_model_lookup_retry_before_initialization_does_not_inherit_the_timeout() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log) = expired_lookup_during_startup(&dir);
    let models = json!({"op":"models"});
    assert!(svc.handle_request(4, true, false, &models, &mut log).reply.is_none());
    handle.push_events([
        HarnessEvent::Initialized,
        HarnessEvent::EffortsProbed {
            target: EffortTarget::new(common::home_dir(), "shared"),
            result: Ok(levels("high")),
        },
    ]);
    let read = svc.on_harness_readable(&mut log);
    assert_eq!(read.replies.len(), 1);
    assert_eq!(read.replies[0].peer_id, 3);
    assert!(handle.calls().contains(&RecordedCall::ProbeModels {
        cwd: common::home_dir(),
    }));
    svc.on_peer_gone(4);
    svc.on_wake(&mut log);
    assert!(!handle.calls().contains(&RecordedCall::KilledTree));
}

#[test]
fn a_model_lookup_cannot_start_if_the_harness_initializes_after_the_deadline() {
    let dir = TempDir::new();
    let thread = saved_thread(&dir, "s-1");
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    change_model(&mut svc, &mut log, &thread);
    svc.age_model_lookup_for_test(2, Duration::from_secs(24));
    handle.push_event(HarnessEvent::Initialized);
    let mut replies = svc.on_harness_readable(&mut log).replies;
    replies.extend(svc.on_wake(&mut log).replies);
    assert_eq!(replies.len(), 1);
    assert_eq!(replies[0].message["code"], "harness-error");
    assert!(
        !handle
            .calls()
            .iter()
            .any(|c| matches!(c, RecordedCall::ProbeModels { .. }))
    );
}

#[test]
fn a_model_lookup_answer_after_the_deadline_cannot_apply_before_the_next_wake() {
    let mut empty = one_model_catalog("m/wanted");
    empty.models.clear();
    empty.default_model = None;
    for answer in [one_model_catalog("m/wanted"), empty] {
        let dir = TempDir::new();
        let thread = saved_thread(&dir, "s-1");
        let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
        change_model(&mut svc, &mut log, &thread);
        handle.push_event(HarnessEvent::Initialized);
        svc.on_harness_readable(&mut log);
        svc.age_model_lookup_for_test(2, Duration::from_secs(24));
        handle.push_event(HarnessEvent::ModelsProbed {
            cwd: common::home_dir(),
            result: Ok(answer),
        });
        let mut replies = svc.on_harness_readable(&mut log).replies;
        replies.extend(svc.on_wake(&mut log).replies);
        assert_eq!(replies.len(), 1);
        assert_eq!(replies[0].message["code"], "harness-error", "{}", replies[0].message);
        let resume = json!({"op":"resume","thread":thread});
        let saved = svc.handle_request(1, true, false, &resume, &mut log).reply.unwrap();
        assert_eq!(saved["model"], "m/kept");
        let next = json!({"op":"send","thread":thread,"text":"continue"});
        let sent = svc.handle_request(4, true, false, &next, &mut log).reply.unwrap();
        assert_eq!(sent["reply"], "sent", "{sent}");
    }
}

#[test]
fn a_model_lookup_retry_after_an_abandoned_read_waits_for_a_fresh_answer() {
    let dir = TempDir::new();
    let thread = saved_thread(&dir, "s-1");
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    change_model(&mut svc, &mut log, &thread);
    let efforts = json!({"op":"efforts","model":"shared"});
    assert!(svc.handle_request(3, true, false, &efforts, &mut log).reply.is_none());
    handle.push_event(HarnessEvent::Initialized);
    svc.on_harness_readable(&mut log);
    let probe = RecordedCall::ProbeModels {
        cwd: common::home_dir(),
    };
    assert!(handle.take_calls().contains(&probe));
    expire_model_lookup(&mut svc, &mut log);
    change_model(&mut svc, &mut log, &thread);
    handle.push_event(HarnessEvent::ModelsProbed {
        cwd: common::home_dir(),
        result: Ok(one_model_catalog("abandoned")),
    });
    let late = svc.on_harness_readable(&mut log);
    assert!(late.replies.is_empty());
    assert!(handle.take_calls().contains(&probe));
    handle.push_event(HarnessEvent::ModelsProbed {
        cwd: common::home_dir(),
        result: Ok(one_model_catalog("m/wanted")),
    });
    let read = svc.on_harness_readable(&mut log);
    assert_eq!(read.replies.len(), 1);
    assert_eq!(read.replies[0].peer_id, 2);
    assert_eq!(read.replies[0].message["reply"], "model-set");
}

fn expire_during_folder_check(svc: &mut Service, log: &mut Log, idle: usize, ready: bool) {
    if ready {
        let fds = svc.wait_poll_fds();
        assert_eq!(fds.len(), idle + 1);
        let mut poll = [libc::pollfd {
            fd: fds[idle],
            events: libc::POLLIN,
            revents: 0,
        }];
        assert_eq!(
            crowbar_lever::sys::poll(&mut poll, LIMIT.as_millis() as i32).unwrap(),
            1
        );
        expire_model_lookup(svc, log);
    } else {
        svc.with_probe_checks_held_for_test(|svc| expire_model_lookup(svc, log));
    }
}

fn checking_project_lookup(dir: &TempDir, project: &TempDir) -> (Service, FakeHarnessHandle, Log, usize) {
    let cwd = project.0.to_str().unwrap();
    let thread = saved_thread_in(dir, "s-1", cwd);
    let (mut svc, handle, mut log, _) = build_service(dir, full_capabilities(), None);
    let idle = svc.wait_poll_fds().len();
    lookup::register(&mut svc, &mut log, project);
    finish_checks(&mut svc, &mut log, idle);
    change_model(&mut svc, &mut log, &thread);
    finish_checks(&mut svc, &mut log, idle);
    let efforts = json!({"op":"efforts","model":"shared"});
    assert!(svc.handle_request(3, true, false, &efforts, &mut log).reply.is_none());
    handle.push_event(HarnessEvent::Initialized);
    assert!(svc.on_harness_readable(&mut log).replies.is_empty());
    assert!(handle.calls().contains(&RecordedCall::ProbeEfforts {
        cwd: common::home_dir(),
        model: "shared".into(),
    }));
    assert!(svc.wait_poll_fds().len() > idle);
    assert!(!handle.calls().contains(&RecordedCall::ProbeModels { cwd: cwd.into() }));
    (svc, handle, log, idle)
}

#[test]
fn a_model_lookup_that_expires_during_the_folder_check_sends_nothing() {
    for ready in [false, true] {
        let dir = TempDir::new();
        let project = TempDir::new();
        let (mut svc, handle, mut log, idle) = checking_project_lookup(&dir, &project);
        expire_during_folder_check(&mut svc, &mut log, idle, ready);
        assert!(!handle.calls().contains(&RecordedCall::KilledTree));
        finish_checks(&mut svc, &mut log, idle);
        assert!(
            !handle
                .calls()
                .iter()
                .any(|c| matches!(c, RecordedCall::ProbeModels { .. }))
        );
    }
}

#[test]
fn a_model_lookup_retry_during_the_folder_check_gets_a_fresh_request() {
    let dir = TempDir::new();
    let project = TempDir::new();
    let (mut svc, handle, mut log, idle) = checking_project_lookup(&dir, &project);
    svc.with_probe_checks_held_for_test(|svc| {
        expire_model_lookup(svc, &mut log);
        let models = json!({"op":"models","cwd":project.0});
        assert!(svc.handle_request(4, true, false, &models, &mut log).reply.is_none());
        finish_checks(svc, &mut log, idle);
    });
    finish_checks(&mut svc, &mut log, idle);
    let probe = RecordedCall::ProbeModels {
        cwd: project.0.to_str().unwrap().into(),
    };
    assert_eq!(handle.calls().iter().filter(|c| **c == probe).count(), 1);
    handle.push_event(HarnessEvent::EffortsProbed {
        target: EffortTarget::new(common::home_dir(), "shared"),
        result: Ok(levels("high")),
    });
    let read = svc.on_harness_readable(&mut log);
    assert_eq!(read.replies.len(), 1);
    assert_eq!(read.replies[0].peer_id, 3);
    svc.on_peer_gone(4);
    svc.on_wake(&mut log);
    assert!(!handle.calls().contains(&RecordedCall::KilledTree));
}

#[test]
fn a_model_lookup_that_expires_while_rechecking_the_answer_cannot_supply_a_retry() {
    for ready in [false, true] {
        let dir = TempDir::new();
        let project = TempDir::new();
        let (mut svc, handle, mut log, idle) = checking_project_lookup(&dir, &project);
        let cwd = project.0.to_str().unwrap();
        let probe = RecordedCall::ProbeModels { cwd: cwd.into() };
        finish_checks(&mut svc, &mut log, idle);
        assert!(handle.take_calls().contains(&probe));
        handle.push_event(HarnessEvent::ModelsProbed {
            cwd: cwd.into(),
            result: Ok(one_model_catalog("m/wanted")),
        });
        assert!(svc.on_harness_readable(&mut log).replies.is_empty());
        expire_during_folder_check(&mut svc, &mut log, idle, ready);
        finish_checks(&mut svc, &mut log, idle);
        let models = json!({"op":"models","cwd":cwd});
        assert!(svc.handle_request(4, true, false, &models, &mut log).reply.is_none());
        finish_checks(&mut svc, &mut log, idle);
        assert!(handle.calls().contains(&probe));
    }
}

#[test]
fn a_model_lookup_answer_clears_the_timeout_before_its_folder_is_rechecked() {
    let dir = TempDir::new();
    let project = TempDir::new();
    let (mut svc, handle, mut log, idle) = checking_project_lookup(&dir, &project);
    finish_checks(&mut svc, &mut log, idle);
    let models = json!({"op":"models","cwd":project.0});
    assert!(svc.handle_request(4, true, false, &models, &mut log).reply.is_none());
    finish_checks(&mut svc, &mut log, idle);
    expire_model_lookup(&mut svc, &mut log);
    handle.push_events([
        HarnessEvent::EffortsProbed {
            target: EffortTarget::new(common::home_dir(), "shared"),
            result: Ok(levels("high")),
        },
        HarnessEvent::ModelsProbed {
            cwd: project.0.to_str().unwrap().into(),
            result: Ok(one_model_catalog("m/wanted")),
        },
    ]);
    let read = svc.on_harness_readable(&mut log);
    assert_eq!(read.replies.len(), 1);
    assert_eq!(read.replies[0].peer_id, 3);
    svc.with_probe_checks_held_for_test(|svc| {
        svc.on_peer_gone(4);
        svc.on_wake(&mut log);
        assert!(!handle.calls().contains(&RecordedCall::KilledTree));
    });
    finish_checks(&mut svc, &mut log, idle);
}

#[test]
fn a_model_lookup_with_a_background_reader_allows_a_fresh_retry() {
    for other_folder in [false, true] {
        let dir = TempDir::new();
        let home = common::home_dir();
        let cwd = if other_folder { dir.0.to_str().unwrap() } else { &home };
        let thread = saved_thread_in(&dir, "s-1", cwd);
        let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
        let reply = svc
            .handle_request(3, true, false, &json!({"op":"commands"}), &mut log)
            .reply
            .unwrap();
        assert_eq!(reply["reply"], "commands");
        change_model(&mut svc, &mut log, &thread);
        handle.push_event(HarnessEvent::Initialized);
        svc.on_harness_readable(&mut log);
        let probes = handle.calls();
        assert!(probes.contains(&RecordedCall::ProbeModels { cwd: home.clone() }));
        assert!(probes.contains(&RecordedCall::ProbeModels { cwd: cwd.into() }));
        expire_model_lookup(&mut svc, &mut log);
        assert!(handle.take_calls().contains(&RecordedCall::KilledTree));
        change_model(&mut svc, &mut log, &thread);
        assert!(handle.calls().iter().any(|c| matches!(c, RecordedCall::Spawn { .. })));
    }
}

#[test]
fn a_model_lookup_with_an_unanswered_background_effort_check_releases_the_process() {
    let dir = TempDir::new();
    let thread = saved_thread(&dir, "s-1");
    let project = dir.0.to_str().unwrap();
    {
        let store = Store::open(&dir.0.join("lever.db"), unix_now()).unwrap();
        let moving = crowbar_lever::store::NewThread {
            project: None,
            title: "Moving",
            cwd: project,
            harness_instance: "source",
            harness_name: "Source",
            mode: "ask-first",
        };
        let turn = store.begin_turn("moving", Some(moving), "Earlier", None, 2).unwrap();
        store.finish_turn("moving", turn, &TurnState::Done, None, 3).unwrap();
        store.set_thread_effort("moving", Some("high"), 4).unwrap();
    }
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    let moving = json!({"op":"set-model","thread":"moving","instance":"fake","model":"m/new"});
    assert!(svc.handle_request(1, true, false, &moving, &mut log).reply.is_none());
    handle.push_events([
        HarnessEvent::Initialized,
        HarnessEvent::ModelsProbed {
            cwd: project.into(),
            result: Ok(one_model_catalog("m/new")),
        },
    ]);
    let moved = svc.on_harness_readable(&mut log);
    assert_eq!(moved.replies.len(), 1);
    assert_eq!(moved.replies[0].message["reply"], "model-set");
    assert!(handle.calls().contains(&RecordedCall::ProbeEfforts {
        cwd: project.into(),
        model: "m/new".into(),
    }));
    change_model(&mut svc, &mut log, &thread);
    expire_model_lookup(&mut svc, &mut log);
    assert!(handle.take_calls().contains(&RecordedCall::KilledTree));
    let resume = json!({"op":"resume","thread":"moving"});
    let saved = svc.handle_request(1, true, false, &resume, &mut log).reply.unwrap();
    assert_eq!(saved["model"], "m/new");
    assert_eq!(saved["effort"], "high");
}

#[test]
fn a_model_lookup_with_no_running_session_times_out_without_changing_the_thread() {
    for shared in [false, true] {
        let dir = TempDir::new();
        let thread = saved_thread(&dir, "s-1");
        Store::open(&dir.0.join("lever.db"), unix_now())
            .unwrap()
            .set_thread_switches(&thread, &[("fast".into(), true)].into(), unix_now())
            .unwrap();
        let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
        let resume = json!({"op":"resume","thread":thread});
        let before = svc.handle_request(1, true, false, &resume, &mut log).reply.unwrap();
        assert_eq!(before["reply"], "resumed", "{before}");
        assert_eq!(before["model"], "m/kept", "{before}");
        assert_eq!(before["switches"], json!({"fast":true}), "{before}");
        change_model(&mut svc, &mut log, &thread);
        if shared {
            assert!(
                svc.handle_request(3, true, false, &json!({"op":"models"}), &mut log)
                    .reply
                    .is_none()
            );
            handle.push_event(HarnessEvent::Initialized);
            svc.on_harness_readable(&mut log);
        }
        let next = json!({"op":"send","thread":thread,"text":"continue"});
        let busy = svc.handle_request(4, true, false, &next, &mut log).reply.unwrap();
        assert_eq!(busy["code"], "working", "{busy}");
        expire_model_lookup(&mut svc, &mut log);
        if shared {
            assert!(!handle.calls().contains(&RecordedCall::KilledTree));
            let mut catalog = one_model_catalog("m/wanted");
            catalog.models.extend(one_model_catalog("m/kept").models);
            handle.push_event(HarnessEvent::ModelsProbed {
                cwd: common::home_dir(),
                result: Ok(catalog),
            });
            let late = svc.on_harness_readable(&mut log);
            let [models] = late.replies.as_slice() else {
                panic!("expected the remaining reader")
            };
            assert_eq!(models.peer_id, 3);
            assert_eq!(models.message["reply"], "models");
        } else {
            assert!(handle.calls().contains(&RecordedCall::KilledTree));
        }
        let after = svc.handle_request(1, true, false, &resume, &mut log).reply.unwrap();
        assert_eq!(after["model"], before["model"], "{after}");
        assert_eq!(after["switches"], before["switches"], "{after}");
        let sent = svc.handle_request(4, true, false, &next, &mut log).reply.unwrap();
        assert_eq!(sent["reply"], "sent", "{sent}");
    }
}
