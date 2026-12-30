mod lookup;
mod sign_in;
mod verification;

use super::*;
use crowbar_lever::probe::{InstanceProber, ProbeResult};
use crowbar_lever::service::PeerReply;
use crowbar_lever::settings::{LeverSettings, SettingsManager};
use crowbar_protocol::lever::{HarnessInstanceConfig, InstanceState};
use std::time::Instant;

fn levels(level: &str) -> Vec<EffortOption> {
    vec![EffortOption {
        id: level.into(),
        name: level.to_uppercase(),
    }]
}

fn saved_thread(dir: &TempDir, session: &str) -> String {
    let (mut svc, handle, mut log, _) = build_service(dir, full_capabilities(), None);
    let sent = svc.handle_request(1, true, false, &json!({"op":"send","text":"hello"}), &mut log);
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
    svc.age_model_lookup_for_test(2, Duration::from_secs(24));
    let expired = svc.on_wake(&mut log);
    assert!(!handle.calls().contains(&RecordedCall::KilledTree));
    assert_eq!(expired.replies.len(), 1);
    assert_eq!(expired.replies[0].peer_id, 2);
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
    svc.age_model_lookup_for_test(2, Duration::from_secs(24));
    let expired = svc.on_wake(&mut log);
    assert_eq!(expired.replies.len(), 1);
    assert_eq!(expired.replies[0].peer_id, 2);
    assert!(!handle.calls().contains(&RecordedCall::KilledTree));
    handle.push_event(HarnessEvent::EffortsProbed {
        target: EffortTarget::new(&common::home_dir(), "shared"),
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

#[test]
fn a_model_lookup_with_a_background_reader_allows_a_fresh_retry() {
    let dir = TempDir::new();
    let thread = saved_thread(&dir, "s-1");
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    let reply = svc
        .handle_request(3, true, false, &json!({"op":"commands"}), &mut log)
        .reply
        .unwrap();
    assert_eq!(reply["reply"], "commands");
    change_model(&mut svc, &mut log, &thread);
    handle.push_event(HarnessEvent::Initialized);
    svc.on_harness_readable(&mut log);
    svc.age_model_lookup_for_test(2, Duration::from_secs(24));
    let expired = svc.on_wake(&mut log);
    assert!(
        expired
            .replies
            .iter()
            .any(|r| r.peer_id == 2 && r.message["code"] == "harness-error")
    );
    assert!(handle.take_calls().contains(&RecordedCall::KilledTree));
    change_model(&mut svc, &mut log, &thread);
    assert!(handle.calls().iter().any(|c| matches!(c, RecordedCall::Spawn { .. })));
}

#[test]
fn a_model_lookup_with_no_running_session_times_out_without_changing_the_thread() {
    for shared in [false, true] {
        let dir = TempDir::new();
        let thread = saved_thread(&dir, "s-1");
        let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
        let resume = json!({"op":"resume","thread":thread});
        let before = svc.handle_request(1, true, false, &resume, &mut log).reply.unwrap();
        assert_eq!(before["reply"], "resumed", "{before}");
        assert_eq!(before["model"], "m/kept", "{before}");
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
        svc.age_model_lookup_for_test(2, Duration::from_secs(24));
        assert_eq!(svc.poll_timeout_ms(), 0);
        let expired = svc.on_wake(&mut log);
        let [refusal] = expired.replies.as_slice() else {
            panic!("expected only the change to time out")
        };
        assert_eq!(refusal.peer_id, 2);
        assert_eq!(refusal.message["code"], "harness-error");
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

#[test]
fn simultaneous_effort_requests_and_validation_follow_the_directory() {
    let dir = TempDir::new();
    let project = dir.0.to_str().unwrap();
    let home = common::home_dir();
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    let query = |cwd: &str| json!({"op":"efforts","cwd":cwd,"model":"shared"});
    for (peer, cwd) in [(1, project), (2, &home)] {
        assert!(
            svc.handle_request(peer, true, false, &query(cwd), &mut log)
                .reply
                .is_none()
        );
    }
    handle.push_event(HarnessEvent::Initialized);
    svc.on_harness_readable(&mut log);
    let probes: Vec<_> = handle
        .take_calls()
        .into_iter()
        .filter_map(|call| match call {
            RecordedCall::ProbeEfforts { cwd, model } if model == "shared" => Some(cwd),
            _ => None,
        })
        .collect();
    assert_eq!(probes, [project, &home]);
    for (peer, cwd, level) in [(2, home.as_str(), "low"), (1, project, "high")] {
        handle.push_event(HarnessEvent::EffortsProbed {
            target: EffortTarget::new(cwd, "shared"),
            result: Ok(levels(level)),
        });
        let effects = svc.on_harness_readable(&mut log);
        assert_eq!(effects.replies.len(), 1);
        assert_eq!(effects.replies[0].peer_id, peer);
        assert_eq!(effects.replies[0].message["efforts"][0]["id"], level);
    }
    handle.take_calls();
    for (cwd, level, invalid) in [(project, "high", "low"), (home.as_str(), "low", "high")] {
        let reply = svc.handle_request(3, true, false, &query(cwd), &mut log).reply.unwrap();
        assert_eq!(reply["efforts"][0]["id"], level);
        let request = json!({"op":"send","cwd":cwd,"model":"shared","effort":invalid,"text":"never send"});
        let refused = svc.handle_request(4, true, false, &request, &mut log).reply.unwrap();
        assert_eq!(refused["code"], "invalid-effort", "{refused}");
    }
    assert_eq!(
        svc.handle_request(5, true, false, &query("relative"), &mut log)
            .reply
            .unwrap()["code"],
        "invalid-request"
    );
    assert!(handle.take_calls().is_empty());
}

#[test]
fn advertised_efforts_include_known_empty_and_need_no_second_probe() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    let mut catalog = one_model_catalog("alpha");
    catalog.models.push(ModelOption {
        auto_unavailable: false,
        id: "beta".into(),
        name: "Beta".into(),
        provider: None,
    });
    catalog.efforts.insert("alpha".into(), levels("high"));
    catalog.efforts.insert("beta".into(), Vec::new());
    svc.handle_request(1, true, false, &json!({"op":"models"}), &mut log);
    handle.push_events([
        HarnessEvent::Initialized,
        HarnessEvent::ModelsProbed {
            cwd: common::home_dir(),
            result: Ok(catalog),
        },
    ]);
    svc.on_harness_readable(&mut log);
    handle.take_calls();
    for (model, expected) in [("alpha", json!([{"id":"high","name":"HIGH"}])), ("beta", json!([]))] {
        let query = json!({"op":"efforts","model":model});
        assert_eq!(
            svc.handle_request(2, true, false, &query, &mut log).reply.unwrap()["efforts"],
            expected
        );
    }
    assert!(handle.take_calls().is_empty());
}

fn finish_checks(svc: &mut Service, log: &mut Log, idle: usize) {
    let deadline = Instant::now() + LIMIT;
    while svc.wait_poll_fds().len() > idle {
        let wake = svc.on_wake(log);
        assert!(wake.replies.is_empty(), "{:?}", wake.replies[0].message);
        assert!(Instant::now() < deadline);
        std::thread::yield_now();
    }
}

fn project_replies(svc: &mut Service, log: &mut Log, count: usize) -> Vec<PeerReply> {
    let deadline = Instant::now() + LIMIT;
    let mut replies = svc.on_harness_readable(log).replies;
    while replies.len() < count {
        replies.extend(svc.on_wake(log).replies);
        assert!(
            Instant::now() < deadline,
            "received {} of {count} replies",
            replies.len()
        );
        std::thread::yield_now();
    }
    replies.sort_by_key(|r| r.peer_id);
    assert_eq!(replies.len(), count);
    replies
}

pub(super) fn read_catalog(
    svc: &mut Service,
    handle: &FakeHarnessHandle,
    log: &mut Log,
    cwd: &str,
    model: &str,
    effort: &str,
) {
    let idle = svc.wait_poll_fds().len();
    let mut catalog = one_model_catalog(model);
    catalog.modes = vec!["ask-first".into(), "plan".into()];
    assert!(
        svc.handle_request(1, true, false, &json!({"op":"models","cwd":cwd}), log)
            .reply
            .is_none()
    );
    finish_checks(svc, log, idle);
    if handle
        .take_calls()
        .iter()
        .any(|call| matches!(call, RecordedCall::Spawn { .. }))
    {
        handle.push_event(HarnessEvent::Initialized);
        assert!(svc.on_harness_readable(log).replies.is_empty());
        finish_checks(svc, log, idle);
    }
    handle.push_event(HarnessEvent::ModelsProbed {
        cwd: cwd.into(),
        result: Ok(catalog),
    });
    assert_eq!(project_replies(svc, log, 1)[0].message["default"], model);
    assert!(
        svc.handle_request(2, true, false, &json!({"op":"efforts","cwd":cwd,"model":model}), log)
            .reply
            .is_none()
    );
    finish_checks(svc, log, idle);
    handle.push_event(HarnessEvent::EffortsProbed {
        target: EffortTarget::new(cwd, model),
        result: Ok(levels(effort)),
    });
    assert_eq!(project_replies(svc, log, 1)[0].message["efforts"][0]["id"], effort);
}

#[test]
fn restart_restores_models_modes_and_lazy_efforts_in_each_folder_without_starting_a_harness() {
    let dir = TempDir::new();
    let home = common::home_dir();
    let project = dir.0.to_str().unwrap();
    let cases = [(home.as_str(), "shared", "low"), (project, "shared", "high")];
    {
        let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
        for (cwd, model, effort) in cases {
            read_catalog(&mut svc, &handle, &mut log, cwd, model, effort);
        }
    }
    let renamed = HarnessConfig {
        name: "Renamed".into(),
        ..fake_config()
    };
    let (mut svc, handle, mut log, _) = build_with_config(&dir, full_capabilities(), None, renamed);
    for (cwd, model, effort) in cases {
        let models = svc
            .handle_request(3, true, false, &json!({"op":"models","cwd":cwd}), &mut log)
            .reply
            .unwrap();
        assert_eq!(models["default"], model);
        assert_eq!(models["modes"][1]["id"], "plan");
        let efforts = svc
            .handle_request(
                4,
                true,
                false,
                &json!({"op":"efforts","model":model,"cwd":cwd}),
                &mut log,
            )
            .reply
            .unwrap();
        assert_eq!(efforts["efforts"][0]["id"], effort);
        let refused = svc
            .handle_request(
                5,
                true,
                false,
                &json!({"op":"send","text":"refuse","cwd":cwd,"mode":"full-access"}),
                &mut log,
            )
            .reply
            .unwrap();
        assert_eq!(refused["code"], "invalid-mode", "{refused}");
    }
    assert_eq!(handle.spawns(), 0);
}

#[test]
fn a_changed_program_arguments_or_environment_cannot_reuse_or_revive_the_saved_catalog() {
    for config in [
        HarnessConfig {
            program: "other".into(),
            ..fake_config()
        },
        HarnessConfig {
            args: vec!["--other".into()],
            ..fake_config()
        },
        HarnessConfig {
            env: vec![("PROFILE".into(), "private-value".into())],
            ..fake_config()
        },
    ] {
        let dir = TempDir::new();
        {
            let (mut svc, handle, mut log, _) = build_with_config(&dir, full_capabilities(), None, config.clone());
            read_catalog(&mut svc, &handle, &mut log, &common::home_dir(), "stale", "high");
        }
        for next in [fake_config(), config] {
            let (mut svc, handle, mut log, path) = build_with_config(&dir, full_capabilities(), None, next);
            let db = rusqlite::Connection::open(path).unwrap();
            assert_eq!(
                db.query_row("SELECT count(*) FROM harness_catalogs", [], |r| r.get::<_, i64>(0))
                    .unwrap(),
                0
            );
            assert!(
                svc.handle_request(1, true, false, &json!({"op":"models"}), &mut log)
                    .reply
                    .is_none()
            );
            assert_eq!(handle.spawns(), 1);
        }
    }
}

#[test]
fn a_restart_keeps_the_catalog_project_copies_and_draft_receipts() {
    let dir = TempDir::new();
    let cwd = dir.0.to_str().unwrap();
    {
        let (mut svc, handle, mut log, path) = build_service(&dir, full_capabilities(), None);
        read_catalog(&mut svc, &handle, &mut log, cwd, "alpha", "high");
        drop(svc);
        let db = rusqlite::Connection::open(path).unwrap();
        db.execute_batch(
            "INSERT INTO projects (id, name) VALUES ('p-book', 'Book');
             INSERT INTO project_copies (id,project,request_key,request,source_identity,branch,details)
             VALUES ('copy-1','p-book','chapter','{}','book','first-chapter','{}');",
        )
        .unwrap();
    }
    let key = "b".repeat(32);
    for expected_receipts in [0, 1] {
        let (mut svc, handle, mut log, path) = build_service(&dir, full_capabilities(), None);
        let db = rusqlite::Connection::open(path).unwrap();
        let (branch, receipts): (String, i64) = db
            .query_row(
                "SELECT branch,(SELECT count(*) FROM draft_sends) FROM project_copies WHERE id = 'copy-1'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(branch, "first-chapter");
        assert_eq!(receipts, expected_receipts);
        let models = json!({"op":"models","cwd":cwd});
        let efforts = json!({"op":"efforts","cwd":cwd,"model":"alpha"});
        let resolve = json!({"op":"resolve-draft","key":key});
        let mut reply = |op| svc.handle_request(1, false, false, op, &mut log).reply.unwrap();
        assert_eq!(reply(&models)["default"], "alpha");
        assert_eq!(reply(&efforts)["efforts"][0]["id"], "high");
        assert_eq!(
            reply(&resolve),
            json!({"reply":"draft-resolved","key":key,"thread":null})
        );
        assert_eq!(handle.spawns(), 0);
    }
}

#[test]
fn a_saved_catalog_that_cannot_be_read_is_a_miss() {
    let dir = TempDir::new();
    let path = dir.0.join("lever.db");
    {
        let _store = Store::open(&path, unix_now()).unwrap();
        let db = rusqlite::Connection::open(&path).unwrap();
        db.execute_batch("INSERT INTO threads (id,harness_instance,harness_name,mode,title,cwd,created_at,updated_at) VALUES ('kept','fake','Fake','ask-first','Keep','/',1,2);")
            .unwrap();
    }
    {
        let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
        read_catalog(&mut svc, &handle, &mut log, &common::home_dir(), "alpha", "high");
        let db = rusqlite::Connection::open(&path).unwrap();
        db.execute("UPDATE harness_catalogs SET offers = x'ff'", []).unwrap();
    }
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    let db = rusqlite::Connection::open(&path).unwrap();
    assert_eq!(
        db.query_row("SELECT title FROM threads WHERE id = 'kept'", [], |r| r
            .get::<_, String>(0))
            .unwrap(),
        "Keep"
    );
    assert!(
        svc.handle_request(1, true, false, &json!({"op":"models"}), &mut log)
            .reply
            .is_none()
    );
    assert_eq!(handle.spawns(), 1);
}

pub(super) struct Version(pub(super) &'static str);

impl InstanceProber for Version {
    fn quick_probe(&self, instance: &HarnessInstanceConfig) -> ProbeResult {
        ProbeResult {
            account: None,
            installed: true,
            state: if !instance.enabled {
                InstanceState::Off
            } else if instance.id == "locked" {
                InstanceState::Locked
            } else {
                InstanceState::Ready
            },
            version: None,
            signed_in_as: None,
            state_detail: None,
            sensitive_env_set: Vec::new(),
            keyring_locked: instance.id == "locked",
            keyring_probed: true,
        }
    }

    fn probe(&self, instance: &HarnessInstanceConfig) -> ProbeResult {
        ProbeResult {
            version: Some(self.0.into()),
            ..self.quick_probe(instance)
        }
    }
}

fn instance() -> HarnessInstanceConfig {
    serde_json::from_value(json!({"id":"fake","kind":"acp","name":"Fake","program":"fake-harness"})).unwrap()
}

fn with_version(
    dir: &TempDir,
    version: &'static str,
    instances: Vec<HarnessInstanceConfig>,
) -> (Service, FakeHarnessHandle, Log) {
    with_keyring(
        dir,
        version,
        instances,
        crowbar_lever::keyring::MemoryKeyring::unlocked(),
    )
}

fn with_keyring(
    dir: &TempDir,
    version: &'static str,
    instances: Vec<HarnessInstanceConfig>,
    keyring: std::sync::Arc<dyn crowbar_lever::keyring::Keyring>,
) -> (Service, FakeHarnessHandle, Log) {
    let settings = LeverSettings {
        instances,
        ..Default::default()
    };
    with_prober(
        dir,
        SettingsManager::in_memory(settings),
        Box::new(Version(version)),
        keyring,
    )
}

fn with_prober(
    dir: &TempDir,
    settings: SettingsManager,
    probe: Box<dyn InstanceProber>,
    keyring: std::sync::Arc<dyn crowbar_lever::keyring::Keyring>,
) -> (Service, FakeHarnessHandle, Log) {
    with_prober_and_fulcrum(dir, settings, probe, keyring, None)
}

fn with_prober_and_fulcrum(
    dir: &TempDir,
    settings: SettingsManager,
    probe: Box<dyn InstanceProber>,
    keyring: std::sync::Arc<dyn crowbar_lever::keyring::Keyring>,
    fulcrum: Option<PathBuf>,
) -> (Service, FakeHarnessHandle, Log) {
    let handle = FakeHarnessHandle::new(full_capabilities());
    let svc = Service::with_settings(
        Store::open(&dir.0.join("lever.db"), unix_now()).unwrap(),
        settings,
        Box::new(handle.factory()),
        probe,
        keyring,
        fulcrum,
        dir.0.join("tool.sock"),
        DEFAULT_IDLE_TIMEOUT,
        DEFAULT_STOP_TIMEOUT,
        DEFAULT_WAKE_QUIET,
        DEFAULT_DISCOVERY_DEBOUNCE,
    );
    (svc, handle, Log::open(dir.0.join("lever.log")).unwrap())
}

#[test]
fn a_saved_offer_waits_for_the_installed_version_before_use() {
    let dir = TempDir::new();
    {
        let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
        read_catalog(&mut svc, &handle, &mut log, &common::home_dir(), "alpha", "high");
    }
    for (version, same) in [("2.4.1", true), ("2.4.2", false)] {
        let (mut svc, handle, mut log) = with_version(&dir, version, vec![instance()]);
        for (peer, query) in [
            (1, json!({"op":"models"})),
            (2, json!({"op":"efforts", "model":"alpha"})),
            (3, json!({"op":"instances"})),
        ] {
            assert!(svc.handle_request(peer, true, false, &query, &mut log).reply.is_none());
        }
        assert_eq!(handle.spawns(), 0);
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        let replies = loop {
            let replies = svc.on_probe_ready(&mut log).replies;
            if replies.iter().any(|r| r.peer_id == 3) {
                break replies;
            }
            assert!(std::time::Instant::now() < deadline);
            std::thread::yield_now();
        };
        if same {
            assert_eq!(handle.spawns(), 0);
            assert_eq!(
                replies.iter().find(|r| r.peer_id == 1).unwrap().message["default"],
                "alpha"
            );
            assert_eq!(
                replies.iter().find(|r| r.peer_id == 2).unwrap().message["efforts"][0]["id"],
                "high"
            );
        } else {
            assert_eq!(replies.len(), 1);
            assert_eq!(handle.spawns(), 1);
            handle.push_event(HarnessEvent::Initialized);
            svc.on_harness_readable(&mut log);
            let calls = handle.take_calls();
            assert!(calls.iter().any(|c| matches!(c, RecordedCall::ProbeModels { .. })));
            assert!(calls.iter().any(|c| matches!(c, RecordedCall::ProbeEfforts { .. })));
        }
    }
}

pub(super) fn settle_instances(svc: &mut Service, log: &mut Log) {
    if svc
        .handle_request(9, true, false, &json!({"op":"instances"}), log)
        .reply
        .is_some()
    {
        return;
    }
    let deadline = std::time::Instant::now() + LIMIT;
    while !svc.on_probe_ready(log).replies.iter().any(|reply| reply.peer_id == 9) {
        assert!(std::time::Instant::now() < deadline);
        std::thread::yield_now();
    }
}

#[test]
fn live_updates_refresh_the_saved_offer_and_keep_only_the_current_folders_efforts() {
    let dir = TempDir::new();
    let cwd = dir.0.to_str().unwrap();
    {
        let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
        let sent = svc
            .handle_request(1, true, false, &json!({"op":"send","cwd":cwd,"text":"one"}), &mut log)
            .reply
            .unwrap();
        let thread = sent["thread"].as_str().unwrap();
        drive_init_and_session(&mut svc, &handle, &mut log, thread, "s", "ask-first");
        for (model, effort) in [("alpha", "low"), ("beta", "high")] {
            handle.set_session_model("s", model);
            handle.set_session_effort(
                "s",
                EffortSelector {
                    current: effort.into(),
                    options: levels(effort),
                },
            );
            handle.push_event(HarnessEvent::CatalogUpdated {
                thread_id: thread.into(),
                catalog: Some(one_model_catalog(model)),
                current_model: Some(model.into()),
                current_mode: None,
                effort_changed: true,
            });
            svc.on_harness_readable(&mut log);
        }
    }
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    let models = svc
        .handle_request(3, true, false, &json!({"op":"models","cwd":cwd}), &mut log)
        .reply
        .unwrap();
    assert_eq!(models["default"], "beta");
    let efforts = |model: &str| json!({"op":"efforts","cwd":cwd,"model":model});
    let beta = svc
        .handle_request(4, true, false, &efforts("beta"), &mut log)
        .reply
        .unwrap();
    assert_eq!(beta["efforts"][0]["id"], "high");
    let alpha = svc
        .handle_request(5, true, false, &efforts("alpha"), &mut log)
        .reply
        .unwrap();
    assert_eq!(alpha["code"], "invalid-model");
    assert_eq!(handle.spawns(), 0);
}

#[test]
fn rotating_a_keyring_value_purges_the_previous_account_without_saving_launch_settings() {
    let dir = TempDir::new();
    let mut inst = instance();
    inst.env.insert("PROFILE".into(), "private-profile".into());
    inst.args = vec!["private-argument".into()];
    inst.config_dir = Some("/private-config".into());
    let (mut svc, handle, mut log) = with_version(&dir, "2.4.1", vec![inst]);
    settle_instances(&mut svc, &mut log);
    let set = |value: &str| json!({"op":"set-instance-secret","instance":"fake","name":"API_KEY","value":value});
    let saved = svc
        .handle_request(1, true, false, &set("private-first"), &mut log)
        .reply
        .unwrap();
    assert_eq!(saved["reply"], "instance", "{saved}");
    settle_instances(&mut svc, &mut log);
    read_catalog(&mut svc, &handle, &mut log, &common::home_dir(), "one", "high");
    let db = rusqlite::Connection::open(dir.0.join("lever.db")).unwrap();
    let (key, bytes): (Vec<u8>, Vec<u8>) = db
        .query_row("SELECT fingerprint, offers FROM harness_catalogs", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .unwrap();
    assert_eq!(key.len(), 32);
    let payload = String::from_utf8(bytes).unwrap();
    assert!(payload.contains("high"));
    assert!(!payload.contains("private"));
    let rotated = svc
        .handle_request(3, true, false, &set("private-next"), &mut log)
        .reply
        .unwrap();
    assert_eq!(rotated["reply"], "instance");
    assert_eq!(
        db.query_row("SELECT count(*) FROM harness_catalogs", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        0
    );
    assert!(
        svc.handle_request(4, true, false, &json!({"op":"models"}), &mut log)
            .reply
            .is_none()
    );
}

#[test]
fn an_added_models_efforts_survive_a_live_catalog_but_stop_applying_when_removed() {
    let dir = TempDir::new();
    let cwd = dir.0.to_str().unwrap();
    let mut config = instance();
    config.models = serde_json::from_value(json!({"added":[{"id":"extra","name":"Extra"}]})).unwrap();
    let query = json!({"op":"efforts","instance":"fake","model":"extra","cwd":cwd});
    {
        let (mut svc, handle, mut log) = with_version(&dir, "2.4.1", vec![config.clone()]);
        settle_instances(&mut svc, &mut log);
        assert!(svc.handle_request(1, true, false, &query, &mut log).reply.is_none());
        handle.push_events([
            HarnessEvent::Initialized,
            HarnessEvent::EffortsProbed {
                target: EffortTarget::new(cwd, "extra"),
                result: Ok(levels("high")),
            },
            HarnessEvent::ModelsProbed {
                cwd: cwd.into(),
                result: Ok(one_model_catalog("main")),
            },
        ]);
        svc.on_harness_readable(&mut log);
    }
    for (settings, added) in [(config, true), (instance(), false)] {
        let (mut svc, handle, mut log) = with_version(&dir, "2.4.1", vec![settings]);
        settle_instances(&mut svc, &mut log);
        let reply = svc.handle_request(2, true, false, &query, &mut log).reply.unwrap();
        if added {
            assert_eq!(reply["efforts"][0]["id"], "high", "{reply}");
        } else {
            assert_eq!(reply["code"], "invalid-model", "{reply}");
        }
        assert_eq!(handle.spawns(), 0);
    }
}

#[test]
fn a_move_checks_the_saved_modes_in_the_threads_folder_before_sending() {
    let dir = TempDir::new();
    let project = dir.0.to_str().unwrap();
    let source = HarnessInstanceConfig {
        id: "source".into(),
        ..instance()
    };
    let settings = vec![instance(), source];
    {
        let (mut svc, handle, mut log) = with_version(&dir, "2.4.1", settings.clone());
        settle_instances(&mut svc, &mut log);
        for (index, (cwd, mode)) in [(common::home_dir().as_str(), "full-access"), (project, "ask-first")]
            .into_iter()
            .enumerate()
        {
            let query = json!({"op":"models","instance":"fake","cwd":cwd});
            assert!(svc.handle_request(1, true, false, &query, &mut log).reply.is_none());
            if index == 0 {
                handle.push_event(HarnessEvent::Initialized);
            }
            let mut catalog = one_model_catalog("main");
            catalog.modes = vec![mode.into()];
            handle.push_event(HarnessEvent::ModelsProbed {
                cwd: cwd.into(),
                result: Ok(catalog),
            });
            assert_eq!(svc.on_harness_readable(&mut log).replies.len(), 1);
        }
    }
    let store = Store::open(&dir.0.join("lever.db"), unix_now()).unwrap();
    let thread = crowbar_lever::store::NewThread {
        project: None,
        title: "Existing",
        cwd: project,
        harness_instance: "source",
        harness_name: "Source",
        mode: "full-access",
    };
    let turn = store.begin_turn("existing", Some(thread), "Earlier", None, 2).unwrap();
    store.finish_turn("existing", turn, &TurnState::Done, None, 3).unwrap();
    let (mut svc, _, mut log) = with_version(&dir, "2.4.1", settings);
    settle_instances(&mut svc, &mut log);
    let request = json!({"op":"send","thread":"existing","text":"Next","instance":"fake"});
    let reply = svc.handle_request(2, true, false, &request, &mut log).reply.unwrap();
    assert_eq!(reply["reply"], "sent", "{reply}");
    let reply = svc
        .handle_request(3, true, false, &json!({"op":"resume","thread":"existing"}), &mut log)
        .reply
        .unwrap();
    assert_eq!(reply["mode"], "ask-first");
    assert_eq!(reply["turns"][1]["mode"], "ask-first");
}

#[test]
fn reconfiguring_disabling_or_removing_one_instance_purges_only_its_rows() {
    let target = HarnessInstanceConfig {
        kind: HarnessKind::OpenCode,
        config_dir: Some("/example/profile".into()),
        ..instance()
    };
    let kept = HarnessInstanceConfig {
        id: "kept".into(),
        ..instance()
    };
    for change in ["profile", "free", "disable", "remove"] {
        let dir = TempDir::new();
        let mut changed = target.clone();
        match change {
            "profile" => changed.config_dir = Some("/example/other".into()),
            "free" => changed.free_hosted_models = true,
            "disable" => changed.enabled = false,
            _ => {}
        }
        let mut after = vec![kept.clone()];
        if change != "remove" {
            after.push(changed);
        }
        let before = vec![target.clone(), kept.clone()];
        for inst in &before {
            let (mut svc, handle, mut log) = with_version(&dir, "2.4.1", before.clone());
            settle_instances(&mut svc, &mut log);
            let query = json!({"op":"models","instance":inst.id});
            assert!(svc.handle_request(1, true, false, &query, &mut log).reply.is_none());
            handle.push_events([
                HarnessEvent::Initialized,
                HarnessEvent::ModelsProbed {
                    cwd: common::home_dir(),
                    result: Ok(one_model_catalog(&inst.id)),
                },
            ]);
            assert_eq!(svc.on_harness_readable(&mut log).replies[0].message["default"], inst.id);
        }
        for settings in [after, before] {
            let (mut svc, handle, mut log) = with_version(&dir, "2.4.1", settings);
            settle_instances(&mut svc, &mut log);
            let db = rusqlite::Connection::open(dir.0.join("lever.db")).unwrap();
            let rows: String = db
                .query_row("SELECT group_concat(instance) FROM harness_catalogs", [], |r| r.get(0))
                .unwrap();
            assert_eq!(rows, "kept", "{change}");
            let query = json!({"op":"models","instance":"kept"});
            assert_eq!(
                svc.handle_request(2, true, false, &query, &mut log).reply.unwrap()["default"],
                "kept"
            );
            assert_eq!(handle.spawns(), 0);
        }
    }
}
