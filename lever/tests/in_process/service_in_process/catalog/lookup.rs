mod project_probes;
mod project_sends;

use super::*;
use serde_json::Value;
use std::time::Instant;

struct Caller {
    thread: String,
    auth: String,
    token: String,
}

impl Caller {
    fn start(svc: &mut Service, handle: &FakeHarnessHandle, log: &mut Log, dir: &TempDir) -> Self {
        let sent = svc
            .handle_request(
                1,
                true,
                false,
                &json!({"op":"send", "text":"find choices", "instance":"fake", "cwd":dir.0, "mode":"plan"}),
                log,
            )
            .reply
            .unwrap_or_else(|| project_reply(svc, log, 1));
        assert_eq!(sent["reply"], "sent", "{sent}");
        let thread = sent["thread"].as_str().unwrap().to_owned();
        drive_init_and_session(svc, handle, log, &thread, "main", "plan");
        wait_for_project_prompt(svc, handle, log, &thread, 1);
        let (auth, token) = mcp_credentials(handle, &thread);
        handle.take_calls();
        Self { thread, auth, token }
    }

    fn call(&self, args: Value) -> Value {
        json!({"op":"mcp-call","tool":"list_harnesses","auth":self.auth,"session":self.token,"meta_session":"main","arguments":args})
    }

    fn begin(&self, svc: &mut Service, log: &mut Log, peer: u64, args: Value) {
        let result = svc.handle_request(peer, false, true, &self.call(args), log);
        assert!(result.reply.is_none(), "{:?}", result.reply);
        assert!(result.broadcasts.is_empty());
    }
}

fn received(svc: &mut Service, log: &mut Log, peer: u64) -> Value {
    let deadline = Instant::now() + LIMIT;
    loop {
        if let Some(reply) = svc.on_wake(log).replies.into_iter().find(|r| r.peer_id == peer) {
            return reply.message;
        }
        assert!(Instant::now() < deadline, "catalog reply did not arrive");
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn payload(reply: &Value) -> Value {
    assert_eq!(reply["ok"], true, "{reply}");
    let text = reply["text"].as_str().unwrap();
    assert!(text.len() <= 64 * 1024);
    serde_json::from_str(text).unwrap()
}

fn neon() -> ModelCatalog {
    let mut catalog = one_model_catalog("org/neon-8");
    catalog.models[0].name = "Neon 8".into();
    catalog.models[0].provider = Some(("gem".into(), "Gemini".into()));
    catalog.modes = vec!["plan".into(), "ask-first".into()];
    catalog
}

fn finish_models(svc: &mut Service, handle: &FakeHarnessHandle, log: &mut Log, dir: &TempDir, catalog: ModelCatalog) {
    handle.push_event(HarnessEvent::Initialized);
    svc.on_harness_readable(log);
    let dirs: Vec<_> = handle
        .take_calls()
        .into_iter()
        .filter_map(|c| match c {
            RecordedCall::ProbeModels { cwd } => Some(cwd),
            _ => None,
        })
        .collect();
    assert_eq!(dirs, [dir.0.to_str().unwrap()]);
    handle.push_event(HarnessEvent::ModelsProbed {
        cwd: dirs[0].clone(),
        result: Ok(catalog),
    });
    svc.on_harness_readable(log);
}

fn wait_for_effort(svc: &mut Service, handle: &FakeHarnessHandle, log: &mut Log, dir: &TempDir) {
    let deadline = Instant::now() + LIMIT;
    loop {
        let wake = svc.on_wake(log);
        assert!(wake.replies.is_empty(), "{:?}", wake.replies[0].message);
        let probes: Vec<_> = handle
            .take_calls()
            .into_iter()
            .filter_map(|c| match c {
                RecordedCall::ProbeEfforts { cwd, model } => Some((cwd, model)),
                _ => None,
            })
            .collect();
        if !probes.is_empty() {
            assert_eq!(probes, [(dir.0.to_str().unwrap().to_owned(), "org/neon-8".to_owned())]);
            return;
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn partial_provider_model_and_effort_search_probes_only_the_match_then_survives_restart() {
    let dir = TempDir::new();
    let args = json!({"search":"FAke GEMi NeOn 8 hiG", "instance":"fake"});
    for cold in [true, false] {
        let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
        let caller = Caller::start(&mut svc, &handle, &mut log, &dir);
        let starts = handle.spawns();
        caller.begin(&mut svc, &mut log, 7, args.clone());
        if cold {
            assert_eq!(handle.spawns(), starts + 1);
            let mut catalog = neon();
            for i in 0..8 {
                catalog.models.push(ModelOption {
                    auto_unavailable: false,
                    id: format!("org/neon-{i}"),
                    name: format!("Neon {i}"),
                    provider: Some(("gem".into(), "Gemini".into())),
                });
            }
            finish_models(&mut svc, &handle, &mut log, &dir, catalog);
            wait_for_effort(&mut svc, &handle, &mut log, &dir);
            handle.push_event(HarnessEvent::EffortsProbed {
                target: EffortTarget::new(dir.0.to_string_lossy().into_owned(), "org/neon-8"),
                result: Ok(levels("high")),
            });
            svc.on_harness_readable(&mut log);
        }
        let result = payload(&received(&mut svc, &mut log, 7));
        assert_eq!(result["instances"].as_array().unwrap().len(), 1);
        let harness = &result["instances"][0];
        assert_eq!(harness["id"], "fake");
        assert_eq!(harness["kind"], "acp");
        assert_eq!(harness["state"], "ready");
        assert_eq!(harness["modes"], json!(["plan", "ask-first"]));
        assert_eq!(harness["default_model"], "org/neon-8");
        assert_eq!(
            harness["models"],
            json!([{"id":"org/neon-8","name":"Neon 8","provider":"gem","provider_name":"Gemini","starred":false,"efforts_known":true,"efforts":[{"id":"high","name":"HIGH"}]}])
        );
        if !cold {
            assert_eq!(handle.spawns(), starts);
            assert!(handle.take_calls().is_empty());
        }
    }
}

#[test]
fn a_general_lookup_never_probes_efforts_and_an_explicit_refresh_can_replace_them() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    let caller = Caller::start(&mut svc, &handle, &mut log, &dir);
    for refresh in [false, true] {
        caller.begin(&mut svc, &mut log, 10, json!({"refresh":refresh}));
        let mut catalog = neon();
        if refresh {
            catalog.efforts.insert("org/neon-8".into(), Vec::new());
        }
        finish_models(&mut svc, &handle, &mut log, &dir, catalog);
        let result = payload(&received(&mut svc, &mut log, 10));
        let model = &result["instances"][0]["models"][0];
        assert_eq!(model["efforts_known"], refresh);
        assert_eq!(model["efforts"], json!([]));
        assert!(handle.take_calls().is_empty());
    }
}

#[test]
fn search_reaches_past_the_preview_and_applies_the_persons_model_settings() {
    let dir = TempDir::new();
    let mut config = instance();
    config.models = serde_json::from_value(json!({
        "hidden":["hidden"],
        "starred":["choice-990","hidden"],
        "order":["choice-75"],
        "added":[{"id":"extra","name":"Added","provider":"local","provider_name":"Extra Labs"}]
    }))
    .unwrap();
    let (mut svc, handle, mut log) = with_version(&dir, "2.4.1", vec![config]);
    settle_instances(&mut svc, &mut log);
    let caller = Caller::start(&mut svc, &handle, &mut log, &dir);
    let mut catalog = one_model_catalog("hidden");
    catalog.efforts.insert("hidden".into(), Vec::new());
    for i in 0..1000 {
        let id = format!("choice-{i}");
        catalog.efforts.insert(id.clone(), levels("high"));
        catalog.models.push(ModelOption {
            auto_unavailable: false,
            id,
            name: format!("Modele {i}"),
            provider: Some(("org".into(), "Café".into())),
        });
    }
    caller.begin(&mut svc, &mut log, 10, json!({}));
    finish_models(&mut svc, &handle, &mut log, &dir, catalog);
    let reply = payload(&received(&mut svc, &mut log, 10));
    let inst = &reply["instances"][0];
    assert!(inst["default_model"].is_null());
    assert!(!reply.to_string().contains("hidden"));
    assert_eq!(inst["models"][0]["id"], "choice-990");
    assert_eq!(inst["models"][0]["starred"], true);
    assert_eq!(inst["models"][1]["id"], "choice-75");
    assert_eq!(inst["models"].as_array().unwrap().len(), 9);
    assert_eq!(inst["omitted"], 992);
    assert!(reply["note"].as_str().unwrap().contains("full catalog"));
    for (args, expected) in [
        (json!({"search":"ACP CAFÉ 875 high"}), "choice-875"),
        (json!({"search":"hidden","include_hidden":true}), "hidden"),
    ] {
        caller.begin(&mut svc, &mut log, 10, args);
        let reply = payload(&received(&mut svc, &mut log, 10));
        let models = &reply["instances"][0]["models"];
        assert_eq!(models.as_array().unwrap().len(), 1);
        assert_eq!(models[0]["id"], expected);
    }
    assert!(handle.take_calls().is_empty());
    caller.begin(&mut svc, &mut log, 10, json!({"search":"extra labs"}));
    let deadline = Instant::now() + LIMIT;
    while !handle
        .calls()
        .iter()
        .any(|c| matches!(c, RecordedCall::ProbeEfforts { model, .. } if model == "extra"))
    {
        assert!(Instant::now() < deadline);
        svc.on_wake(&mut log);
        std::thread::sleep(Duration::from_millis(1));
    }
    handle.push_event(HarnessEvent::EffortsProbed {
        target: EffortTarget::new(dir.0.to_string_lossy().into_owned(), "extra"),
        result: Err("private error".into()),
    });
    svc.on_harness_readable(&mut log);
    let reply = payload(&received(&mut svc, &mut log, 10));
    assert_eq!(reply["instances"][0]["models"][0]["id"], "extra");
    assert_eq!(reply["instances"][0]["models"][0]["efforts_known"], false);
    assert!(!reply.to_string().contains("private"));
}

fn neon_variants() -> ModelCatalog {
    let mut catalog = neon();
    for i in 0..28 {
        catalog.models.push(ModelOption {
            auto_unavailable: false,
            id: format!("org/neon-8-{i}"),
            name: format!("Neon 8 variant {i}"),
            provider: None,
        });
    }
    catalog.models.rotate_left(1);
    catalog
}

#[test]
fn an_exact_model_id_ranks_ahead_of_variants_before_limiting_search_results() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    let caller = Caller::start(&mut svc, &handle, &mut log, &dir);
    let mut catalog = neon_variants();
    catalog.efforts.insert("org/neon-8".into(), levels("high"));
    caller.begin(&mut svc, &mut log, 20, json!({"search":"org/neon-8"}));
    finish_models(&mut svc, &handle, &mut log, &dir, catalog);
    let result = payload(&received(&mut svc, &mut log, 20));
    let harness = &result["instances"][0];
    assert_eq!(harness["models"][0]["id"], "org/neon-8");
    assert_eq!(harness["models"].as_array().unwrap().len(), 24);
    assert_eq!(harness["omitted"], 5);
    assert!(handle.take_calls().is_empty());
}

#[test]
fn an_exact_model_id_probes_its_efforts_even_when_many_variants_match() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    let caller = Caller::start(&mut svc, &handle, &mut log, &dir);
    caller.begin(&mut svc, &mut log, 20, json!({"search":"org/neon-8"}));
    finish_models(&mut svc, &handle, &mut log, &dir, neon_variants());
    wait_for_effort(&mut svc, &handle, &mut log, &dir);
    handle.push_event(HarnessEvent::EffortsProbed {
        target: EffortTarget::new(dir.0.to_string_lossy().into_owned(), "org/neon-8"),
        result: Ok(levels("high")),
    });
    svc.on_harness_readable(&mut log);
    let result = payload(&received(&mut svc, &mut log, 20));
    let model = &result["instances"][0]["models"][0];
    assert_eq!(model["id"], "org/neon-8");
    assert_eq!(model["efforts"][0]["id"], "high");
    assert!(handle.take_calls().is_empty());
}

#[test]
fn broad_search_bounds_bytes_and_skips_a_probe_per_model() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    let caller = Caller::start(&mut svc, &handle, &mut log, &dir);
    let mut catalog = neon();
    for i in 0..100 {
        catalog.models.push(ModelOption {
            auto_unavailable: false,
            id: format!("alpha-{i}"),
            name: "漢".repeat(5000),
            provider: None,
        });
    }
    caller.begin(&mut svc, &mut log, 20, json!({"search":"alpha"}));
    finish_models(&mut svc, &handle, &mut log, &dir, catalog);
    let reply = payload(&received(&mut svc, &mut log, 20));
    let inst = &reply["instances"][0];
    let count = inst["models"].as_array().unwrap().len();
    assert!((1..5).contains(&count));
    assert_eq!(inst["omitted"], 100 - count);
    assert!(handle.take_calls().is_empty());
}

#[test]
fn disabled_or_locked_harnesses_and_failed_probes_never_disclose_credentials_or_diagnostics() {
    let dir = TempDir::new();
    let mut active = instance();
    active.env.insert("PROFILE".into(), "private-profile".into());
    active.config_dir = Some("/private-config".into());
    active.args.push("private-arg".into());
    let off = HarnessInstanceConfig {
        id: "off".into(),
        name: "Private Off".into(),
        enabled: false,
        ..instance()
    };
    let locked = HarnessInstanceConfig {
        id: "locked".into(),
        name: "Locked".into(),
        sensitive_env: vec!["PRIVATE_KEY".into()],
        ..instance()
    };
    let (mut svc, handle, mut log) = with_version(&dir, "private-version", vec![active, off, locked]);
    settle_instances(&mut svc, &mut log);
    let caller = Caller::start(&mut svc, &handle, &mut log, &dir);
    caller.begin(&mut svc, &mut log, 4, json!({"refresh":true}));
    assert_eq!(handle.spawns(), 2);
    handle.push_events([
        HarnessEvent::Initialized,
        HarnessEvent::ModelsProbed {
            cwd: dir.0.to_string_lossy().into_owned(),
            result: Err("private diagnostic".into()),
        },
    ]);
    svc.on_harness_readable(&mut log);
    let result = payload(&received(&mut svc, &mut log, 4));
    assert!(!result.to_string().to_lowercase().contains("private"));
    assert!(!result.to_string().contains("fake-harness"));
    assert_eq!(result["instances"].as_array().unwrap().len(), 2);
    assert_eq!(result["instances"][0]["id"], "fake");
    assert!(result["instances"][0]["note"].as_str().unwrap().contains("refresh"));
    assert_eq!(result["instances"][1]["id"], "locked");
    assert_eq!(result["instances"][1]["state"], "locked");
    assert_eq!(result["instances"][1]["models"], json!([]));
    assert_eq!(handle.spawns(), 2);
    let refusal = svc
        .handle_request(7, false, true, &caller.call(json!({"instance":"off"})), &mut log)
        .reply
        .unwrap();
    assert_eq!(refusal["ok"], false);
}

#[test]
fn malformed_forced_directory_and_forged_requests_do_not_start_probes() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    let caller = Caller::start(&mut svc, &handle, &mut log, &dir);
    for args in [
        json!({"cwd":"/other"}),
        json!({"instance":"no-such"}),
        json!({"start_instance":"absent"}),
        json!({"start_instance":"fake", "instance":"fake"}),
        json!({"start_instance":44}),
        json!({"search":3}),
        json!({"search":"x".repeat(257)}),
        json!({"refresh":"true"}),
        json!({"include_hidden":1}),
        json!({"thread":"other"}),
        json!([]),
    ] {
        let refusal = svc
            .handle_request(2, false, true, &caller.call(args), &mut log)
            .reply
            .unwrap();
        assert_eq!(refusal["ok"], false, "{refusal}");
    }
    for field in ["auth", "session", "meta_session"] {
        let mut request = caller.call(json!({}));
        request[field] = json!("forged");
        let refusal = svc.handle_request(3, false, true, &request, &mut log).reply.unwrap();
        assert_eq!(refusal["ok"], false);
    }
    assert!(handle.take_calls().is_empty());
    assert_eq!(handle.spawns(), 1);
}

#[test]
fn a_live_subagent_can_discover_choices_and_two_callers_share_one_probe() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    let caller = Caller::start(&mut svc, &handle, &mut log, &dir);
    handle.register_subagent("helper", None);
    handle.push_event(HarnessEvent::SubagentUpdated {
        thread_id: caller.thread.clone(),
        harness_subagent_id: "helper".into(),
        title: Some("Helper".into()),
        state: Some("working".into()),
        error: None,
        launch: None,
    });
    svc.on_harness_readable(&mut log);
    let mut request = caller.call(json!({}));
    request["meta_session"] = json!("helper");
    assert!(svc.handle_request(4, false, true, &request, &mut log).reply.is_none());
    caller.begin(&mut svc, &mut log, 5, json!({}));
    finish_models(&mut svc, &handle, &mut log, &dir, neon());
    let deadline = Instant::now() + LIMIT;
    let mut peers = Vec::new();
    while peers.len() < 2 {
        for reply in svc.on_wake(&mut log).replies {
            assert_eq!(payload(&reply.message)["instances"][0]["default_model"], "org/neon-8");
            peers.push(reply.peer_id);
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(1));
    }
    peers.sort_unstable();
    assert_eq!(peers, [4, 5]);
    assert_eq!(handle.spawns(), 2);
}

#[test]
fn stopped_moved_or_disconnected_callers_get_no_late_catalog_or_follow_on_probe() {
    for action in ["stop", "move", "disconnect", "archive"] {
        let dir = TempDir::new();
        let (mut svc, handle, mut log, path) = build_service(&dir, full_capabilities(), None);
        let caller = Caller::start(&mut svc, &handle, &mut log, &dir);
        caller.begin(&mut svc, &mut log, 21, json!({"search":"neon 8"}));
        match action {
            "stop" => {
                let stopped = svc
                    .handle_request(1, true, false, &json!({"op":"stop","thread":caller.thread}), &mut log)
                    .reply
                    .unwrap();
                assert_eq!(stopped["reply"], "ok");
                assert!(
                    handle
                        .calls()
                        .iter()
                        .any(|c| matches!(c, RecordedCall::CancelSession {session_id} if session_id=="main"))
                );
            }
            "disconnect" => svc.on_peer_gone(21),
            _ => {
                let db = rusqlite::Connection::open(path).unwrap();
                let update = if action == "move" {
                    "UPDATE threads SET cwd = '/other' WHERE id=?1"
                } else {
                    "UPDATE threads SET archived = 1 WHERE id=?1"
                };
                db.execute(update, [&caller.thread]).unwrap();
            }
        }
        let replies = svc.on_wake(&mut log).replies;
        if action == "disconnect" {
            assert!(replies.is_empty());
        } else {
            let refused = replies.iter().find(|r| r.peer_id == 21).unwrap();
            assert_eq!(refused.message["ok"], false);
        }
        handle.push_event(HarnessEvent::Initialized);
        svc.on_harness_readable(&mut log);
        assert!(
            !handle
                .calls()
                .iter()
                .any(|c| matches!(c, RecordedCall::ProbeModels { .. } | RecordedCall::ProbeEfforts { .. }))
        );
        assert!(svc.on_wake(&mut log).replies.is_empty());
    }
}

#[test]
fn navigating_threads_and_listing_tool_names_never_reads_the_catalog() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    let caller = Caller::start(&mut svc, &handle, &mut log, &dir);
    for query in [
        json!({"op":"status"}),
        json!({"op":"list"}),
        json!({"op":"resume","thread":caller.thread}),
        json!({"op":"watch"}),
        json!({"op":"instances"}),
    ] {
        let reply = svc.handle_request(30, false, false, &query, &mut log).reply.unwrap();
        assert_ne!(reply["reply"], "error", "{query}");
    }
    let _ = svc.handle_request(
        31,
        false,
        true,
        &json!({"op":"mcp-list-tools","auth":caller.auth}),
        &mut log,
    );
    svc.on_wake(&mut log);
    assert_eq!(handle.spawns(), 1);
    assert!(
        !handle
            .calls()
            .iter()
            .any(|c| matches!(c, RecordedCall::ProbeModels { .. } | RecordedCall::ProbeEfforts { .. }))
    );
}

#[test]
fn keyring_reads_wake_discovery_and_stop_cancels_delivery_while_the_keyring_is_busy() {
    use crowbar_lever::keyring::{Keyring, KeyringError, KeyringStatus, ProviderKey, SecretPresence};
    use crowbar_protocol::lever::SecretValue;
    use std::sync::{Arc, Mutex, mpsc};

    struct Busy {
        started: mpsc::Sender<()>,
        release: Mutex<mpsc::Receiver<()>>,
        ended: mpsc::Sender<()>,
    }
    impl Keyring for Busy {
        fn status(&self, _: &str, names: &[String]) -> KeyringStatus {
            KeyringStatus::Unlocked { set: names.to_vec() }
        }
        fn read_env(&self, id: &str, _: &[String]) -> Result<Vec<(String, SecretValue)>, KeyringError> {
            assert_eq!(id, "private");
            self.started.send(()).unwrap();
            self.release.lock().unwrap().recv_timeout(LIMIT).unwrap();
            self.ended.send(()).unwrap();
            Ok(vec![("KEY".into(), SecretValue::new("not for the catalog"))])
        }
        fn set(&self, _: &str, _: &str, _: &SecretValue) -> Result<(), KeyringError> {
            panic!()
        }
        fn remove(&self, _: &str, _: &str) -> Result<(), KeyringError> {
            panic!()
        }
        fn remove_instance(&self, _: &str) -> Result<(), KeyringError> {
            panic!()
        }
        fn provider_secret_status(&self, _: &ProviderKey) -> SecretPresence {
            SecretPresence::NotSet
        }
        fn read_provider_secret(&self, _: &ProviderKey) -> Result<Option<SecretValue>, KeyringError> {
            panic!()
        }
        fn set_provider_secret(&self, _: &ProviderKey, _: &SecretValue) -> Result<(), KeyringError> {
            panic!()
        }
        fn remove_provider_secrets(&self, _: &str) -> Result<(), KeyringError> {
            panic!()
        }
    }
    for stop_early in [false, true] {
        let (started, start) = mpsc::channel();
        let (unblock, release) = mpsc::channel();
        let (ended, finish) = mpsc::channel();
        let keyring = Arc::new(Busy {
            started,
            release: Mutex::new(release),
            ended,
        });
        let dir = TempDir::new();
        let private = HarnessInstanceConfig {
            id: "private".into(),
            sensitive_env: vec!["KEY".into()],
            ..instance()
        };
        let (mut svc, handle, mut log) = with_keyring(&dir, "2.4.1", vec![instance(), private], keyring);
        settle_instances(&mut svc, &mut log);
        let caller = Caller::start(&mut svc, &handle, &mut log, &dir);
        let fds = svc.wait_poll_fds().len();
        caller.begin(&mut svc, &mut log, 25, json!({"instance":"private"}));
        start.recv_timeout(LIMIT).unwrap();
        assert_eq!(handle.spawns(), 1);
        assert!(svc.wait_poll_fds().len() > fds);
        if stop_early {
            let stop = svc.handle_request(2, true, false, &json!({"op":"stop","thread":caller.thread}), &mut log);
            assert_eq!(stop.reply.unwrap()["reply"], "ok");
            assert_eq!(received(&mut svc, &mut log, 25)["ok"], false);
        }
        unblock.send(()).unwrap();
        finish.recv_timeout(LIMIT).unwrap();
        if stop_early {
            assert!(svc.on_wake(&mut log).replies.is_empty());
            assert_eq!(handle.spawns(), 1);
            continue;
        }
        let deadline = Instant::now() + LIMIT;
        while handle.spawns() == 1 {
            assert!(svc.on_wake(&mut log).replies.is_empty());
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(handle.spawns(), 2);
        finish_models(&mut svc, &handle, &mut log, &dir, neon());
        let reply = payload(&received(&mut svc, &mut log, 25));
        assert_eq!(reply["instances"][0]["default_model"], "org/neon-8");
        assert!(!reply.to_string().contains("not for the catalog"));
    }
}

pub(super) fn register(svc: &mut Service, log: &mut Log, book: &TempDir) -> serde_json::Value {
    let open = json!({"op":"open-project","path":book.0});
    assert!(svc.handle_request(1, true, false, &open, log).reply.is_none());
    let project = project_reply(svc, log, 1)["project"].clone();
    assert!(project.is_string());
    project
}

fn point_to(alias: &TempDir, target: &TempDir) {
    if alias.0.is_symlink() {
        std::fs::remove_file(&alias.0).unwrap();
    }
    std::os::unix::fs::symlink(&target.0, &alias.0).unwrap();
}

fn in_project(dir: &TempDir, book: &TempDir) -> (Service, FakeHarnessHandle, Log, Caller) {
    let (mut svc, handle, mut log, _) = build_service(dir, full_capabilities(), None);
    register(&mut svc, &mut log, book);
    let caller = Caller::start(&mut svc, &handle, &mut log, book);
    (svc, handle, log, caller)
}

fn replace_project(dir: &TempDir, book: &TempDir) {
    std::fs::rename(&book.0, dir.0.join("Original")).unwrap();
    std::fs::create_dir(&book.0).unwrap();
}

#[test]
fn a_harness_search_checks_the_registered_folder_before_starting_a_refresh() {
    let dir = TempDir::new();
    let book = TempDir::new();
    let (mut svc, handle, mut log, caller) = in_project(&dir, &book);
    replace_project(&dir, &book);
    caller.begin(&mut svc, &mut log, 5, json!({"refresh":true}));
    assert_eq!(handle.spawns(), 1);
    let refused = received(&mut svc, &mut log, 5);
    assert_eq!(refused["ok"], false, "{refused}");
    assert!(refused["text"].as_str().unwrap().contains("folder"));
    assert_eq!(handle.spawns(), 1);
    assert!(handle.take_calls().is_empty());
}

#[test]
fn a_harness_search_cannot_follow_a_project_alias_to_another_folder() {
    let dir = TempDir::new();
    let book = TempDir::new();
    let alias = TempDir(dir.0.join("Reading"));
    std::os::unix::fs::symlink(&book.0, &alias.0).unwrap();
    let (mut svc, handle, mut log, caller) = in_project(&dir, &alias);
    std::fs::remove_file(&alias.0).unwrap();
    std::os::unix::fs::symlink(&dir.0, &alias.0).unwrap();
    caller.begin(&mut svc, &mut log, 5, json!({"refresh":true}));
    let refused = received(&mut svc, &mut log, 5);
    assert_eq!(refused["ok"], false, "{refused}");
    assert!(refused["text"].as_str().unwrap().contains("folder"));
    assert_eq!(handle.spawns(), 1);
    assert!(handle.take_calls().is_empty());
}

fn offer_neon(svc: &mut Service, handle: &FakeHarnessHandle, log: &mut Log, caller: &Caller) {
    handle.push_event(HarnessEvent::CatalogUpdated {
        thread_id: caller.thread.clone(),
        catalog: Some(neon()),
        current_model: None,
        current_mode: None,
        effort_changed: false,
    });
    svc.on_harness_readable(log);
}

#[test]
fn a_harness_search_cannot_follow_an_alias_out_of_both_unresolved_projects() {
    let dir = TempDir::new();
    let book = TempDir::new();
    let chapter = book.0.join("Chapter");
    std::fs::create_dir(&chapter).unwrap();
    let alias = TempDir(dir.0.join("Reading"));
    std::os::unix::fs::symlink(&chapter, &alias.0).unwrap();
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    for folder in [&book.0, &chapter] {
        let open = json!({"op":"open-project", "path":folder});
        assert!(svc.handle_request(1, true, false, &open, &mut log).reply.is_none());
        assert!(project_reply(&mut svc, &mut log, 1)["project"].is_string());
    }
    let caller = Caller::start(&mut svc, &handle, &mut log, &alias);
    let list = svc
        .handle_request(2, true, false, &json!({"op":"list"}), &mut log)
        .reply
        .unwrap();
    assert_eq!(list["threads"][0]["project_choices"].as_array().unwrap().len(), 2);
    offer_neon(&mut svc, &handle, &mut log, &caller);
    caller.begin(&mut svc, &mut log, 4, json!({}));
    assert_eq!(
        payload(&received(&mut svc, &mut log, 4))["instances"][0]["default_model"],
        "org/neon-8"
    );
    std::fs::remove_file(&alias.0).unwrap();
    std::os::unix::fs::symlink(&dir.0, &alias.0).unwrap();
    caller.begin(&mut svc, &mut log, 5, json!({}));
    let refused = received(&mut svc, &mut log, 5);
    assert_eq!(refused["ok"], false, "{refused}");
    assert!(refused["text"].as_str().unwrap().contains("folder"));
    assert_eq!(handle.spawns(), 1);
}

#[test]
fn a_refresh_without_a_registered_project_keeps_efforts_seen_during_the_read() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    let caller = Caller::start(&mut svc, &handle, &mut log, &dir);
    let refresh = json!({"op":"models","cwd":dir.0,"refresh":true});
    assert!(svc.handle_request(2, true, false, &refresh, &mut log).reply.is_none());
    handle.push_event(HarnessEvent::Initialized);
    svc.on_harness_readable(&mut log);
    let mut live = neon();
    live.efforts.insert("org/neon-8".into(), levels("high"));
    handle.push_event(HarnessEvent::CatalogUpdated {
        thread_id: caller.thread,
        catalog: Some(live),
        current_model: None,
        current_mode: None,
        effort_changed: false,
    });
    svc.on_harness_readable(&mut log);
    handle.push_event(HarnessEvent::ModelsProbed {
        cwd: dir.0.to_str().unwrap().into(),
        result: Ok(neon()),
    });
    assert_eq!(
        svc.on_harness_readable(&mut log).replies[0].message["default"],
        "org/neon-8"
    );
    let query = json!({"op":"efforts","cwd":dir.0,"model":"org/neon-8"});
    let reply = svc.handle_request(3, true, false, &query, &mut log).reply.unwrap();
    assert_eq!(reply["efforts"][0]["id"], "high");
}

#[test]
fn a_result_in_flight_cannot_return_replaced_offers_or_start_late_effort_probes() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    let caller = Caller::start(&mut svc, &handle, &mut log, &dir);
    let update = |catalog| HarnessEvent::CatalogUpdated {
        thread_id: caller.thread.clone(),
        catalog: Some(catalog),
        current_model: None,
        current_mode: None,
        effort_changed: false,
    };
    handle.push_event(update(neon()));
    svc.on_harness_readable(&mut log);
    caller.begin(&mut svc, &mut log, 5, json!({"search":"neon 8"}));
    assert!(!svc.wait_poll_fds().is_empty());
    handle.push_event(update(one_model_catalog("replacement")));
    svc.on_harness_readable(&mut log);
    let refused = received(&mut svc, &mut log, 5);
    assert_eq!(refused["ok"], false, "{refused}");
    assert!(refused["text"].as_str().unwrap().contains("changed"));
    assert!(!refused.to_string().contains("neon"));
    assert_eq!(handle.spawns(), 1);
    assert!(
        !handle
            .calls()
            .iter()
            .any(|c| matches!(c, RecordedCall::ProbeEfforts { .. }))
    );
}

#[test]
fn only_four_lookups_can_wait_and_disconnecting_releases_capacity() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    let caller = Caller::start(&mut svc, &handle, &mut log, &dir);
    for peer in 10..14 {
        caller.begin(&mut svc, &mut log, peer, json!({}));
    }
    let full = svc
        .handle_request(14, false, true, &caller.call(json!({})), &mut log)
        .reply
        .unwrap();
    assert_eq!(full["ok"], false);
    assert!(full["text"].as_str().unwrap().contains("busy"));
    svc.on_peer_gone(11);
    caller.begin(&mut svc, &mut log, 14, json!({}));
    finish_models(&mut svc, &handle, &mut log, &dir, neon());
    let mut peers = Vec::new();
    let deadline = Instant::now() + LIMIT;
    while peers.len() < 4 {
        for reply in svc.on_wake(&mut log).replies {
            assert_eq!(payload(&reply.message)["instances"][0]["id"], "fake");
            peers.push(reply.peer_id);
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(1));
    }
    peers.sort_unstable();
    assert_eq!(peers, [10, 12, 13, 14]);
    assert_eq!(handle.spawns(), 2);
}

fn cached_instances(dir: &TempDir, catalogs: Vec<ModelCatalog>) -> (Service, FakeHarnessHandle, Log) {
    let settings: Vec<_> = (0..catalogs.len())
        .map(|i| HarnessInstanceConfig {
            id: if i == 0 { "fake".into() } else { format!("other-{i}") },
            ..instance()
        })
        .collect();
    for (inst, catalog) in settings.iter().zip(catalogs) {
        let (mut svc, handle, mut log) = with_version(dir, "2.4.1", settings.clone());
        settle_instances(&mut svc, &mut log);
        let query = json!({"op":"models","instance":inst.id,"cwd":dir.0});
        assert!(svc.handle_request(1, true, false, &query, &mut log).reply.is_none());
        finish_models(&mut svc, &handle, &mut log, dir, catalog);
    }
    let (mut svc, handle, mut log) = with_version(dir, "2.4.1", settings);
    settle_instances(&mut svc, &mut log);
    (svc, handle, log)
}

#[test]
fn an_exact_model_in_many_instances_uses_the_four_effort_probes_first() {
    let dir = TempDir::new();
    let mut catalogs = vec![one_model_catalog("org/neon-8-variant")];
    catalogs.extend((0..5).map(|_| neon()));
    let (mut svc, handle, mut log) = cached_instances(&dir, catalogs);
    let caller = Caller::start(&mut svc, &handle, &mut log, &dir);
    caller.begin(&mut svc, &mut log, 5, json!({"search":"org/neon-8"}));
    let deadline = Instant::now() + LIMIT;
    while handle.spawns() == 1 {
        let wake = svc.on_wake(&mut log);
        assert!(wake.replies.is_empty(), "{:?}", wake.replies[0].message);
        assert!(Instant::now() < deadline);
        std::thread::yield_now();
    }
    assert_eq!(handle.spawns(), 5);
    handle.push_event(HarnessEvent::Initialized);
    svc.on_harness_readable(&mut log);
    assert!(
        handle
            .calls()
            .iter()
            .any(|call| matches!(call, RecordedCall::ProbeEfforts { model, .. } if model == "org/neon-8"))
    );
    assert!(
        !handle
            .calls()
            .iter()
            .any(|call| matches!(call, RecordedCall::ProbeEfforts { model, .. } if model != "org/neon-8"))
    );
}

#[test]
fn a_confirmed_match_does_not_hide_another_instances_efforts() {
    let dir = TempDir::new();
    let mut known = neon();
    known.efforts.insert("org/neon-8".into(), levels("high"));
    let (mut svc, handle, mut log) = cached_instances(&dir, vec![known, neon()]);
    let caller = Caller::start(&mut svc, &handle, &mut log, &dir);
    caller.begin(&mut svc, &mut log, 5, json!({"search":"Neon 8 High"}));
    let deadline = Instant::now() + LIMIT;
    while handle.spawns() == 1 {
        let wake = svc.on_wake(&mut log);
        assert!(wake.replies.is_empty(), "{:?}", wake.replies[0].message);
        assert!(Instant::now() < deadline);
        std::thread::yield_now();
    }
    handle.push_event(HarnessEvent::Initialized);
    svc.on_harness_readable(&mut log);
    wait_for_effort(&mut svc, &handle, &mut log, &dir);
    handle.push_event(HarnessEvent::EffortsProbed {
        target: EffortTarget::new(dir.0.to_string_lossy().into_owned(), "org/neon-8"),
        result: Ok(levels("high")),
    });
    svc.on_harness_readable(&mut log);
    let reply = payload(&received(&mut svc, &mut log, 5));
    assert_eq!(reply["instances"].as_array().unwrap().len(), 2);
    for inst in reply["instances"].as_array().unwrap() {
        assert_eq!(inst["models"][0]["efforts"][0]["id"], "high");
    }
}

#[test]
fn a_search_can_continue_past_the_eighth_instance_even_without_a_match() {
    let dir = TempDir::new();
    let mut catalogs = vec![one_model_catalog("other"); 8];
    let mut last = neon();
    last.efforts.insert("org/neon-8".into(), levels("high"));
    catalogs.push(last);
    let (mut svc, handle, mut log) = cached_instances(&dir, catalogs);
    let caller = Caller::start(&mut svc, &handle, &mut log, &dir);
    caller.begin(&mut svc, &mut log, 6, json!({"search":"neon"}));
    let reply = payload(&received(&mut svc, &mut log, 6));
    assert_eq!(reply["instances"], json!([]));
    assert_eq!(reply["omitted_instances"], 1);
    assert_eq!(reply["next_instance"], "other-8");
    caller.begin(
        &mut svc,
        &mut log,
        7,
        json!({"search":"neon", "start_instance":reply["next_instance"]}),
    );
    let reply = payload(&received(&mut svc, &mut log, 7));
    assert_eq!(reply["instances"][0]["id"], "other-8");
    assert_eq!(reply["instances"][0]["models"][0]["id"], "org/neon-8");
    assert_eq!(reply["omitted_instances"], 0);
    assert!(reply["next_instance"].is_null());
    assert_eq!(handle.spawns(), 1);
}

#[test]
fn a_failed_refresh_keeps_the_last_saved_catalog_and_its_lazy_efforts() {
    let dir = TempDir::new();
    let mut cached = neon();
    cached.efforts.insert("org/neon-8".into(), levels("high"));
    {
        let (mut svc, handle, mut log) = cached_instances(&dir, vec![cached]);
        let caller = Caller::start(&mut svc, &handle, &mut log, &dir);
        caller.begin(&mut svc, &mut log, 4, json!({"refresh":true}));
        handle.push_events([
            HarnessEvent::Initialized,
            HarnessEvent::ModelsProbed {
                cwd: dir.0.to_string_lossy().into_owned(),
                result: Err("offline".into()),
            },
        ]);
        svc.on_harness_readable(&mut log);
        let reply = payload(&received(&mut svc, &mut log, 4));
        assert_eq!(reply["instances"][0]["models"][0]["efforts"][0]["id"], "high");
        assert!(reply["instances"][0]["note"].as_str().unwrap().contains("saved"));
    }
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    let query = json!({"op":"efforts", "cwd":dir.0, "model":"org/neon-8"});
    assert_eq!(
        svc.handle_request(2, true, false, &query, &mut log).reply.unwrap()["efforts"][0]["id"],
        "high"
    );
    assert_eq!(handle.spawns(), 0);
}

#[test]
fn a_lazy_effort_reply_cannot_hide_a_failed_model_refresh() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log) = cached_instances(&dir, vec![neon()]);
    let caller = Caller::start(&mut svc, &handle, &mut log, &dir);
    caller.begin(&mut svc, &mut log, 4, json!({"refresh":true,"search":"Neon 8 High"}));
    handle.push_events([
        HarnessEvent::Initialized,
        HarnessEvent::ModelsProbed {
            cwd: dir.0.to_string_lossy().into_owned(),
            result: Err("offline".into()),
        },
    ]);
    svc.on_harness_readable(&mut log);
    wait_for_effort(&mut svc, &handle, &mut log, &dir);
    handle.push_event(HarnessEvent::EffortsProbed {
        target: EffortTarget::new(dir.0.to_string_lossy().into_owned(), "org/neon-8"),
        result: Ok(levels("high")),
    });
    svc.on_harness_readable(&mut log);
    let reply = payload(&received(&mut svc, &mut log, 4));
    assert_eq!(reply["instances"][0]["models"][0]["efforts"][0]["id"], "high");
    assert!(
        reply["instances"][0]["note"]
            .as_str()
            .is_some_and(|s| s.contains("saved")),
        "{reply}"
    );
}

#[test]
fn two_providers_can_match_the_same_model_and_effort_in_one_instance() {
    let dir = TempDir::new();
    let mut offers = neon();
    let mut other = offers.models[0].clone();
    other.id = "alt/neon-8".into();
    other.provider = Some(("alt".into(), "Alternate".into()));
    offers.efforts.insert(other.id.clone(), levels("high"));
    offers.models.push(other);
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    let caller = Caller::start(&mut svc, &handle, &mut log, &dir);
    caller.begin(&mut svc, &mut log, 4, json!({"search":"Neon 8 High"}));
    finish_models(&mut svc, &handle, &mut log, &dir, offers);
    wait_for_effort(&mut svc, &handle, &mut log, &dir);
    handle.push_event(HarnessEvent::EffortsProbed {
        target: EffortTarget::new(dir.0.to_string_lossy().into_owned(), "org/neon-8"),
        result: Ok(levels("high")),
    });
    svc.on_harness_readable(&mut log);
    let reply = payload(&received(&mut svc, &mut log, 4));
    assert_eq!(reply["instances"][0]["models"].as_array().unwrap().len(), 2);
}

#[test]
fn an_explicit_refresh_reports_saved_choices_while_the_probe_is_busy() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    let caller = Caller::start(&mut svc, &handle, &mut log, &dir);
    caller.begin(&mut svc, &mut log, 4, json!({"search":"Neon 8 High"}));
    finish_models(&mut svc, &handle, &mut log, &dir, neon());
    wait_for_effort(&mut svc, &handle, &mut log, &dir);
    caller.begin(&mut svc, &mut log, 5, json!({"refresh":true}));
    assert!(handle.take_calls().is_empty());
    let reply = payload(&received(&mut svc, &mut log, 5));
    assert!(
        reply["instances"][0]["note"]
            .as_str()
            .is_some_and(|s| s.contains("saved"))
    );
    handle.push_event(HarnessEvent::EffortsProbed {
        target: EffortTarget::new(dir.0.to_string_lossy().into_owned(), "org/neon-8"),
        result: Ok(levels("high")),
    });
    svc.on_harness_readable(&mut log);
    let reply = payload(&received(&mut svc, &mut log, 4));
    assert_eq!(reply["instances"][0]["models"][0]["efforts"][0]["id"], "high");
}

#[test]
fn the_model_can_rule_out_auto_before_any_message_is_recorded_or_launched() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, db_path) = build_service(&dir, full_capabilities(), None);
    let book = TempDir::new();
    register(&mut svc, &mut log, &book);
    let cwd = book.0.to_str().unwrap();
    let mut catalog = neon();
    catalog.modes.push("auto".into());
    catalog.models[0].auto_unavailable = true;
    let idle = svc.wait_poll_fds().len();
    let models = json!({"op":"models","instance":"fake","cwd":cwd});
    assert!(svc.handle_request(2, true, false, &models, &mut log).reply.is_none());
    finish_checks(&mut svc, &mut log, idle);
    handle.push_event(HarnessEvent::Initialized);
    assert!(svc.on_harness_readable(&mut log).replies.is_empty());
    finish_checks(&mut svc, &mut log, idle);
    handle.push_event(HarnessEvent::ModelsProbed {
        cwd: cwd.into(),
        result: Ok(catalog),
    });
    let offer = &project_replies(&mut svc, &mut log, 1)[0].message;
    assert_eq!(offer["models"][0]["auto_unavailable"], true, "{offer}");
    for mut call in [json!({"op":"send","text":"draft"}), json!({"op":"launch-thread"})] {
        call["instance"] = json!("fake");
        call["cwd"] = json!(cwd);
        call["model"] = json!("org/neon-8");
        call["mode"] = json!("auto");
        let reply = svc
            .handle_request(1, true, false, &call, &mut log)
            .reply
            .unwrap_or_else(|| project_reply(&mut svc, &mut log, 1));
        assert_eq!(reply["code"], "invalid-mode", "{call} {reply}");
        assert_eq!(
            reply["message"],
            crowbar_protocol::lever::MODEL_WITHOUT_AUTO,
            "{call} {reply}"
        );
    }
    let db = rusqlite::Connection::open(db_path).unwrap();
    assert_eq!(
        db.query_row("SELECT count(*) FROM turns", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        0
    );
    assert!(
        !handle
            .calls()
            .iter()
            .any(|c| matches!(c, RecordedCall::SendPrompt { .. }))
    );
}

#[test]
fn a_launch_waits_for_auto_and_returns_the_late_refusal() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, db_path) = build_service(&dir, full_capabilities(), None);
    let book = TempDir::new();
    register(&mut svc, &mut log, &book);
    let cwd = book.0.to_str().unwrap();
    let mut catalog = neon();
    catalog.modes.push("auto".into());
    catalog.efforts.insert("org/neon-8".into(), levels("high"));
    let idle = svc.wait_poll_fds().len();
    let models = json!({"op":"models","instance":"fake","cwd":cwd});
    assert!(svc.handle_request(2, true, false, &models, &mut log).reply.is_none());
    finish_checks(&mut svc, &mut log, idle);
    handle.push_event(HarnessEvent::Initialized);
    assert!(svc.on_harness_readable(&mut log).replies.is_empty());
    finish_checks(&mut svc, &mut log, idle);
    handle.push_event(HarnessEvent::ModelsProbed {
        cwd: cwd.into(),
        result: Ok(catalog),
    });
    project_replies(&mut svc, &mut log, 1);
    let call = json!({"op":"launch-thread","instance":"fake","message":"Inspect","cwd":cwd,"model":"org/neon-8","mode":"auto"});
    let pending = svc.handle_request(4, true, false, &call, &mut log);
    assert!(pending.reply.is_none(), "{:?}", pending.reply);
    let db = rusqlite::Connection::open(db_path).unwrap();
    let reply = access_choice::refuse_start(&mut svc, &handle, &mut log, &db, 4, "org/neon-8", false);
    assert_eq!(reply["code"], "refused", "{reply}");
}
