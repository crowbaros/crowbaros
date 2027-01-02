//! Bus-free integration tests for sensitive harness environment variables
//! kept in the keyring (Issue #631).
//!
//! Exercises Lever's `Service` directly against `MemoryKeyring`, a file-backed
//! `SettingsManager`, a real SQLite `Store`, a real `Log`, and a fake
//! `HarnessFactory` that captures spawned environments — never touching the
//! host's session bus or keyring.

mod shared_mcp;

use crate::common;

use common::fake_harness::{FakeHarnessFactory, FakeHarnessHandle};
use common::{LIMIT, TempDir};
use crowbar_lever::harness::{Harness, HarnessConfig, HarnessFactory, HarnessLaunchOptions, HarnessSpawnError};
use crowbar_lever::keyring::{Keyring, KeyringError, KeyringSignal, MemoryKeyring};
use crowbar_lever::log::Log;
use crowbar_lever::probe::{InstanceProber, KeyringProbe, ProbeResult};
use crowbar_lever::service::{Service, unix_now};
use crowbar_lever::settings::{LeverSettings, SETTINGS_VERSION, SettingsManager};
use crowbar_lever::store::Store;
use crowbar_protocol::lever::{HarnessInstanceConfig, HarnessKind, InstanceState};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

struct RecordingFactory {
    spawned: Arc<Mutex<Vec<HarnessConfig>>>,
    inner: FakeHarnessFactory,
}

impl RecordingFactory {
    fn new() -> (Self, Arc<Mutex<Vec<HarnessConfig>>>) {
        let spawned = Arc::new(Mutex::new(Vec::new()));
        let inner = FakeHarnessHandle::new(Default::default()).factory();
        (
            Self {
                spawned: Arc::clone(&spawned),
                inner,
            },
            spawned,
        )
    }
}

impl HarnessFactory for RecordingFactory {
    fn spawn(
        &mut self,
        config: &HarnessConfig,
        options: HarnessLaunchOptions,
    ) -> Result<Box<dyn Harness>, HarnessSpawnError> {
        self.spawned.lock().unwrap().push(config.clone());
        self.inner.spawn(config, options)
    }
}

struct FakeProber {
    keyring: Arc<dyn Keyring>,
}

impl InstanceProber for FakeProber {
    fn probe(&self, instance: &HarnessInstanceConfig) -> ProbeResult {
        let (sensitive_env_set, keyring_locked, state_detail) = if instance.sensitive_env.is_empty() {
            (Vec::new(), false, None)
        } else {
            match self.keyring.status(&instance.id, &instance.sensitive_env) {
                crowbar_lever::keyring::KeyringStatus::Locked(msg) => (Vec::new(), true, Some(msg)),
                crowbar_lever::keyring::KeyringStatus::Unlocked { set } => (set, false, None),
            }
        };
        if !instance.enabled {
            return ProbeResult {
                confirmed_by: None,
                account: None,
                installed: true,
                state: InstanceState::Off,
                version: None,
                signed_in_as: None,
                state_detail: None,
                sensitive_env_set,
                keyring_locked,
                keyring_probed: true,
            };
        }
        if !instance.sensitive_env.is_empty() && keyring_locked {
            return ProbeResult {
                confirmed_by: None,
                account: None,
                installed: true,
                state: InstanceState::Locked,
                version: Some("2.4.1".into()),
                signed_in_as: None,
                state_detail,
                sensitive_env_set: Vec::new(),
                keyring_locked: true,
                keyring_probed: true,
            };
        }
        let state = if instance.kind.tracks_signin() {
            InstanceState::SignedIn
        } else {
            InstanceState::Ready
        };
        ProbeResult {
            confirmed_by: (state == InstanceState::SignedIn).then(crowbar_lever::harness::AccountRequest::start),
            account: None,
            installed: true,
            state,
            version: Some("2.4.1".into()),
            signed_in_as: None,
            state_detail: None,
            sensitive_env_set,
            keyring_locked: false,
            keyring_probed: true,
        }
    }

    fn probe_keyring_only(&self, instance: &HarnessInstanceConfig) -> KeyringProbe {
        let local_signin = instance.kind.tracks_signin().then_some(None);
        if instance.sensitive_env.is_empty() {
            return KeyringProbe {
                sensitive_env_set: Vec::new(),
                keyring_locked: false,
                locked_detail: None,
                keyring_probed: true,
                local_signin,
            };
        }
        match self.keyring.status(&instance.id, &instance.sensitive_env) {
            crowbar_lever::keyring::KeyringStatus::Locked(msg) => KeyringProbe {
                sensitive_env_set: Vec::new(),
                keyring_locked: true,
                locked_detail: Some(msg),
                keyring_probed: true,
                local_signin: None,
            },
            crowbar_lever::keyring::KeyringStatus::Unlocked { set } => KeyringProbe {
                sensitive_env_set: set,
                keyring_locked: false,
                locked_detail: None,
                keyring_probed: true,
                local_signin,
            },
        }
    }
}

fn wait_for_probe(svc: &mut Service, log: &mut Log) {
    instances_reply(svc, log, 999, true);
}

fn make_service_with_prober(
    dir: &TempDir,
    initial_settings: Option<LeverSettings>,
    keyring: Arc<MemoryKeyring>,
    prober: Box<dyn InstanceProber>,
) -> (
    Service,
    Log,
    Arc<Mutex<Vec<HarnessConfig>>>,
    std::path::PathBuf,
    std::path::PathBuf,
    std::path::PathBuf,
) {
    let settings_path = dir.0.join("lever.json");
    if let Some(cfg) = initial_settings {
        crowbar_lever::settings::write_settings_file(&settings_path, &cfg).unwrap();
    }
    let db_path = dir.0.join("lever.sqlite");
    let log_path = dir.0.join("lever.log");
    let store = Store::open(&db_path, unix_now()).unwrap();
    let log = Log::open(log_path.clone()).unwrap();
    let settings_mgr = SettingsManager::from_file(settings_path.clone());
    let (factory, spawned) = RecordingFactory::new();
    let kr_dyn: Arc<dyn Keyring> = keyring;
    let svc = Service::with_settings(
        store,
        settings_mgr,
        Box::new(factory),
        prober,
        kr_dyn,
        None,
        dir.0.join("tools.sock"),
        Duration::from_secs(30),
        Duration::from_secs(5),
        Duration::from_millis(50),
        Duration::from_millis(50),
    );
    (svc, log, spawned, settings_path, db_path, log_path)
}

fn make_service(
    dir: &TempDir,
    initial_settings: Option<LeverSettings>,
    keyring: Arc<MemoryKeyring>,
) -> (
    Service,
    Log,
    Arc<Mutex<Vec<HarnessConfig>>>,
    std::path::PathBuf,
    std::path::PathBuf,
    std::path::PathBuf,
) {
    let kr_dyn: Arc<dyn Keyring> = keyring.clone();
    make_service_with_prober(dir, initial_settings, keyring, Box::new(FakeProber { keyring: kr_dyn }))
}

fn instances_reply(svc: &mut Service, log: &mut Log, peer_id: u64, is_person: bool) -> Value {
    let out = svc.handle_request(peer_id, is_person, false, &json!({ "op": "instances" }), log);
    if let Some(reply) = out.reply {
        return reply;
    }
    let deadline = Instant::now() + LIMIT;
    while Instant::now() < deadline {
        let effects = svc.on_probe_ready(log);
        if let Some(reply) = effects.replies.into_iter().find(|r| r.peer_id == peer_id) {
            return reply.message;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("timed out waiting for deferred instances reply");
}
fn find_instance<'a>(reply: &'a Value, id: &str) -> &'a Value {
    reply["instances"]
        .as_array()
        .expect("instances array")
        .iter()
        .find(|i| i["id"] == id)
        .unwrap_or_else(|| panic!("instance {id} missing in {reply}"))
}

fn bytes_contain(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|w| w == needle)
}

#[test]
fn provider_edits_preserve_a_pending_file_change_and_the_saved_key() {
    let dir = TempDir::new();
    let keyring = MemoryKeyring::unlocked();
    let (mut svc, mut log, _, path, _, _) = make_service(&dir, None, Arc::clone(&keyring));
    let provider = json!({"id":"art","kind":"openai-images","name":"Art"});
    let added = svc.handle_request(
        1,
        true,
        false,
        &json!({"op":"add-provider","provider":provider,"api_key":"test-value"}),
        &mut log,
    );
    let mut reply = added.reply;
    let deadline = Instant::now() + LIMIT;
    while reply.is_none() && Instant::now() < deadline {
        reply = svc
            .on_probe_ready(&mut log)
            .replies
            .into_iter()
            .find(|r| r.peer_id == 1)
            .map(|r| r.message);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(reply.unwrap()["reply"], "capability-status");
    let pending = serde_json::to_vec(&json!({"version":SETTINGS_VERSION})).unwrap();
    std::fs::write(&path, &pending).unwrap();
    for request in [
        json!({"op":"set-provider-secret","provider":"art","value":"replacement"}),
        json!({"op":"remove-provider-secret","provider":"art"}),
        json!({"op":"update-provider","provider":provider}),
        json!({"op":"remove-provider","id":"art"}),
        json!({"op":"add-provider","provider":{"id":"new","kind":"openai-images","name":"New"}}),
        json!({"op":"set-capabilities","capabilities":{"image_generation":{"mode":"off"}}}),
    ] {
        let reply = svc.handle_request(1, true, false, &request, &mut log).reply.unwrap();
        assert_eq!(reply["code"], "refused", "{}", request["op"]);
        assert_eq!(std::fs::read(&path).unwrap(), pending);
        assert!(keyring.holds_value("test-value"));
    }
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn sensitive_value_never_reaches_file_record_log_or_any_reply() {
    let dir = TempDir::new();
    let keyring = MemoryKeyring::unlocked();
    let (mut svc, mut log, factory, settings_path, db_path, log_path) = make_service(&dir, None, Arc::clone(&keyring));
    wait_for_probe(&mut svc, &mut log);

    let sentinel = "sk-crowbar-secret-never-leak-84729104";

    let add_out = svc.handle_request(
        1,
        true,
        false,
        &json!({
            "op": "add-instance",
            "instance": {
                "id": "work-acp",
                "kind": "acp",
                "name": "Work ACP",
                "accent": "#5EC287",
                "enabled": true,
                "program": "/bin/true",
                "env": { "BASE_URL": "https://api.example.org", "API_KEY": "old-plain" }
            }
        }),
        &mut log,
    );
    assert_eq!(add_out.reply.as_ref().unwrap()["reply"], "instance");
    wait_for_probe(&mut svc, &mut log);

    let set_out = svc.handle_request(
        1,
        true,
        false,
        &json!({
            "op": "set-instance-secret",
            "instance": "work-acp",
            "name": "API_KEY",
            "value": sentinel,
        }),
        &mut log,
    );
    let set_reply = set_out.reply.expect("set-instance-secret reply");
    assert_eq!(set_reply["reply"], "instance", "{set_reply}");
    assert_eq!(set_reply["instance"]["sensitive_env"], json!(["API_KEY"]));
    assert_eq!(set_reply["instance"]["sensitive_env_set"], json!(["API_KEY"]));
    assert!(set_reply["instance"]["env"].get("API_KEY").is_none());
    assert!(!set_reply.to_string().contains(sentinel));
    for b in &set_out.broadcasts {
        assert!(!b.message.to_string().contains(sentinel));
    }
    wait_for_probe(&mut svc, &mut log);

    for is_person in [true, false] {
        let reply = instances_reply(&mut svc, &mut log, 1, is_person);
        assert!(!reply.to_string().contains(sentinel));
        let work = find_instance(&reply, "work-acp");
        if is_person {
            assert_eq!(work["sensitive_env"], json!(["API_KEY"]));
            assert_eq!(work["sensitive_env_set"], json!(["API_KEY"]));
        } else {
            assert!(work.get("sensitive_env").is_none() || work["sensitive_env"] == json!([]));
            assert!(work.get("sensitive_env_set").is_none() || work["sensitive_env_set"] == json!([]));
            assert!(work.get("keyring_locked").is_none() || work["keyring_locked"] == json!(false));
        }

        let status = svc.handle_request(1, is_person, false, &json!({ "op": "status" }), &mut log);
        assert!(!status.reply.unwrap().to_string().contains(sentinel));
    }

    let send_out = svc.handle_request(
        1,
        true,
        false,
        &json!({ "op": "send", "thread": null, "instance": "work-acp", "text": "hello" }),
        &mut log,
    );
    let send_reply = send_out.reply.expect("send reply");
    assert_eq!(send_reply["reply"], "sent", "{send_reply}");
    assert!(!send_reply.to_string().contains(sentinel));
    let thread_id = send_reply["thread"].as_str().unwrap().to_string();

    let cfg = factory.lock().unwrap().last().cloned().expect("harness spawned");
    assert!(
        cfg.env.iter().any(|(k, v)| k == "API_KEY" && v == sentinel),
        "expected secret in harness spawn env"
    );
    assert!(
        !format!("{cfg:?}").contains(sentinel),
        "HarnessConfig Debug must redact env values"
    );

    let resumed = svc.handle_request(
        1,
        true,
        false,
        &json!({ "op": "resume", "thread": thread_id }),
        &mut log,
    );
    assert!(!resumed.reply.unwrap().to_string().contains(sentinel));

    let settings_raw = std::fs::read_to_string(&settings_path).unwrap();
    assert!(settings_raw.contains("\"sensitive_env\""), "{settings_raw}");
    assert!(settings_raw.contains("\"API_KEY\""), "{settings_raw}");
    assert!(!settings_raw.contains(sentinel), "secret leaked into lever.json");
    assert!(!settings_raw.contains("old-plain"), "plain copy should be removed");

    let log_raw = std::fs::read_to_string(&log_path).unwrap();
    assert!(!log_raw.contains(sentinel), "secret leaked into lever.log");

    for ext in ["", "-wal", "-shm"] {
        let path = std::path::PathBuf::from(format!("{}{ext}", db_path.display()));
        if path.exists() {
            let bytes = std::fs::read(&path).unwrap();
            assert!(
                !bytes_contain(&bytes, sentinel.as_bytes()),
                "secret leaked into {}",
                path.display()
            );
        }
    }
}

#[test]
fn locked_state_refusals_and_automatic_recovery_at_unlock_without_a_bus() {
    let dir = TempDir::new();
    let keyring = MemoryKeyring::locked();
    keyring.seed("secret-acp", "API_KEY", "sk-locked-then-unlocked");

    let mut cfg = LeverSettings::default();
    cfg.instances.push(HarnessInstanceConfig {
        id: "secret-acp".into(),
        kind: HarnessKind::Acp,
        name: "Secret ACP".into(),
        accent: "#49D7E8".into(),
        enabled: true,
        program: "/bin/true".into(),
        config_dir: None,
        args: Vec::new(),
        env: BTreeMap::new(),
        sensitive_env: vec!["API_KEY".into()],
        free_hosted_models: false,
        background_compaction: None,
        prompt_suggestions: true,
        models: Default::default(),
        watch_paths: Vec::new(),
    });
    cfg.instances.push(HarnessInstanceConfig {
        id: "plain-acp".into(),
        kind: HarnessKind::Acp,
        name: "Plain ACP".into(),
        accent: "#6D8191".into(),
        enabled: true,
        program: "/bin/true".into(),
        config_dir: None,
        args: Vec::new(),
        env: BTreeMap::new(),
        sensitive_env: Vec::new(),
        free_hosted_models: false,
        background_compaction: None,
        prompt_suggestions: true,
        models: Default::default(),
        watch_paths: Vec::new(),
    });

    let (mut svc, mut log, factory, _settings_path, _db_path, _log_path) =
        make_service(&dir, Some(cfg), Arc::clone(&keyring));
    let (signal, notifier) = KeyringSignal::new().unwrap();
    svc.set_keyring_signal(signal);
    wait_for_probe(&mut svc, &mut log);

    let insts = instances_reply(&mut svc, &mut log, 1, true);
    let sec = find_instance(&insts, "secret-acp");
    assert_eq!(sec["state"], "locked", "{sec}");
    assert_eq!(sec["keyring_locked"], true, "{sec}");
    assert!(sec.get("sensitive_env_set").is_none());

    let send_err = svc
        .handle_request(
            1,
            true,
            false,
            &json!({ "op": "send", "thread": null, "instance": "secret-acp", "text": "hi" }),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(send_err["code"], "locked", "{send_err}");
    assert!(
        factory.lock().unwrap().is_empty(),
        "locked instance must start no harness"
    );

    let list = svc
        .handle_request(1, true, false, &json!({ "op": "list" }), &mut log)
        .reply
        .unwrap();
    assert_eq!(list["threads"].as_array().unwrap().len(), 0);

    for req in [
        json!({ "op": "models", "instance": "secret-acp" }),
        json!({ "op": "efforts", "instance": "secret-acp", "model": "m1" }),
        json!({ "op": "commands", "instance": "secret-acp" }),
        json!({ "op": "set-instance-secret", "instance": "secret-acp", "name": "API_KEY", "value": "v2" }),
        json!({ "op": "remove-instance-secret", "instance": "secret-acp", "name": "API_KEY" }),
        json!({ "op": "remove-instance", "id": "secret-acp" }),
        json!({
            "op": "add-instance",
            "instance": {
                "id": "another-secret",
                "kind": "acp",
                "name": "Another Secret",
                "accent": "#49D7E8",
                "enabled": true,
                "program": "/bin/true"
            },
            "secrets": { "TOKEN": "val" }
        }),
    ] {
        let rep = svc.handle_request(1, true, false, &req, &mut log).reply.unwrap();
        assert_eq!(rep["reply"], "error", "expected refusal for {req}, got {rep}");
        assert_eq!(rep["code"], "locked", "expected locked for {req}, got {rep}");
    }

    for op in ["set-instance-secret", "remove-instance-secret"] {
        let rep = svc
            .handle_request(
                2,
                false,
                false,
                &json!({ "op": op, "instance": "secret-acp", "name": "API_KEY", "value": "x" }),
                &mut log,
            )
            .reply
            .unwrap();
        assert_eq!(rep["code"], "unsupported", "{rep}");
    }

    let rm_plain = svc
        .handle_request(
            1,
            true,
            false,
            &json!({ "op": "remove-instance", "id": "plain-acp" }),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(rm_plain["reply"], "ok", "{rm_plain}");

    wait_for_probe(&mut svc, &mut log);
    keyring.set_locked(false);
    notifier.notify();
    let _ = svc.on_keyring_changed(&mut log);

    let insts_after = instances_reply(&mut svc, &mut log, 1, true);
    let sec_after = find_instance(&insts_after, "secret-acp");
    assert_eq!(sec_after["state"], "ready", "{sec_after}");
    assert!(sec_after.get("keyring_locked").is_none());
    assert_eq!(sec_after["sensitive_env_set"], json!(["API_KEY"]));

    let send_ok = svc
        .handle_request(
            1,
            true,
            false,
            &json!({ "op": "send", "thread": null, "instance": "secret-acp", "text": "go" }),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(send_ok["reply"], "sent", "{send_ok}");
    let envs: Vec<Vec<(String, String)>> = factory.lock().unwrap().iter().map(|c| c.env.clone()).collect();
    assert_eq!(envs.len(), 1);
    assert!(
        envs[0]
            .iter()
            .any(|(k, v)| k == "API_KEY" && v == "sk-locked-then-unlocked"),
        "expected secret in harness env"
    );
}

#[test]
fn removing_variable_instance_or_resetting_builtin_removes_keyring_entries() {
    let dir = TempDir::new();
    let keyring = MemoryKeyring::unlocked();
    let (mut svc, mut log, _factory, _settings_path, _db_path, _log_path) =
        make_service(&dir, None, Arc::clone(&keyring));
    wait_for_probe(&mut svc, &mut log);

    let added = svc
        .handle_request(
            1,
            true,
            false,
            &json!({
                "op": "add-instance",
                "instance": {
                    "id": "custom-1",
                    "kind": "acp",
                    "name": "Custom 1",
                    "accent": "#49D7E8",
                    "enabled": true,
                    "program": "/bin/true"
                },
                "secrets": {
                    "KEY_A": "secret-a",
                    "KEY_B": "secret-b"
                }
            }),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(added["reply"], "instance", "{added}");
    assert!(keyring.contains("custom-1", "KEY_A"));
    assert!(keyring.contains("custom-1", "KEY_B"));

    let rm_a = svc
        .handle_request(
            1,
            true,
            false,
            &json!({ "op": "remove-instance-secret", "instance": "custom-1", "name": "KEY_A" }),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(rm_a["reply"], "instance", "{rm_a}");
    assert!(!keyring.contains("custom-1", "KEY_A"));
    assert!(keyring.contains("custom-1", "KEY_B"));

    let set_oc = svc
        .handle_request(
            1,
            true,
            false,
            &json!({ "op": "set-instance-secret", "instance": "opencode", "name": "OPENAI_API_KEY", "value": "oc-key" }),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(set_oc["reply"], "instance", "{set_oc}");
    assert!(keyring.contains("opencode", "OPENAI_API_KEY"));

    let rm_inst = svc
        .handle_request(
            1,
            true,
            false,
            &json!({ "op": "remove-instance", "id": "custom-1" }),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(rm_inst["reply"], "ok", "{rm_inst}");
    assert!(keyring.keys_for("custom-1").is_empty());
    assert!(keyring.contains("opencode", "OPENAI_API_KEY"));

    let reset_oc = svc
        .handle_request(
            1,
            true,
            false,
            &json!({ "op": "reset-instance", "id": "opencode" }),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(reset_oc["reply"], "instance", "{reset_oc}");
    assert!(keyring.keys_for("opencode").is_empty());
    wait_for_probe(&mut svc, &mut log);

    keyring.fail_next(KeyringError::Failed("simulated daemon error".into()));
    let fail = svc
        .handle_request(
            1,
            true,
            false,
            &json!({ "op": "set-instance-secret", "instance": "opencode", "name": "BROKEN", "value": "val" }),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(fail["code"], "keyring-error", "{fail}");
    let insts = instances_reply(&mut svc, &mut log, 1, true);
    let oc = find_instance(&insts, "opencode");
    assert!(oc.get("sensitive_env").is_none());
}

#[test]
fn a_private_claude_account_preserves_the_harness_binding_across_a_restart_without_discovery() {
    use crate::common::fake_harness::RecordedCall;
    use crate::service_in_process;
    use crowbar_lever::harness::{HarnessEvent, TurnOutcome};
    use crowbar_lever::settings::builtin_claude_code;

    let dir = TempDir::new();
    let db = dir.0.join("state.sqlite");
    let mut log = Log::open(dir.0.join("lever.log")).unwrap();
    let keys = MemoryKeyring::unlocked();
    let mut instance = builtin_claude_code();
    instance.enabled = true;
    instance.program = "fake-claude".into();
    instance.env.insert("HOME".into(), dir.0.display().to_string());
    instance.sensitive_env = vec!["CLAUDE_CONFIG_DIR".into()];
    instance.watch_paths = vec![dir.0.display().to_string()];
    keys.seed(&instance.id, "CLAUDE_CONFIG_DIR", "~/private-account");
    let settings = LeverSettings {
        instances: vec![instance],
        ..LeverSettings::default()
    };
    let binding = "opaque-account";
    let mut thread = None;
    for turn in [1, 2] {
        let handle = FakeHarnessHandle::new(service_in_process::full_capabilities());
        let mut factory = handle.factory();
        factory.session_continuation_key = Some(binding.into());
        let mut service = Service::with_settings(
            Store::open(&db, unix_now()).unwrap(),
            SettingsManager::in_memory(settings.clone()),
            Box::new(factory),
            Box::new(FakeProber { keyring: keys.clone() }),
            keys.clone(),
            None,
            dir.0.join("tools"),
            Duration::from_secs(30),
            Duration::from_secs(5),
            Duration::from_millis(50),
            Duration::from_millis(50),
        );
        service.set_auto_titles(false);
        let _ = instances_reply(&mut service, &mut log, 1, true);
        assert!(service.watcher_fds().is_empty());
        assert!(service.discovery_fds().is_empty());
        let send = json!({"op":"send","thread":thread,"instance":"claude-code","text":"Continue","cwd":dir.0});
        let sent = service.handle_request(2, true, false, &send, &mut log).reply.unwrap();
        assert_eq!(sent["reply"], "sent", "{sent}");
        assert_eq!(sent["turn"], turn);
        let id = sent["thread"].as_str().unwrap();
        assert_eq!(thread.get_or_insert_with(|| id.to_owned()), id);
        service_in_process::drive_init_and_session(&mut service, &handle, &mut log, id, "session", "ask-first");
        let launches = handle.launch_options();
        let options = &launches[0].1;
        assert_eq!(options.sensitive_env, ["CLAUDE_CONFIG_DIR"]);
        assert_eq!(
            options.session_continuation_key.as_deref(),
            (turn == 2).then_some(binding)
        );
        assert!(handle.calls().iter().any(|call| matches!(
            call,
            RecordedCall::EnsureSession { existing_session_id, .. }
            if existing_session_id.as_deref() == (turn == 2).then_some("session")
        )));
        handle.push_event(HarnessEvent::PromptFinished {
            thread_id: id.into(),
            turn,
            outcome: TurnOutcome::Done,
        });
        service.on_harness_readable(&mut log);
        service.shutdown(&mut log).unwrap();
        assert!(!bytes_contain(&std::fs::read(&db).unwrap(), b"private-account"));
    }
}

#[test]
fn rotating_a_sensitive_value_passes_the_new_secret_to_the_next_harness_start() {
    let dir = TempDir::new();
    let keyring = MemoryKeyring::unlocked();
    let (mut svc, mut log, factory, _settings_path, _db_path, _log_path) =
        make_service(&dir, None, Arc::clone(&keyring));
    wait_for_probe(&mut svc, &mut log);

    let add = svc
        .handle_request(
            1,
            true,
            false,
            &json!({
                "op": "add-instance",
                "instance": {
                    "id": "rot-acp",
                    "kind": "acp",
                    "name": "Rotate ACP",
                    "accent": "#49D7E8",
                    "enabled": true,
                    "program": "/bin/true"
                },
                "secrets": { "API_KEY": "secret-v1" }
            }),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(add["reply"], "instance", "{add}");
    wait_for_probe(&mut svc, &mut log);

    let s1 = svc
        .handle_request(
            1,
            true,
            false,
            &json!({ "op": "send", "thread": null, "instance": "rot-acp", "text": "one" }),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(s1["reply"], "sent", "{s1}");
    assert!(
        factory.lock().unwrap()[0]
            .env
            .iter()
            .any(|(k, v)| k == "API_KEY" && v == "secret-v1")
    );

    let rot = svc
        .handle_request(
            1,
            true,
            false,
            &json!({ "op": "set-instance-secret", "instance": "rot-acp", "name": "API_KEY", "value": "secret-v2" }),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(rot["reply"], "instance", "{rot}");
    wait_for_probe(&mut svc, &mut log);

    let s2 = svc
        .handle_request(
            1,
            true,
            false,
            &json!({ "op": "send", "thread": null, "instance": "rot-acp", "text": "two" }),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(s2["reply"], "sent", "{s2}");
    assert!(
        factory.lock().unwrap()[1]
            .env
            .iter()
            .any(|(k, v)| k == "API_KEY" && v == "secret-v2")
    );
}

#[test]
fn reset_and_existing_thread_follow_ups_are_refused_when_locked() {
    let dir = TempDir::new();
    let keyring = MemoryKeyring::unlocked();
    let (mut svc, mut log, factory, _settings_path, _db_path, _log_path) =
        make_service(&dir, None, Arc::clone(&keyring));
    let (signal, notifier) = KeyringSignal::new().unwrap();
    svc.set_keyring_signal(signal);
    wait_for_probe(&mut svc, &mut log);

    let set_oc = svc
        .handle_request(
            1,
            true,
            false,
            &json!({ "op": "set-instance-secret", "instance": "opencode", "name": "OPENAI_API_KEY", "value": "sk-reset-test" }),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(set_oc["reply"], "instance", "{set_oc}");
    wait_for_probe(&mut svc, &mut log);

    let sent = svc
        .handle_request(
            1,
            true,
            false,
            &json!({ "op": "send", "thread": null, "instance": "opencode", "text": "hello" }),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(sent["reply"], "sent", "{sent}");
    let thread_id = sent["thread"].as_str().unwrap().to_string();
    assert_eq!(factory.lock().unwrap().len(), 1);

    keyring.set_locked(true);
    notifier.notify();
    let _ = svc.on_keyring_changed(&mut log);
    wait_for_probe(&mut svc, &mut log);

    let reset_err = svc
        .handle_request(
            1,
            true,
            false,
            &json!({ "op": "reset-instance", "id": "opencode" }),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(reset_err["reply"], "error", "{reset_err}");
    assert_eq!(reset_err["code"], "locked", "{reset_err}");
    assert!(keyring.contains("opencode", "OPENAI_API_KEY"));

    let send_err = svc
        .handle_request(
            1,
            true,
            false,
            &json!({ "op": "send", "thread": thread_id, "text": "follow up" }),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(send_err["reply"], "error", "{send_err}");
    assert_eq!(send_err["code"], "locked", "{send_err}");
    assert_eq!(factory.lock().unwrap().len(), 1);

    let resume_ok = svc
        .handle_request(
            1,
            true,
            false,
            &json!({ "op": "resume", "thread": thread_id }),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(resume_ok["reply"], "resumed", "{resume_ok}");
    assert!(!resume_ok.to_string().contains("sk-reset-test"));
}

/// Prober whose `quick_probe` skips keyring queries (returning `Locked`
/// whenever `sensitive_env` is non-empty), matching `SystemInstanceProber`.
struct QuickLockedProber {
    inner: FakeProber,
}

impl InstanceProber for QuickLockedProber {
    fn probe(&self, instance: &HarnessInstanceConfig) -> ProbeResult {
        self.inner.probe(instance)
    }

    fn quick_probe(&self, instance: &HarnessInstanceConfig) -> ProbeResult {
        if !instance.enabled {
            return ProbeResult {
                confirmed_by: None,
                account: None,
                installed: true,
                state: InstanceState::Off,
                version: None,
                signed_in_as: None,
                state_detail: None,
                sensitive_env_set: Vec::new(),
                keyring_locked: !instance.sensitive_env.is_empty(),
                keyring_probed: instance.sensitive_env.is_empty(),
            };
        }
        if !instance.sensitive_env.is_empty() {
            return ProbeResult {
                confirmed_by: None,
                account: None,
                installed: true,
                state: InstanceState::Locked,
                version: None,
                signed_in_as: None,
                state_detail: Some(crowbar_lever::keyring::KEYRING_LOCKED_DETAIL.into()),
                sensitive_env_set: Vec::new(),
                keyring_locked: true,
                keyring_probed: false,
            };
        }
        self.inner.probe(instance)
    }

    fn probe_keyring_only(&self, instance: &HarnessInstanceConfig) -> KeyringProbe {
        self.inner.probe_keyring_only(instance)
    }
}

#[test]
fn secret_and_settings_edits_on_unlocked_instance_never_flash_locked_or_wipe_set_names() {
    let dir = TempDir::new();
    let keyring = MemoryKeyring::unlocked();
    let kr_dyn: Arc<dyn Keyring> = keyring.clone();
    let prober = Box::new(QuickLockedProber {
        inner: FakeProber { keyring: kr_dyn },
    });
    let (mut svc, mut log, _factory, _settings_path, _db_path, _log_path) =
        make_service_with_prober(&dir, None, Arc::clone(&keyring), prober);
    wait_for_probe(&mut svc, &mut log);

    let added = svc
        .handle_request(
            1,
            true,
            false,
            &json!({
                "op": "add-instance",
                "instance": {
                    "id": "quick-acp",
                    "kind": "acp",
                    "name": "Quick ACP",
                    "accent": "#49D7E8",
                    "enabled": true,
                    "program": "/bin/true"
                },
                "secrets": { "KEY_A": "val-a" }
            }),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(added["instance"]["state"], "ready", "{added}");
    assert_eq!(added["instance"]["sensitive_env_set"], json!(["KEY_A"]), "{added}");
    wait_for_probe(&mut svc, &mut log);

    let set_b = svc
        .handle_request(
            1,
            true,
            false,
            &json!({ "op": "set-instance-secret", "instance": "quick-acp", "name": "KEY_B", "value": "val-b" }),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(set_b["instance"]["state"], "ready", "{set_b}");
    assert!(set_b["instance"].get("keyring_locked").is_none(), "{set_b}");
    assert_eq!(
        set_b["instance"]["sensitive_env_set"],
        json!(["KEY_A", "KEY_B"]),
        "{set_b}"
    );
    wait_for_probe(&mut svc, &mut log);

    let rm_a = svc
        .handle_request(
            1,
            true,
            false,
            &json!({ "op": "remove-instance-secret", "instance": "quick-acp", "name": "KEY_A" }),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(rm_a["instance"]["state"], "ready", "{rm_a}");
    assert!(rm_a["instance"].get("keyring_locked").is_none(), "{rm_a}");
    assert_eq!(rm_a["instance"]["sensitive_env_set"], json!(["KEY_B"]), "{rm_a}");
    wait_for_probe(&mut svc, &mut log);

    let upd = svc
        .handle_request(
            1,
            true,
            false,
            &json!({
                "op": "update-instance",
                "instance": {
                    "id": "quick-acp",
                    "kind": "acp",
                    "name": "Quick ACP",
                    "accent": "#49D7E8",
                    "enabled": true,
                    "program": "/bin/true",
                    "args": ["--verbose"],
                    "sensitive_env": ["KEY_B"]
                }
            }),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(upd["instance"]["state"], "ready", "{upd}");
    assert!(upd["instance"].get("keyring_locked").is_none(), "{upd}");
    assert_eq!(upd["instance"]["sensitive_env_set"], json!(["KEY_B"]), "{upd}");

    let stale_upd = svc
        .handle_request(
            1,
            true,
            false,
            &json!({
                "op": "update-instance",
                "instance": {
                    "id": "quick-acp",
                    "kind": "acp",
                    "name": "Quick ACP Renamed",
                    "accent": "#49D7E8",
                    "enabled": true,
                    "program": "/bin/true"
                }
            }),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(stale_upd["reply"], "instance", "{stale_upd}");
    assert_eq!(stale_upd["instance"]["sensitive_env"], json!(["KEY_B"]), "{stale_upd}");
    assert_eq!(
        stale_upd["instance"]["sensitive_env_set"],
        json!(["KEY_B"]),
        "{stale_upd}"
    );
    assert!(keyring.contains("quick-acp", "KEY_B"));
}

#[test]
fn keyring_wake_refreshes_keyring_only_without_running_full_harness_probes() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct CountingProber {
        inner: FakeProber,
        full_probes: Arc<AtomicUsize>,
        keyring_probes: Arc<AtomicUsize>,
    }

    impl InstanceProber for CountingProber {
        fn probe(&self, instance: &HarnessInstanceConfig) -> ProbeResult {
            self.full_probes.fetch_add(1, Ordering::Relaxed);
            self.inner.probe(instance)
        }

        fn quick_probe(&self, instance: &HarnessInstanceConfig) -> ProbeResult {
            self.inner.probe(instance)
        }

        fn probe_keyring_only(&self, instance: &HarnessInstanceConfig) -> KeyringProbe {
            self.keyring_probes.fetch_add(1, Ordering::Relaxed);
            self.inner.probe_keyring_only(instance)
        }
    }

    let dir = TempDir::new();
    let keyring = MemoryKeyring::locked();
    keyring.seed("count-acp", "API_KEY", "sk-count");
    keyring.seed("opencode", "EXTRA_SECRET", "sk-extra");
    let mut cfg = LeverSettings::default();
    if let Some(oc) = cfg.instances.iter_mut().find(|i| i.id == "opencode") {
        oc.sensitive_env = vec!["EXTRA_SECRET".into()];
    }
    cfg.instances.push(HarnessInstanceConfig {
        id: "count-acp".into(),
        kind: HarnessKind::Acp,
        name: "Count ACP".into(),
        accent: "#49D7E8".into(),
        enabled: true,
        program: "/bin/true".into(),
        config_dir: None,
        args: Vec::new(),
        env: BTreeMap::new(),
        sensitive_env: vec!["API_KEY".into()],
        free_hosted_models: false,
        background_compaction: None,
        prompt_suggestions: true,
        models: Default::default(),
        watch_paths: Vec::new(),
    });

    let full_probes = Arc::new(AtomicUsize::new(0));
    let keyring_probes = Arc::new(AtomicUsize::new(0));
    let kr_dyn: Arc<dyn Keyring> = keyring.clone();
    let prober = Box::new(CountingProber {
        inner: FakeProber { keyring: kr_dyn },
        full_probes: Arc::clone(&full_probes),
        keyring_probes: Arc::clone(&keyring_probes),
    });
    let (mut svc, mut log, _factory, _settings_path, _db_path, _log_path) =
        make_service_with_prober(&dir, Some(cfg), Arc::clone(&keyring), prober);
    let _ = instances_reply(&mut svc, &mut log, 1, true);
    let full_before = full_probes.load(Ordering::Relaxed);
    let kr_before = keyring_probes.load(Ordering::Relaxed);

    keyring.set_locked(false);
    let _ = svc.on_keyring_changed(&mut log);
    let insts = instances_reply(&mut svc, &mut log, 1, true);
    let count = find_instance(&insts, "count-acp");
    assert_eq!(count["state"], "ready", "{count}");
    assert_eq!(count["sensitive_env_set"], json!(["API_KEY"]), "{count}");
    let oc = find_instance(&insts, "opencode");
    assert_eq!(oc["state"], "signed-in", "{oc}");
    assert_eq!(oc["sensitive_env_set"], json!(["EXTRA_SECRET"]), "{oc}");
    assert_eq!(
        full_probes.load(Ordering::Relaxed),
        full_before,
        "keyring wake must never start full harness probes"
    );
    assert!(
        keyring_probes.load(Ordering::Relaxed) > kr_before,
        "keyring wake must run keyring-only probe"
    );
}

#[test]
fn send_succeeds_during_initial_quick_probe_when_unlocked_and_leaves_no_thread_if_locked_before_launch() {
    let dir = TempDir::new();
    let keyring = MemoryKeyring::unlocked();
    keyring.seed("race-acp", "API_KEY", "sk-race");
    let mut cfg = LeverSettings::default();
    cfg.instances.push(HarnessInstanceConfig {
        id: "race-acp".into(),
        kind: HarnessKind::Acp,
        name: "Race ACP".into(),
        accent: "#49D7E8".into(),
        enabled: true,
        program: "/bin/true".into(),
        config_dir: None,
        args: Vec::new(),
        env: BTreeMap::new(),
        sensitive_env: vec!["API_KEY".into()],
        free_hosted_models: false,
        background_compaction: None,
        prompt_suggestions: true,
        models: Default::default(),
        watch_paths: Vec::new(),
    });

    let kr_dyn: Arc<dyn Keyring> = keyring.clone();
    let prober = Box::new(QuickLockedProber {
        inner: FakeProber { keyring: kr_dyn },
    });
    let (mut svc, mut log, factory, _settings_path, _db_path, _log_path) =
        make_service_with_prober(&dir, Some(cfg), Arc::clone(&keyring), prober);

    let send_ok = svc
        .handle_request(
            1,
            true,
            false,
            &json!({ "op": "send", "thread": null, "instance": "race-acp", "text": "immediate" }),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(send_ok["reply"], "sent", "{send_ok}");
    assert_eq!(factory.lock().unwrap().len(), 1);
    let _ = instances_reply(&mut svc, &mut log, 1, true);

    keyring.set_locked(true);
    let send_locked = svc
        .handle_request(
            1,
            true,
            false,
            &json!({ "op": "send", "thread": null, "instance": "race-acp", "text": "after-lock" }),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(send_locked["reply"], "error", "{send_locked}");
    assert_eq!(send_locked["code"], "locked", "{send_locked}");
    assert_eq!(factory.lock().unwrap().len(), 1);

    let list = svc
        .handle_request(1, true, false, &json!({ "op": "list" }), &mut log)
        .reply
        .unwrap();
    assert_eq!(
        list["threads"].as_array().unwrap().len(),
        1,
        "locked launch refusal must not create a second thread in SQLite"
    );
}

#[test]
fn learning_the_opencode_version_marks_an_early_turn_for_refresh_after_it_finishes() {
    let dir = TempDir::new();
    let keyring = MemoryKeyring::unlocked();
    keyring.seed("early", "API_KEY", "fixture");
    let mut cfg = LeverSettings::default();
    let mut instance = cfg
        .instances
        .iter()
        .find(|inst| inst.kind == HarnessKind::OpenCode)
        .unwrap()
        .clone();
    instance.id = "early".into();
    instance.name = "Early".into();
    instance.sensitive_env = vec!["API_KEY".into()];
    instance.background_compaction = Some(true);
    cfg.instances.push(instance);
    let prober = Box::new(QuickLockedProber {
        inner: FakeProber {
            keyring: keyring.clone(),
        },
    });
    let (mut svc, mut log, factory, ..) = make_service_with_prober(&dir, Some(cfg), keyring, prober);
    let sent = svc
        .handle_request(
            1,
            true,
            false,
            &json!({"op":"send","instance":"early","text":"early"}),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(sent["reply"], "sent", "{sent}");
    let thread = sent["thread"].as_str().unwrap();
    assert!(!svc.thread_harness_stale(thread));
    let status = instances_reply(&mut svc, &mut log, 1, true);
    assert_eq!(find_instance(&status, "early")["version"], "2.4.1");
    assert!(svc.thread_harness_stale(thread));
    assert_eq!(factory.lock().unwrap().len(), 1);
}

#[test]
fn shared_mcp_keys_are_private_and_a_locked_keyring_does_not_prevent_starting_a_thread() {
    let dir = TempDir::new();
    let keys = MemoryKeyring::unlocked();
    let settings = LeverSettings {
        instances: serde_json::from_value(json!([{
            "id":"sample", "kind":"acp","name":"Sample","program":"fake-harness"
        }]))
        .unwrap(),
        ..Default::default()
    };
    let (mut service, mut log, factory, path, db, log_path) = make_service(&dir, Some(settings), Arc::clone(&keys));
    wait_for_probe(&mut service, &mut log);
    let sentinel = "private-example-variable-892873";
    let save = json!({"op":"change-mcp-servers","action":"save","setup":{
        "name":"books", "target":{"transport":"command","program":"book-server"},
        "variables":["KEY"], "enabled":true
    },"values":{"KEY":sentinel}});
    let list = json!({"op":"mcp-servers"});
    for request in [&save, &list] {
        for blocked in [
            service.handle_request(1, false, false, request, &mut log),
            service.handle_thread_request(2, true, "other", request, &mut log),
        ] {
            let reply = blocked.reply.unwrap();
            assert_eq!(reply["reply"], "error", "{reply}");
            assert!(!reply.to_string().contains(sentinel));
        }
    }
    let reply = common::mcp_request(&mut service, &mut log, &save);
    assert_eq!(reply["reply"], "ok", "{reply}");
    let saved = common::mcp_request(&mut service, &mut log, &list);
    assert!(!saved.to_string().contains(sentinel));
    assert_eq!(saved["servers"][0]["key"], "set", "{saved}");
    let item = &saved["servers"][0]["server"];
    let remove = json!({"op":"change-mcp-servers","action":"remove","expected":item});
    keys.set_locked(true);
    let locked = common::mcp_request(&mut service, &mut log, &list);
    assert_eq!(locked["servers"][0]["key"], "locked", "{locked}");
    let check = json!({"op":"check-mcp-server","server":item});
    for request in [&check, &remove] {
        let reply = common::mcp_request(&mut service, &mut log, request);
        assert!(reply["message"].as_str().unwrap().contains("locked"), "{reply}");
    }
    let send = json!({"op":"send","thread":null,"instance":"sample","text":"hello"});
    let started = service.handle_request(3, true, false, &send, &mut log).reply.unwrap();
    assert_eq!(started["reply"], "sent", "{started}");
    assert!(
        factory
            .lock()
            .unwrap()
            .iter()
            .any(|cfg| cfg.env.iter().all(|(_, v)| v != sentinel))
    );
    for file in [
        path.clone(),
        db.clone(),
        db.with_extension("sqlite-wal"),
        db.with_extension("sqlite-shm"),
        log_path,
    ] {
        if file.exists() {
            assert!(!bytes_contain(&std::fs::read(file).unwrap(), sentinel.as_bytes()));
        }
    }
    keys.set_locked(false);
    let disk = std::fs::read(&path).unwrap();
    std::fs::write(&path, b"{}").unwrap();
    assert_eq!(common::mcp_request(&mut service, &mut log, &remove)["code"], "refused");
    assert_eq!(std::fs::read(&path).unwrap(), b"{}");
    std::fs::write(&path, disk).unwrap();
    assert_eq!(common::mcp_request(&mut service, &mut log, &remove)["reply"], "ok");
    assert_eq!(common::mcp_request(&mut service, &mut log, &remove)["code"], "refused");
    assert_eq!(common::mcp_request(&mut service, &mut log, &list)["servers"], json!([]));
    service.shutdown(&mut log).unwrap();
}
