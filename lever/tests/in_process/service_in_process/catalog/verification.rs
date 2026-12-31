use super::*;
use crowbar_lever::keyring::MemoryKeyring;
use std::sync::atomic::{AtomicBool, Ordering};

struct SlowVersion(AtomicBool);

impl InstanceProber for SlowVersion {
    fn quick_probe(&self, inst: &HarnessInstanceConfig) -> ProbeResult {
        Version("2.4.1").quick_probe(inst)
    }

    fn probe(&self, inst: &HarnessInstanceConfig) -> ProbeResult {
        if self.0.fetch_xor(true, Ordering::SeqCst) {
            Version("2.4.1").probe(inst)
        } else {
            self.quick_probe(inst)
        }
    }
}

fn saved(dir: &TempDir) {
    let (mut svc, handle, mut log, _) = build_service(dir, full_capabilities(), None);
    read_catalog(&mut svc, &handle, &mut log, &common::home_dir(), "alpha", "high");
}

fn assert_saved(svc: &mut Service, log: &mut Log) {
    let models = svc.handle_request(6, true, false, &json!({"op":"models"}), log);
    assert_eq!(models.reply.unwrap()["default"], "alpha");
    let reply = svc.handle_request(7, true, false, &json!({"op":"efforts","model":"alpha"}), log);
    assert_eq!(reply.reply.unwrap()["efforts"][0]["id"], "high");
}

fn assert_watches(svc: &Service, path: PathBuf) {
    let mut fds = [libc::pollfd {
        fd: svc.watcher_fd().unwrap(),
        events: libc::POLLIN,
        revents: 0,
    }];
    assert_eq!(crowbar_lever::sys::poll(&mut fds, 0).unwrap(), 0);
    std::fs::write(&path, b"fixture").unwrap();
    assert_eq!(crowbar_lever::sys::poll(&mut fds, 0).unwrap(), 1, "{path:?}");
}

#[test]
fn opencode_discovery_uses_fixture_data_at_the_default_config_dir() {
    let dir = TempDir::new();
    let data = dir.0.join("home/.local/share/opencode");
    std::fs::create_dir_all(&data).unwrap();
    let mut opencode = crowbar_lever::settings::builtin_opencode();
    let default = crowbar_lever::settings::default_opencode_config_dir().unwrap_or_else(|| "~/.config/opencode".into());
    opencode.config_dir = Some(default.display().to_string());
    let (svc, _, _) = with_version(&dir, "2.4.1", vec![opencode]);
    assert_watches(&svc, data.join("opencode.db"));
}

#[test]
fn fake_harness_discovery_follows_fixture_stores_at_start_and_on_reload() {
    let dir = TempDir::new();
    let path = dir.0.join("lever.json");
    let home = dir.0.join("home");
    let account = dir.0.join("account");
    for projects in [home.join(".claude/projects"), account.join("projects")] {
        std::fs::create_dir_all(projects).unwrap();
    }
    let mut claude = crowbar_lever::settings::builtin_claude_code();
    claude.enabled = true;
    claude.program = "fake-harness".into();
    let mut settings = LeverSettings {
        instances: vec![claude],
        ..Default::default()
    };
    let save = |settings: &LeverSettings| crowbar_lever::settings::write_settings_file(&path, settings).unwrap();
    save(&settings);
    let (mut svc, _, mut log) = with_prober(
        &dir,
        SettingsManager::from_file(path.clone()),
        Box::new(Version("2.4.1")),
        MemoryKeyring::unlocked(),
    );
    assert_watches(&svc, home.join(".claude/projects/sentinel"));
    settings.instances[0].config_dir = Some(account.display().to_string());
    save(&settings);
    svc.on_settings_changed(&mut log);
    assert_watches(&svc, account.join("projects/sentinel"));
    settings.instances[0].config_dir = None;
    save(&settings);
    svc.on_settings_changed(&mut log);
    assert_watches(&svc, home.join(".claude/projects/sentinel"));
}

#[test]
fn project_budgets_survive_bad_settings_for_new_groups_and_reconcile_when_corrected() {
    use std::fs;
    let dir = TempDir::new();
    let path = dir.0.join("lever.json");
    let mut settings = LeverSettings {
        version: 8,
        instances: vec![instance()],
        ..Default::default()
    };
    settings.delegation.resources = serde_json::from_value(json!({
        "cpu_percent":{"default":{"maximum":75}},"memory_mib":{"default":{"maximum":128}}
    }))
    .unwrap();
    let save = || crowbar_lever::settings::write_settings_file(&path, &settings).unwrap();
    save();
    let (mut svc, handle, mut log) = with_prober(
        &dir,
        SettingsManager::from_file(path.clone()),
        Box::new(Version("2.4.1")),
        MemoryKeyring::unlocked(),
    );
    settle_instances(&mut svc, &mut log);
    let groups = dir.0.join("groups");
    fs::create_dir(&groups).unwrap();
    fs::write(groups.join("cgroup.procs"), "").unwrap();
    svc.set_cgroup_root_for_test(groups.clone(), &mut log);
    let folder = dir.0.join("Books");
    fs::create_dir(&folder).unwrap();
    let open = json!({"op":"open-project","path":folder});
    let opened = svc
        .handle_request(1, true, false, &open, &mut log)
        .reply
        .unwrap_or_else(|| project_reply(&mut svc, &mut log, 1));
    let project = opened["project"].as_str().unwrap();
    let group = groups.join("threads/.projects").join(project);
    fs::create_dir_all(&group).unwrap();
    fs::write(group.join("cgroup.procs"), "").unwrap();
    fs::write(group.join("cgroup.events"), "populated 0").unwrap();
    let clear = || {
        fs::write(group.join("cpu.max"), "max 100000").unwrap();
        fs::write(group.join("memory.max"), "max").unwrap();
    };
    let limits = || {
        (
            fs::read_to_string(group.join("cpu.max")).unwrap(),
            fs::read_to_string(group.join("memory.max")).unwrap(),
        )
    };
    clear();
    fs::write(&path, b"{ not valid").unwrap();
    svc.on_settings_changed(&mut log);
    let status = svc
        .handle_request(1, true, false, &json!({"op":"status"}), &mut log)
        .reply
        .unwrap();
    assert!(status["settings_error"].as_str().is_some(), "{status}");
    let send = json!({"op":"send","text":"Read","cwd":folder,"project":project,"instance":"fake"});
    let sent = svc
        .handle_request(1, true, false, &send, &mut log)
        .reply
        .unwrap_or_else(|| project_reply(&mut svc, &mut log, 1));
    let thread = sent["thread"].as_str().unwrap_or_else(|| panic!("{sent}"));
    drive_init_and_session(&mut svc, &handle, &mut log, thread, "book", "ask-first");
    let during = limits();
    clear();
    save();
    svc.on_settings_changed(&mut log);
    let expected = ("75000 100000\n".to_owned(), "134217728\n".to_owned());
    assert_eq!((during, limits()), (expected.clone(), expected));
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn a_transient_version_failure_keeps_saved_offers_until_a_successful_check() {
    let dir = TempDir::new();
    saved(&dir);
    let settings = SettingsManager::in_memory(LeverSettings {
        instances: vec![instance()],
        ..Default::default()
    });
    let (mut svc, handle, mut log) = with_prober(
        &dir,
        settings,
        Box::new(SlowVersion(AtomicBool::new(false))),
        MemoryKeyring::unlocked(),
    );
    settle_instances(&mut svc, &mut log);
    let check = svc.handle_request(8, true, false, &json!({"op":"check-instances"}), &mut log);
    assert!(check.reply.is_none(), "{:?}", check.reply);
    settle_instances(&mut svc, &mut log);
    assert_saved(&mut svc, &mut log);
    assert_eq!(handle.spawns(), 0);
}

#[test]
fn a_later_version_timeout_suspends_the_previous_catalog_and_its_writes() {
    let dir = TempDir::new();
    saved(&dir);
    {
        let settings = SettingsManager::in_memory(LeverSettings {
            instances: vec![instance()],
            ..Default::default()
        });
        let (mut svc, handle, mut log) = with_prober(
            &dir,
            settings,
            Box::new(SlowVersion(AtomicBool::new(true))),
            MemoryKeyring::unlocked(),
        );
        settle_instances(&mut svc, &mut log);
        assert_saved(&mut svc, &mut log);
        let check = svc.handle_request(8, true, false, &json!({"op":"check-instances"}), &mut log);
        assert!(check.reply.is_none());
        settle_instances(&mut svc, &mut log);
        read_catalog(&mut svc, &handle, &mut log, &common::home_dir(), "beta", "low");
        assert_eq!(handle.spawns(), 1);
    }
    let (mut svc, handle, mut log) = with_version(&dir, "2.4.1", vec![instance()]);
    settle_instances(&mut svc, &mut log);
    assert_saved(&mut svc, &mut log);
    assert_eq!(handle.spawns(), 0);
}

#[test]
fn unreadable_settings_do_not_prune_the_saved_instances() {
    let dir = TempDir::new();
    saved(&dir);
    {
        let path = dir.0.join("settings.json");
        std::fs::write(&path, "{").unwrap();
        let settings = SettingsManager::from_file(path);
        assert!(settings.error().is_some());
        let (mut svc, _, mut log) = with_prober(&dir, settings, Box::new(Version("2.4.1")), MemoryKeyring::unlocked());
        settle_instances(&mut svc, &mut log);
    }
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    assert_saved(&mut svc, &mut log);
    assert_eq!(handle.spawns(), 0);
}

#[test]
fn an_early_live_catalog_keeps_verified_efforts_for_other_models_on_restart() {
    let dir = TempDir::new();
    saved(&dir);
    {
        let (mut svc, handle, mut log) = with_version(&dir, "2.4.1", vec![instance()]);
        let sent = svc
            .handle_request(
                1,
                true,
                false,
                &json!({"op":"send","instance":"fake","text":"one"}),
                &mut log,
            )
            .reply
            .unwrap();
        let thread = sent["thread"].as_str().unwrap();
        drive_init_and_session(&mut svc, &handle, &mut log, thread, "s", "ask-first");
        let mut catalog = one_model_catalog("beta");
        catalog.models.push(one_model_catalog("alpha").models.remove(0));
        catalog.efforts.insert("beta".into(), levels("low"));
        handle.push_event(HarnessEvent::CatalogUpdated {
            thread_id: thread.into(),
            catalog: Some(catalog),
            current_model: None,
            current_mode: None,
            effort_changed: false,
        });
        let live = svc.on_harness_readable(&mut log);
        assert!(
            live.broadcasts
                .iter()
                .any(|b| b.message["event"] == "models" && b.message["default"] == "beta")
        );
        let deadline = std::time::Instant::now() + LIMIT;
        let broadcasts = loop {
            let ready = svc.on_probe_ready(&mut log);
            if !ready.broadcasts.is_empty() {
                break ready.broadcasts;
            }
            assert!(std::time::Instant::now() < deadline);
            std::thread::yield_now();
        };
        assert!(
            broadcasts
                .iter()
                .any(|b| b.message["event"] == "models" && b.message["default"] == "alpha")
        );
        assert_saved(&mut svc, &mut log);
        assert_eq!(handle.spawns(), 1);
    }
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    assert_saved(&mut svc, &mut log);
    let query = json!({"op":"efforts","model":"beta"});
    assert_eq!(
        svc.handle_request(9, true, false, &query, &mut log).reply.unwrap()["efforts"][0]["id"],
        "low"
    );
    assert_eq!(handle.spawns(), 0);
}

#[test]
fn a_global_refresh_cannot_restore_a_late_project_result() {
    let dir = TempDir::new();
    let query = json!({"op":"models","cwd":dir.0});
    {
        let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
        assert!(svc.handle_request(1, true, false, &query, &mut log).reply.is_none());
        handle.push_event(HarnessEvent::Initialized);
        svc.on_harness_readable(&mut log);
        let refresh = json!({"op":"models","refresh":true});
        assert!(svc.handle_request(2, true, false, &refresh, &mut log).reply.is_none());
        handle.push_events([
            HarnessEvent::ModelsProbed {
                cwd: dir.0.to_string_lossy().into_owned(),
                result: Ok(one_model_catalog("stale")),
            },
            HarnessEvent::ModelsProbed {
                cwd: common::home_dir(),
                result: Ok(one_model_catalog("old-home")),
            },
        ]);
        svc.on_harness_readable(&mut log);
        svc.on_wake(&mut log);
        let db = rusqlite::Connection::open(dir.0.join("lever.db")).unwrap();
        let rows: i64 = db
            .query_row("SELECT count(*) FROM harness_catalogs", [], |r| r.get(0))
            .unwrap();
        assert_eq!(rows, 0);
    }
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    assert!(svc.handle_request(3, true, false, &query, &mut log).reply.is_none());
    assert_eq!(handle.spawns(), 1);
}

#[test]
fn a_busy_adapter_keeps_its_pending_read_and_reports_a_retryable_choice_check() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    let cwd = common::home_dir();
    read_catalog(&mut svc, &handle, &mut log, &cwd, "alpha", "low");
    handle.take_calls();
    let query = json!({"op":"models","cwd":dir.0});
    assert!(svc.handle_request(3, true, false, &query, &mut log).reply.is_none());
    for (model, effort) in [("alpha", Some("high")), ("beta", None)] {
        let mut check = Service::check_catalog_choice_for_test(10, "fake", &cwd, model, effort);
        let std::task::Poll::Ready(Err(outcome)) = check(&mut svc, &mut log) else {
            panic!("expected the busy probe to refuse a recheck");
        };
        let reply = outcome.reply.unwrap();
        assert_eq!(reply["code"], "working", "{reply}");
        assert_eq!(reply["message"], "The harness is busy. Try again shortly.");
    }
    assert_eq!(handle.spawns(), 1);
    assert!(
        !handle
            .take_calls()
            .iter()
            .any(|call| matches!(call, RecordedCall::Stopped))
    );
    handle.push_event(HarnessEvent::ModelsProbed {
        cwd: dir.0.to_string_lossy().into_owned(),
        result: Ok(one_model_catalog("gamma")),
    });
    let replies = svc.on_harness_readable(&mut log).replies;
    assert_eq!(replies.len(), 1);
    assert_eq!(replies[0].peer_id, 3);
    assert_eq!(replies[0].message["default"], "gamma");
}

#[test]
fn a_model_or_effort_miss_rechecks_an_idle_adapter_before_rejecting_the_choice() {
    for (model, effort) in [("alpha", Some("high")), ("beta", None)] {
        let dir = TempDir::new();
        let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
        let cwd = common::home_dir();
        assert!(
            svc.handle_request(1, true, false, &json!({"op":"models"}), &mut log)
                .reply
                .is_none()
        );
        handle.push_event(HarnessEvent::Initialized);
        svc.on_harness_readable(&mut log);
        let mut first = one_model_catalog("alpha");
        first.efforts.insert("alpha".into(), levels("low"));
        handle.push_event(HarnessEvent::ModelsProbed {
            cwd: cwd.clone(),
            result: Ok(first),
        });
        assert_eq!(svc.on_harness_readable(&mut log).replies[0].message["default"], "alpha");
        assert_eq!(handle.spawns(), 1);
        handle.take_calls();
        let mut check = Service::check_catalog_choice_for_test(10, "fake", &cwd, model, effort);
        assert!(check(&mut svc, &mut log).is_pending());
        assert_eq!(handle.spawns(), 2, "{model}");
        assert!(handle.take_calls().iter().any(|c| matches!(c, RecordedCall::Stopped)));
        handle.push_event(HarnessEvent::Initialized);
        svc.on_harness_readable(&mut log);
        if effort.is_some() {
            assert!(
                handle
                    .take_calls()
                    .iter()
                    .any(|c| matches!(c, RecordedCall::ProbeEfforts {model, ..} if model == "alpha"))
            );
            handle.push_event(HarnessEvent::EffortsProbed {
                target: EffortTarget::new(cwd, model),
                result: Ok(levels("high")),
            });
        } else {
            assert!(
                handle
                    .take_calls()
                    .iter()
                    .any(|c| matches!(c, RecordedCall::ProbeModels { .. }))
            );
            handle.push_event(HarnessEvent::ModelsProbed {
                cwd,
                result: Ok(one_model_catalog("beta")),
            });
        }
        svc.on_harness_readable(&mut log);
        assert!(matches!(check(&mut svc, &mut log), std::task::Poll::Ready(Ok(()))));
        assert_eq!(handle.spawns(), 2);
    }
}

fn saved_project(dir: &TempDir, book: &str) -> serde_json::Value {
    std::fs::create_dir(book).unwrap();
    let (mut svc, handle, mut log, _) = build_service(dir, full_capabilities(), None);
    read_catalog(&mut svc, &handle, &mut log, &common::home_dir(), "shared", "low");
    let open = json!({"op":"open-project","path":book});
    assert!(svc.handle_request(1, true, false, &open, &mut log).reply.is_none());
    let project = project_reply(&mut svc, &mut log, 1)["project"].clone();
    assert!(project.is_string());
    read_catalog(&mut svc, &handle, &mut log, book, "shared", "high");
    project
}

#[test]
fn a_restored_project_catalog_checks_first_turn_choices_in_the_destination() {
    let dir = TempDir::new();
    let book = dir.0.join("Book");
    let project = saved_project(&dir, book.to_str().unwrap());
    let (mut svc, handle, mut log) = with_version(&dir, "2.4.1", vec![instance()]);
    settle_instances(&mut svc, &mut log);
    let start = json!({"op":"send","project":project,"cwd":book,"text":"write","model":"shared","effort":"high"});
    for (field, value, code) in [
        ("model", "missing", "invalid-model"),
        ("effort", "low", "invalid-effort"),
        ("mode", "full-access", "invalid-mode"),
    ] {
        let mut request = start.clone();
        request[field] = json!(value);
        assert!(svc.handle_request(1, false, false, &request, &mut log).reply.is_none());
        let refused = project_reply(&mut svc, &mut log, 1);
        assert_eq!(refused["code"], code, "{refused}");
    }
    let listed = svc.handle_request(2, true, false, &json!({"op":"list"}), &mut log);
    assert_eq!(listed.reply.unwrap()["threads"], json!([]));
    assert_eq!(handle.spawns(), 0);
    assert!(svc.handle_request(1, false, false, &start, &mut log).reply.is_none());
    let sent = project_reply(&mut svc, &mut log, 1);
    assert_eq!(sent["turn"], 1, "{sent}");
    let listed = svc.handle_request(2, true, false, &json!({"op":"list"}), &mut log);
    let threads = &listed.reply.unwrap()["threads"];
    assert_eq!(threads.as_array().unwrap().len(), 1);
    assert_eq!(threads[0]["project"], project);
    assert_eq!(threads[0]["cwd"], book.to_str().unwrap());
    assert_eq!(threads[0]["effort"], "high");
}

#[test]
fn a_draft_receipt_requires_the_same_folder_and_the_exact_saved_choices_after_restart() {
    let dir = TempDir::new();
    let book = dir.0.join("Book");
    let original = dir.0.join("Original");
    let project = saved_project(&dir, book.to_str().unwrap());
    let (mut svc, handle, mut log) = with_version(&dir, "2.4.1", vec![instance()]);
    settle_instances(&mut svc, &mut log);
    std::fs::rename(&book, &original).unwrap();
    std::fs::create_dir(&book).unwrap();
    for (attempt, effort, failure) in [
        (1, "high", Some("project-error")),
        (2, "low", Some("invalid-effort")),
        (3, "high", None),
    ] {
        let key = format!("{attempt:032x}");
        let send = json!({
            "op":"send", "draft_key":key, "project":project, "cwd":book, "text":"write",
            "instance":"fake", "model":"shared", "effort":effort, "mode":"ask-first"
        });
        assert!(svc.handle_request(1, false, false, &send, &mut log).reply.is_none());
        let reply = project_reply(&mut svc, &mut log, 1);
        let check = json!({"op":"resolve-draft","key":key});
        let receipt = svc.handle_request(2, false, false, &check, &mut log).reply.unwrap();
        assert_eq!(receipt["reply"], "draft-resolved", "{receipt}");
        if let Some(code) = failure {
            assert_eq!(reply["code"], code, "{reply}");
            assert!(receipt["thread"].is_null());
            assert_eq!(handle.spawns(), 0);
        } else {
            assert_eq!(reply["reply"], "sent", "{reply}");
            assert_eq!(receipt["thread"], reply["thread"]);
            assert_eq!(handle.spawns(), 1);
        }
        if attempt == 1 {
            std::fs::remove_dir(&book).unwrap();
            std::fs::rename(&original, &book).unwrap();
        }
    }
}

#[test]
fn a_saved_project_checks_the_folder_only_for_peers_still_waiting_for_choices() {
    let dir = TempDir::new();
    let book = dir.0.join("Book");
    saved_project(&dir, book.to_str().unwrap());
    let (mut svc, handle, mut log) = with_version(&dir, "2.4.1", vec![instance()]);
    let before = svc.wait_poll_fds().len();
    let query = json!({"op":"efforts","cwd":book,"model":"shared"});
    for peer in [1, 2] {
        assert!(svc.handle_request(peer, true, false, &query, &mut log).reply.is_none());
    }
    svc.on_peer_gone(1);
    settle_instances(&mut svc, &mut log);
    assert_eq!(svc.wait_poll_fds().len(), before + 1);
    let levels = project_reply(&mut svc, &mut log, 2);
    assert_eq!(levels["efforts"][0]["id"], "high", "{levels}");
    assert_eq!(svc.wait_poll_fds().len(), before);
    assert_eq!(handle.spawns(), 0);
}

#[test]
fn a_project_replaced_while_verifying_the_saved_catalog_cannot_supply_choices() {
    let dir = TempDir::new();
    let book = dir.0.join("Book");
    saved_project(&dir, book.to_str().unwrap());
    let (mut svc, handle, mut log) = with_version(&dir, "2.4.1", vec![instance()]);
    let before = svc.wait_poll_fds().len();
    for (peer, query) in [
        (1, json!({"op":"models","cwd":book})),
        (2, json!({"op":"efforts","cwd":book,"model":"shared"})),
    ] {
        assert!(svc.handle_request(peer, true, false, &query, &mut log).reply.is_none());
    }
    let deadline = std::time::Instant::now() + LIMIT;
    while svc.wait_poll_fds().len() > before {
        assert!(svc.on_wake(&mut log).replies.is_empty());
        assert!(std::time::Instant::now() < deadline);
        std::thread::yield_now();
    }
    std::fs::rename(&book, dir.0.join("Original")).unwrap();
    std::fs::create_dir(&book).unwrap();
    let mut peers = Vec::new();
    while peers.len() < 2 {
        let mut replies = svc.on_probe_ready(&mut log).replies;
        replies.extend(svc.on_wake(&mut log).replies);
        for reply in replies {
            assert_eq!(reply.message["code"], "project-error", "{}", reply.message);
            peers.push(reply.peer_id);
        }
        assert!(std::time::Instant::now() < deadline);
        std::thread::yield_now();
    }
    peers.sort_unstable();
    assert_eq!(peers, [1, 2]);
    assert_eq!(handle.spawns(), 0);
}

#[test]
fn saved_folder_choices_wait_for_the_project_harness_without_pinning_the_global_one() {
    let dir = TempDir::new();
    let book = dir.0.join("Book");
    std::fs::create_dir(&book).unwrap();
    let global = HarnessInstanceConfig {
        id: "global".into(),
        name: "Global".into(),
        ..instance()
    };
    let instances = vec![global.clone(), instance()];
    let start = json!({"instance":"fake","model":"shared","effort":"high"});
    let project = {
        let (mut svc, handle, mut log) = with_version(&dir, "2.4.1", instances.clone());
        settle_instances(&mut svc, &mut log);
        let open = json!({"op":"open-project","path":book});
        assert!(svc.handle_request(1, true, false, &open, &mut log).reply.is_none());
        let project = project_reply(&mut svc, &mut log, 1)["project"].clone();
        read_catalog(&mut svc, &handle, &mut log, book.to_str().unwrap(), "shared", "low");
        drop(svc);
        let (mut svc, handle, mut log) = with_version(&dir, "2.4.1", vec![instance(), global]);
        settle_instances(&mut svc, &mut log);
        read_catalog(&mut svc, &handle, &mut log, book.to_str().unwrap(), "shared", "high");
        let change = json!({"op":"set-project-start","project":project,"expected":{},"start":start});
        assert!(svc.handle_request(1, true, false, &change, &mut log).reply.is_none());
        let saved = project_reply(&mut svc, &mut log, 1);
        assert_eq!(saved["reply"], "project-saved", "{saved}");
        project
    };
    for (query, key, expected) in [
        (json!({"op":"models","cwd":book}), "instance", json!("fake")),
        (
            json!({"op":"efforts","cwd":book,"model":"shared"}),
            "efforts",
            json!([{"id":"high","name":"HIGH"}]),
        ),
        (
            json!({"op":"models","cwd":book,"instance":"global"}),
            "instance",
            json!("global"),
        ),
        (
            json!({"op":"efforts","cwd":book,"instance":"global","model":"shared"}),
            "efforts",
            json!([{"id":"low","name":"LOW"}]),
        ),
        (
            json!({"op":"send","project":project,"cwd":book,"text":"write"}),
            "reply",
            json!("sent"),
        ),
    ] {
        let (mut svc, handle, mut log) = with_version(&dir, "2.4.1", instances.clone());
        assert!(svc.handle_request(1, true, false, &query, &mut log).reply.is_none());
        settle_instances(&mut svc, &mut log);
        let result = project_reply(&mut svc, &mut log, 1);
        assert_eq!(result[key], expected, "{query} gave {result}");
        if query["op"] == "models" {
            assert_eq!(result["project_start"], start);
        }
        if query["op"] == "send" {
            let listed = svc.handle_request(2, true, false, &json!({"op":"list"}), &mut log);
            let row = &listed.reply.unwrap()["threads"][0];
            assert_eq!(row["instance"], "fake", "{row}");
            assert_eq!(row["effort"], "high", "{row}");
            let query = json!({"op":"models","cwd":book});
            let pending = svc.handle_thread_request(3, true, row["thread"].as_str().unwrap(), &query, &mut log);
            assert!(pending.reply.is_none(), "{:?}", pending.reply);
            let offered = project_reply(&mut svc, &mut log, 3);
            assert_eq!(offered["instance"], "global", "{offered}");
            assert!(offered.get("project_start").is_none());
        } else {
            assert_eq!(handle.spawns(), 0);
        }
    }
}

#[test]
fn a_first_message_refused_when_saved_catalog_verification_finishes_names_the_draft() {
    let dir = TempDir::new();
    let book = dir.0.join("Book");
    std::fs::create_dir(&book).unwrap();
    {
        let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
        read_catalog(&mut svc, &handle, &mut log, book.to_str().unwrap(), "writer", "high");
    }
    let (mut svc, handle, mut log) = with_version(&dir, "2.4.1", vec![instance()]);
    let key = "0123456789abcdef0123456789abcdef";
    let send = json!({"op":"send","project":"p-gone","cwd":book,"text":"write","draft_key":key});
    let start = svc.handle_request(1, false, false, &send, &mut log);
    assert!(start.reply.is_none(), "{:?}", start.reply);
    let deadline = std::time::Instant::now() + LIMIT;
    let refusal = loop {
        if let Some(reply) = svc.on_probe_ready(&mut log).replies.pop() {
            break reply;
        }
        assert!(std::time::Instant::now() < deadline);
        std::thread::yield_now();
    };
    assert_eq!(refusal.peer_id, 1);
    assert_eq!(refusal.message["code"], "project-error");
    assert_eq!(refusal.message["request"], key);
    let resolve = json!({"op":"resolve-draft","key":key});
    let receipt = svc.handle_request(1, false, false, &resolve, &mut log).reply.unwrap();
    assert_eq!(receipt["reply"], "draft-resolved");
    assert_eq!(receipt["key"], key);
    assert!(receipt["thread"].is_null());
    assert_eq!(handle.spawns(), 0);
}

#[test]
fn stopping_or_disconnecting_during_saved_catalog_verification_withdraws_only_the_first_message() {
    let dir = TempDir::new();
    let book = dir.0.join("Book");
    let project = saved_project(&dir, book.to_str().unwrap());
    for stop in [false, true] {
        let (mut svc, handle, mut log) = with_version(&dir, "2.4.1", vec![instance()]);
        let key = "0123456789abcdef0123456789abcdef";
        let send = json!({"op":"send","project":project,"cwd":book,"text":"write","draft_key":key});
        let models = json!({"op":"models","cwd":book});
        assert!(svc.handle_request(1, false, false, &send, &mut log).reply.is_none());
        assert!(svc.handle_request(2, true, false, &models, &mut log).reply.is_none());
        if stop {
            let stopped = svc.handle_request(3, true, false, &json!({"op":"stop-all"}), &mut log);
            assert_eq!(stopped.reply.unwrap()["stopped"], json!([]));
            let replies = svc.take_peer_replies();
            assert_eq!(replies.len(), 1);
            assert_eq!(replies[0].peer_id, 1);
            assert_eq!(replies[0].message["code"], "refused");
            assert_eq!(replies[0].message["request"], key);
            assert!(replies[0].message["message"].as_str().unwrap().contains("stopped"));
            let resolve = json!({"op":"resolve-draft", "key":key});
            let receipt = svc.handle_request(1, false, false, &resolve, &mut log).reply.unwrap();
            assert_eq!(receipt["reply"], "draft-resolved");
            assert_eq!(receipt["key"], key);
            assert!(receipt["thread"].is_null());
        } else {
            svc.on_peer_gone(1);
        }
        settle_instances(&mut svc, &mut log);
        let offered = project_reply(&mut svc, &mut log, 2);
        assert_eq!(offered["default"], "shared", "{offered}");
        let listed = svc.handle_request(4, true, false, &json!({"op":"list"}), &mut log);
        assert_eq!(listed.reply.unwrap()["threads"], json!([]));
        assert_eq!(handle.spawns(), 0);
        assert!(svc.take_peer_replies().is_empty());
    }
}

#[test]
fn a_changed_harness_version_invalidates_the_offer_without_erasing_the_project_choice() {
    let dir = TempDir::new();
    let book = dir.0.join("Book");
    let project = saved_project(&dir, book.to_str().unwrap());
    let start = json!({"instance":"fake","model":"shared","effort":"high"});
    {
        let (mut svc, handle, mut log) = with_version(&dir, "2.4.1", vec![instance()]);
        let change = json!({"op":"set-project-start","project":project,"expected":{},"start":start});
        assert!(svc.handle_request(1, true, false, &change, &mut log).reply.is_none());
        settle_instances(&mut svc, &mut log);
        let saved = project_reply(&mut svc, &mut log, 1);
        assert_eq!(saved["reply"], "project-saved", "{saved}");
        assert_eq!(handle.spawns(), 0);
    }
    let (mut svc, handle, mut log) = with_version(&dir, "2.4.2", vec![instance()]);
    let send = json!({"op":"send","project":project,"cwd":book,"text":"write","expected_start":start});
    assert!(svc.handle_request(1, false, false, &send, &mut log).reply.is_none());
    settle_instances(&mut svc, &mut log);
    let refused = project_reply(&mut svc, &mut log, 1);
    assert_eq!(refused["code"], "invalid-model", "{refused}");
    let projects = svc.handle_request(2, true, false, &json!({"op":"projects"}), &mut log);
    assert_eq!(projects.reply.unwrap()["projects"][0]["start"], start);
    let listed = svc.handle_request(3, true, false, &json!({"op":"list"}), &mut log);
    assert_eq!(listed.reply.unwrap()["threads"], json!([]));
    assert_eq!(handle.spawns(), 0);
}
